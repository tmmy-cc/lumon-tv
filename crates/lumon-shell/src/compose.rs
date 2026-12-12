//! The glass pass: while a panel is visible, each page buffer is drawn over a layer of glass into one of three output buffers,
//! which goes to the display through WPE's own commit (`render_buffer` of the view, see `main.rs`).
//!
//! Everything stays on the GPU: the page buffer (a dma-buf of the web process) and the output buffer (a GBM buffer object
//! with a dma-buf) are EGLImages, the glass is drawn by the shader of the page (`ui/src/shaders/glass.*`, one source) into a
//! layer texture whenever the panels or the picture change, and each page frame costs a clear, a copy of the panels' areas of
//! the layer and one blended draw of the page. The layer and the output buffers use the row order of a dma-buf (row 0 on
//! top), which the glass vertex stage produces with `FLIP_Y`.

use crate::egl::*;
use crate::glass::{contain_fit, DrawPanel, Look, PanelPx, Scrim};
use crate::ring::Ring;
use crate::source::{KernelSource, TestSource, VideoFrame, VideoSource};
use std::cell::RefCell;
use std::ffi::{c_int, c_void, CString};

/// Where the time of the last frame went, in the order of the pass.
#[derive(Clone, Copy, Debug, Default)]
pub struct Parts {
    /// Polling and decoding the video picture, when the frame took one.
    pub video: Option<std::time::Duration>,
    /// Drawing the glass of all panels into the layer, when it was drawn again.
    pub layer: Option<std::time::Duration>,
    /// The copy of the layer, the draw of the page and the wait for the GPU.
    pub blit: std::time::Duration,
}

/// What the glass shows behind it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
    /// The glass is translucent.
    None,
    /// The procedural test picture.
    Test,
    /// The frame on the video layer when /dev/vframe_dmabuf opens, else translucent glass.
    Video,
}

pub const GLASS_VERT: &str = include_str!("../../../ui/src/shaders/glass.vert");
pub const GLASS_FRAG: &str = include_str!("../../../ui/src/shaders/glass.frag");

const BLIT_VERT: &str = "attribute vec2 a_pos;\nvarying vec2 v_uv;\nvoid main() {\n  v_uv = a_pos * 0.5 + 0.5;\n  gl_Position = vec4(a_pos, 0.0, 1.0);\n}\n";
const OSD_FRAG: &str = "precision highp float;\nuniform float u_scale;\nuniform float u_a;\nvoid main() {\n  float q = gl_FragCoord.y * u_scale;\n  float top = 0.7 * (1.0 - clamp(q / 320.0, 0.0, 1.0));\n  float t = clamp((q - 640.0) / 440.0, 0.0, 1.0);\n  float bottom = t < 0.55 ? 0.88 * t / 0.55 : mix(0.88, 1.0, (t - 0.55) / 0.45);\n  float a = 1.0 - (1.0 - top * u_a) * (1.0 - bottom * u_a);\n  gl_FragColor = vec4(vec3(6.0, 7.0, 10.0) / 255.0 * a, a);\n}\n";
const BLIT_FRAG: &str = "precision mediump float;\nvarying vec2 v_uv;\nuniform sampler2D u_tex;\nuniform float u_alpha;\nuniform vec2 u_shift;\nvoid main() {\n  gl_FragColor = texture2D(u_tex, v_uv - u_shift) * u_alpha;\n}\n";

/// The vfuncs of `WPEViewClass` after `GObjectClass`: `buffers_changed`, then `render_buffer`, then seven more, then 32 padding pointers.
pub const VIEW_VFUNCS_AFTER_RENDER_BUFFER: usize = 7;
pub const VIEW_PADDING: usize = 32;

/// The byte offset of `render_buffer` in `WPEViewClass`, from the size of `GObjectClass` (which GLib has grown over time).
pub fn render_buffer_offset(object_class_size: usize) -> usize {
    object_class_size + 8
}

/// The size `WPEViewClass` must have when `render_buffer` is at `offset`; a mismatch means the layout is not the one assumed.
pub fn view_class_size(offset: usize) -> usize {
    offset + 8 * (1 + VIEW_VFUNCS_AFTER_RENDER_BUFFER + VIEW_PADDING)
}
/// The buffers of the output ring.
const SLOTS: usize = 3;
/// The page buffers that stay imported (WebKit cycles through a few).
const PAGE_CACHE: usize = 8;

thread_local! {
    /// Which output buffers the display still holds. WPE reports a buffer free from its flip handler, outside any compose call.
    static RING: RefCell<Ring> = RefCell::new(Ring::default());
}

/// `buffer-released` of the view: the display no longer holds `buffer`.
pub fn buffer_released(buffer: usize) {
    RING.with(|r| {
        if let Ok(mut ring) = r.try_borrow_mut() {
            ring.release_id(buffer);
        }
    });
}

/// The preprocessor lines put before the shader sources, one per define.
pub fn defines(names: &[&str]) -> String {
    names.iter().map(|n| format!("#define {n} 1\n")).collect()
}

/// The modifier of the output buffers: `LUMEN_GLASS_MODIFIER` (decimal or 0x...), else none given.
pub fn parse_modifier(text: Option<&str>) -> u64 {
    let Some(t) = text.map(str::trim) else { return MODIFIER_INVALID };
    let parsed = match t.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16),
        None => t.parse(),
    };
    parsed.unwrap_or(MODIFIER_INVALID)
}

/// What the glass is asked to show behind it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Backdrop {
    /// Nothing: the glass is translucent.
    None,
    /// The picture of the video source.
    Video,
    /// The snapshot of the page, with the scrim the dialog puts over it.
    Page(Scrim),
}

/// The opacity of a panel in 1/64, which the glass layer is drawn again for.
fn osd_level(alpha: f32) -> u32 {
    (alpha.clamp(0.0, 1.0) * 64.0).round() as u32
}

/// What the layer shows now.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shown {
    None,
    Video(VideoFrame),
    /// The snapshot (generation) and the scrim (colour 0..255 and opacity).
    Page(u64, [f32; 4]),
}

/// What the layer shows; the layer is drawn again when this changes. The opacity of the panels is not part of it: it is applied
/// when a frame is made.
#[derive(Clone, Debug, PartialEq)]
struct LayerKey {
    /// Each panel's rectangle and look and, over the video, its opacity in 1/64 (the shader dims the picture with the gradients of the
    /// controls by that much); otherwise 0.
    panels: Vec<(PanelPx, Look, u32)>,
    shown: Shown,
}

struct Program {
    id: GLuint,
}

struct Target {
    texture: GLuint,
    fbo: GLuint,
}

struct Slot {
    bo: Ptr,
    image: Ptr,
    target: Target,
    /// The WPEBuffer that wraps the buffer object for the view.
    buffer: *mut c_void,
}

struct PageImage {
    buffer: usize,
    object: *mut c_void,
    image: Ptr,
    texture: GLuint,
}

pub struct Compositor {
    egl: Egl,
    size: (i32, i32),
    glass: Program,
    blit: Program,
    osd_program: Program,
    /// The opacity of the gradients of the controls for the next frame (0: none).
    pub osd: f32,
    layer: Target,
    layer_key: Option<LayerKey>,
    /// The copy of a page buffer that the glass shows when it is asked to show the page; `snapshot_gen` counts the copies.
    snapshot: Option<Target>,
    snapshot_gen: u64,
    has_snapshot: bool,
    source: Option<Box<dyn VideoSource>>,
    pub parts: Parts,
    /// The time of the last `refresh`.
    pub refresh_parts: Parts,
    seen_draw: Option<u64>,
    layer_gen: u64,
    shown_gen: u64,
    slots: Vec<Slot>,
    pages: Vec<PageImage>,
    test_name: String,
}

fn api_fns() -> &'static crate::wpe::ComposeFns {
    crate::api().compose.as_ref().expect("checked before the compositor is made")
}

impl Compositor {
    /// Sets the pass up for a display of `size` px: the GL context on the GBM device of WPE's display, the programs, the layer and
    /// the output buffers. The context is made current only while this runs.
    pub unsafe fn new(display: *mut c_void, size: (i32, i32), kind: SourceKind) -> Result<Compositor> {
        let fns = api_fns();
        let device = (fns.wpe_display_drm_get_device)(display);
        let egl = Egl::open(device)?;
        let setup = egl.with_current(|| -> Result<(Program, Program, Program, Target, Vec<Slot>)> {
            let glass_prefix = defines(&["VIDEO_IS_RGB", "FLIP_Y"]);
            let glass = Program::build(&egl, &format!("{}{}", glass_prefix, GLASS_VERT), &format!("{}{}", defines(&["VIDEO_IS_RGB"]), GLASS_FRAG))?;
            let blit = Program::build(&egl, BLIT_VERT, BLIT_FRAG)?;
            let osd_program = Program::build(&egl, BLIT_VERT, OSD_FRAG)?;
            let layer = new_texture_target(&egl, size, None)?;
            let modifier = parse_modifier(std::env::var("LUMEN_GLASS_MODIFIER").ok().as_deref());
            let mut slots = Vec::new();
            for _ in 0..SLOTS {
                slots.push(Slot::new(&egl, display, size, modifier)?);
            }
            Ok((glass, blit, osd_program, layer, slots))
        })?;
        let (glass, blit, osd_program, layer, slots) = setup?;
        RING.with(|r| *r.borrow_mut() = Ring::new(slots.iter().map(|s| s.buffer as usize).collect()));
        let source: Option<Box<dyn VideoSource>> = match kind {
            SourceKind::None => None,
            SourceKind::Test => Some(Box::new(egl.with_current(|| TestSource::new(&egl))??)),
            SourceKind::Video => match egl.with_current(|| KernelSource::open(&egl))? {
                Ok(source) => Some(Box::new(source)),
                Err(e) => {
                    eprintln!("lumon-shell: the glass has no video to show: {e}");
                    None
                }
            },
        };
        let test_name = format!("{}, source: {}", egl.renderer, source.as_ref().map_or("none", |s| s.name()));
        eprintln!("lumon-shell: glass pass on {test_name}, {}x{}, {} output buffers", size.0, size.1, SLOTS);
        Ok(Compositor { egl, size, glass, blit, osd_program, osd: 0.0, layer, layer_key: None, snapshot: None, snapshot_gen: 0, has_snapshot: false, source, parts: Parts::default(), refresh_parts: Parts::default(), seen_draw: None, layer_gen: 0, shown_gen: 0, slots, pages: Vec::new(), test_name })
    }

    /// Polls the source and draws the glass again when the picture or the panels differ from what the layer shows. True when
    /// the layer changed, which makes the display out of date until a frame is composed from it. This is the work that can
    /// run while the display waits for a flip.
    pub fn refresh(&mut self, panels: &[DrawPanel], backdrop: Backdrop) -> Result<bool> {
        let saved = self.egl.enter()?;
        let result = self.refresh_in_context(panels, backdrop);
        self.egl.leave(saved);
        result
    }

    fn refresh_in_context(&mut self, panels: &[DrawPanel], backdrop: Backdrop) -> Result<bool> {
        let t0 = std::time::Instant::now();
        let mut parts = Parts::default();
        let shown = match backdrop {
            Backdrop::Video => match self.source.as_mut() {
                Some(source) => {
                    let video = source.frame(&self.egl)?;
                    parts.video = (video.map(|v| v.id) != self.seen_draw).then(|| t0.elapsed());
                    video.map_or(Shown::None, Shown::Video)
                }
                None => Shown::None,
            },
            other => self.shown_of(other),
        };
        let changed = unsafe { self.update_layer(panels, shown, &mut parts)? };
        self.refresh_parts = parts;
        Ok(changed)
    }

    /// What the layer shows for a backdrop, from what the sources hold now (no polling).
    fn shown_of(&self, backdrop: Backdrop) -> Shown {
        match backdrop {
            Backdrop::None => Shown::None,
            Backdrop::Video => self.source.as_ref().and_then(|s| s.current()).map_or(Shown::None, Shown::Video),
            Backdrop::Page(s) if self.has_snapshot => Shown::Page(self.snapshot_gen, [s.rgb[0], s.rgb[1], s.rgb[2], s.a]),
            Backdrop::Page(_) => Shown::None,
        }
    }

    /// Copies a page buffer on the GPU into the snapshot that the glass shows when asked for the page.
    pub fn snapshot(&mut self, page: *mut c_void) -> Result<()> {
        let saved = self.egl.enter()?;
        let result = unsafe { self.copy_page(page) };
        self.egl.leave(saved);
        result
    }

    unsafe fn copy_page(&mut self, page: *mut c_void) -> Result<()> {
        // a buffer that has just come from the web process may still be rendered by the GPU
        let fence = (api_fns().wpe_buffer_get_rendering_fence)(page);
        if fence >= 0 && !wait_fence(fence, 200) {
            return Err("the page buffer was not ready within 200 ms".into());
        }
        let texture = self.page_texture(page)?;
        let gl = self.egl.gl;
        if self.snapshot.is_none() {
            self.snapshot = Some(new_texture_target(&self.egl, self.size, None)?);
        }
        let target = self.snapshot.as_ref().expect("made above");
        let (sw, sh) = self.size;
        (gl.bind_framebuffer)(GL_FRAMEBUFFER, target.fbo);
        (gl.viewport)(0, 0, sw, sh);
        (gl.disable)(GL_SCISSOR_TEST);
        (gl.disable)(GL_BLEND);
        (gl.use_program)(self.blit.id);
        (gl.uniform1i)(self.blit.uniform(&gl, "u_tex"), 0);
        (gl.uniform1f)(self.blit.uniform(&gl, "u_alpha"), 1.0);
        quad_attribute(&gl);
        (gl.active_texture)(GL_TEXTURE0);
        (gl.bind_texture)(GL_TEXTURE_2D, texture);
        (gl.draw_arrays)(GL_TRIANGLE_STRIP, 0, 4);
        (gl.finish)();
        if (gl.get_error)() != GL_NO_ERROR {
            return Err(format!("the snapshot left {}", self.egl.error_text()));
        }
        self.snapshot_gen += 1;
        self.has_snapshot = true;
        Ok(())
    }

    /// Whether the layer has been drawn since the last composed frame.
    pub fn layer_pending(&self) -> bool {
        self.layer_gen != self.shown_gen
    }

    /// Draws the layer when its key differs; true when it did.
    unsafe fn update_layer(&mut self, panels: &[DrawPanel], shown: Shown, parts: &mut Parts) -> Result<bool> {
        let over_video = matches!(shown, Shown::Video(_));
        let key = LayerKey { panels: panels.iter().map(|p| (p.rect, p.look, if over_video { osd_level(p.osd) } else { 0 })).collect(), shown };
        self.seen_draw = if let Shown::Video(v) = shown { Some(v.id) } else { None };
        if self.layer_key.as_ref() == Some(&key) {
            return Ok(false);
        }
        let t = std::time::Instant::now();
        self.draw_layer(panels, shown)?;
        (self.egl.gl.finish)();
        self.layer_key = Some(key);
        self.layer_gen += 1;
        parts.layer = Some(t.elapsed());
        Ok(true)
    }

    /// How far the glass picture is behind the video layer (see `VideoSource::behind_us`).
    pub fn behind_us(&self) -> Option<i64> {
        self.source.as_ref().and_then(|s| s.behind_us())
    }

    pub fn size(&self) -> (i32, i32) {
        self.size
    }

    /// Draws one frame: the glass of `panels` over the picture of the source (without one the glass is translucent), then `page` over it.
    /// Returns the slot and the WPEBuffer of the finished frame, which the caller hands to WPE's `render_buffer`.
    pub unsafe fn frame(&mut self, page: *mut c_void, panels: &[DrawPanel], backdrop: Backdrop) -> Result<(usize, *mut c_void)> {
        let fns = api_fns();
        if (fns.g_type_check_instance_is_a)(page, (fns.wpe_buffer_dma_buf_get_type)()) == 0 {
            return Err("the page buffer is not a dma-buf".into());
        }
        let (w, h) = ((fns.wpe_buffer_get_width)(page), (fns.wpe_buffer_get_height)(page));
        if (w, h) != self.size || (fns.wpe_buffer_dma_buf_get_n_planes)(page) != 1 || (fns.wpe_buffer_dma_buf_get_format)(page) != FORMAT_ARGB8888 {
            return Err(format!("the page buffer is {w}x{h} in format {:#x}, the pass needs {}x{} AR24", (fns.wpe_buffer_dma_buf_get_format)(page), self.size.0, self.size.1));
        }
        let fence = (fns.wpe_buffer_get_rendering_fence)(page);
        if fence >= 0 && !wait_fence(fence, 200) {
            return Err("the page buffer was not ready within 200 ms".into());
        }
        let slot = RING.with(|r| r.borrow_mut().acquire()).ok_or("all output buffers are on the display")?;
        let result = match self.egl.enter() {
            Ok(saved) => {
                let r = self.draw(page, slot, panels, backdrop);
                self.egl.leave(saved);
                r
            }
            Err(e) => Err(e),
        };
        match result {
            Ok(()) => Ok((slot, self.slots[slot].buffer)),
            Err(e) => {
                RING.with(|r| r.borrow_mut().release_slot(slot));
                Err(e)
            }
        }
    }

    /// The frame was not handed to the display (WPE refused it).
    pub fn abandon(&self, slot: usize) {
        RING.with(|r| r.borrow_mut().release_slot(slot));
    }

    unsafe fn draw(&mut self, page: *mut c_void, slot: usize, panels: &[DrawPanel], backdrop: Backdrop) -> Result<()> {
        let shown = self.shown_of(backdrop);
        let gl = self.egl.gl;
        let page_texture = self.page_texture(page)?;
        let mut parts = Parts::default();
        // normally the layer is up to date (`refresh`); a change of panels since then is drawn here
        self.update_layer(panels, shown, &mut parts)?;
        self.shown_gen = self.layer_gen;
        self.parts = parts;
        let t2 = std::time::Instant::now();
        let (sw, sh) = self.size;
        (gl.bind_framebuffer)(GL_FRAMEBUFFER, self.slots[slot].target.fbo);
        (gl.viewport)(0, 0, sw, sh);
        (gl.enable)(GL_SCISSOR_TEST);
        (gl.scissor)(0, 0, sw, sh);
        (gl.disable)(GL_BLEND);
        (gl.clear_color)(0.0, 0.0, 0.0, 0.0);
        (gl.clear)(GL_COLOR_BUFFER_BIT);
        (gl.use_program)(self.blit.id);
        (gl.uniform1i)(self.blit.uniform(&gl, "u_tex"), 0);
        let alpha = self.blit.uniform(&gl, "u_alpha");
        quad_attribute(&gl);
        (gl.active_texture)(GL_TEXTURE0);
        // the dark gradients of the controls over the video, under the glass: the glass shows the picture dimmed by the same ones
        (gl.enable)(GL_BLEND);
        (gl.blend_func)(GL_ONE, GL_ONE_MINUS_SRC_ALPHA);
        if self.osd > 0.004 && matches!(shown, Shown::Video(_) | Shown::None) {
            (gl.use_program)(self.osd_program.id);
            (gl.uniform1f)(self.osd_program.uniform(&gl, "u_scale"), 1080.0 / sh as f32);
            (gl.uniform1f)(self.osd_program.uniform(&gl, "u_a"), self.osd.clamp(0.0, 1.0));
            let top = ((320.0 * sh as f32 / 1080.0).ceil() as i32).min(sh);
            let bottom = (640.0 * sh as f32 / 1080.0).floor() as i32;
            for (y, h) in [(0, top), (bottom, sh - bottom)] {
                (gl.scissor)(0, y, sw, h);
                (gl.draw_arrays)(GL_TRIANGLE_STRIP, 0, 4);
            }
            (gl.use_program)(self.blit.id);
        }
        // the glass under the page: a copy of the panels' areas, each at its opacity
        (gl.bind_texture)(GL_TEXTURE_2D, self.layer.texture);
        let shift = self.blit.uniform(&gl, "u_shift");
        for p in panels {
            // the layer has the panel at its place; a panel that is on its way is a copy of that, moved
            let moved = PanelPx { x: p.rect.x + p.shift.0.round() as i32, y: p.rect.y + p.shift.1.round() as i32, ..p.rect };
            if let Some(r) = moved.scissor(self.size, 0) {
                (gl.scissor)(r.x, r.y, r.w, r.h);
                (gl.uniform1f)(alpha, p.alpha);
                (gl.uniform2f)(shift, p.shift.0.round() / sw as f32, p.shift.1.round() / sh as f32);
                (gl.draw_arrays)(GL_TRIANGLE_STRIP, 0, 4);
            }
        }
        (gl.uniform1f)(alpha, 1.0);
        (gl.uniform2f)(shift, 0.0, 0.0);
        // the page over it, pre-multiplied
        (gl.scissor)(0, 0, sw, sh);
        (gl.enable)(GL_BLEND);
        (gl.blend_func)(GL_ONE, GL_ONE_MINUS_SRC_ALPHA);
        (gl.bind_texture)(GL_TEXTURE_2D, page_texture);
        (gl.draw_arrays)(GL_TRIANGLE_STRIP, 0, 4);
        (gl.disable)(GL_SCISSOR_TEST);
        (gl.finish)();
        self.parts.blit = t2.elapsed();
        let error = (gl.get_error)();
        if error != GL_NO_ERROR {
            return Err(format!("the glass frame left {}", self.egl.error_text()));
        }
        Ok(())
    }

    /// The glass of all panels into the layer.
    unsafe fn draw_layer(&mut self, panels: &[DrawPanel], shown: Shown) -> Result<()> {
        let gl = self.egl.gl;
        let (sw, sh) = self.size;
        (gl.bind_framebuffer)(GL_FRAMEBUFFER, self.layer.fbo);
        (gl.viewport)(0, 0, sw, sh);
        (gl.enable)(GL_SCISSOR_TEST);
        (gl.scissor)(0, 0, sw, sh);
        (gl.clear_color)(0.0, 0.0, 0.0, 0.0);
        (gl.clear)(GL_COLOR_BUFFER_BIT);
        (gl.enable)(GL_BLEND);
        (gl.blend_func)(GL_ONE, GL_ONE_MINUS_SRC_ALPHA);
        let program = &self.glass;
        (gl.use_program)(program.id);
        quad_attribute(&gl);
        (gl.uniform1i)(program.uniform(&gl, "u_tex"), 0);
        (gl.uniform1i)(program.uniform(&gl, "u_uv"), 1);
        (gl.active_texture)(GL_TEXTURE0);
        let mut scrim = [0.0f32; 4];
        let (mode, image, cover, pq) = match shown {
            Shown::Video(v) => {
                (gl.bind_texture)(GL_TEXTURE_2D, v.texture);
                let fit = contain_fit((v.size.0 as f32, v.size.1 as f32), (sw as f32, sh as f32));
                (2.0, (v.size.0 as f32, v.size.1 as f32), (fit.scale, fit.x, fit.y), if v.pq { 1.0 } else { 0.0 })
            }
            Shown::Page(_, s) => {
                // the snapshot has the size of the display and no fit; the shader mixes the scrim in
                if let Some(t) = &self.snapshot {
                    (gl.bind_texture)(GL_TEXTURE_2D, t.texture);
                }
                scrim = [s[0] / 255.0, s[1] / 255.0, s[2] / 255.0, s[3]];
                (3.0, (sw as f32, sh as f32), (1.0, 0.0, 0.0), 0.0)
            }
            Shown::None => (0.0, (1.0, 1.0), (1.0, 0.0, 0.0), 0.0),
        };
        (gl.uniform4f)(program.uniform(&gl, "u_scrim"), scrim[0], scrim[1], scrim[2], scrim[3]);
        (gl.uniform4f)(program.uniform(&gl, "u_cover"), cover.0, cover.1, cover.2, 1.0);
        (gl.uniform2f)(program.uniform(&gl, "u_image"), image.0, image.1);
        (gl.uniform2f)(program.uniform(&gl, "u_mode"), mode, pq);
        (gl.uniform3f)(program.uniform(&gl, "u_yuv"), 0.0, 0.0, 1.0);
        let over_video = matches!(shown, Shown::Video(_));
        for p in panels {
            let (Some(clip), view) = (p.rect.scissor(self.size, 0), p.rect.viewport()) else { continue };
            (gl.uniform1f)(program.uniform(&gl, "u_osd"), if over_video { osd_level(p.osd) as f32 / 64.0 } else { 0.0 });
            (gl.viewport)(view.x, view.y, view.w, view.h);
            (gl.scissor)(clip.x, clip.y, clip.w, clip.h);
            (gl.uniform2f)(program.uniform(&gl, "u_size"), p.rect.w as f32, p.rect.h as f32);
            (gl.uniform2f)(program.uniform(&gl, "u_origin"), p.rect.x as f32, p.rect.y as f32);
            (gl.uniform4f)(program.uniform(&gl, "u_look"), p.rect.radius, p.look.bezel, p.look.strength, p.look.dispersion);
            (gl.uniform4f)(program.uniform(&gl, "u_look2"), p.look.frost, p.look.frost_edge, p.look.darken, p.look.lift);
            (gl.draw_arrays)(GL_TRIANGLE_STRIP, 0, 4);
        }
        (gl.disable)(GL_SCISSOR_TEST);
        Ok(())
    }

    /// The texture of a page buffer; the first use imports it, and the buffer stays referenced while it is in the cache.
    unsafe fn page_texture(&mut self, page: *mut c_void) -> Result<GLuint> {
        if let Some(p) = self.pages.iter().find(|p| p.buffer == page as usize) {
            return Ok(p.texture);
        }
        let fns = api_fns();
        let image = self.egl.image_from_dmabuf(
            self.size.0,
            self.size.1,
            FORMAT_ARGB8888,
            (fns.wpe_buffer_dma_buf_get_fd)(page, 0),
            (fns.wpe_buffer_dma_buf_get_offset)(page, 0),
            (fns.wpe_buffer_dma_buf_get_stride)(page, 0),
            (fns.wpe_buffer_dma_buf_get_modifier)(page),
        )?;
        let mut texture = 0;
        (self.egl.gl.gen_textures)(1, &mut texture);
        (self.egl.gl.bind_texture)(GL_TEXTURE_2D, texture);
        set_filters(&self.egl.gl);
        self.egl.bind_image(image);
        let object = (fns.g_object_ref)(page);
        if self.pages.len() >= PAGE_CACHE {
            let old = self.pages.remove(0);
            self.drop_page(old);
        }
        self.pages.push(PageImage { buffer: page as usize, object, image, texture });
        Ok(texture)
    }

    unsafe fn drop_page(&self, p: PageImage) {
        (self.egl.gl.delete_textures)(1, &p.texture);
        self.egl.destroy_image(p.image);
        (crate::api().g_object_unref)(p.object);
    }
}

impl Drop for Compositor {
    fn drop(&mut self) {
        RING.with(|r| *r.borrow_mut() = Ring::default());
        let pages = std::mem::take(&mut self.pages);
        let slots = std::mem::take(&mut self.slots);
        let (layer, glass, blit) = (self.layer.texture, self.glass.id, self.blit.id);
        let layer_fbo = self.layer.fbo;
        let _ = self.egl.with_current(|| unsafe {
            for p in pages {
                self.drop_page(p);
            }
            for s in slots {
                (self.egl.gl.delete_framebuffers)(1, &s.target.fbo);
                (self.egl.gl.delete_textures)(1, &s.target.texture);
                self.egl.destroy_image(s.image);
                (self.egl.gbm.bo_destroy)(s.bo);
                (crate::api().g_object_unref)(s.buffer);
            }
            (self.egl.gl.delete_framebuffers)(1, &layer_fbo);
            (self.egl.gl.delete_textures)(1, &layer);
            (self.egl.gl.delete_program)(glass);
            (self.egl.gl.delete_program)(blit);
        });
        eprintln!("lumon-shell: glass pass on {} ended", self.test_name);
    }
}

impl Slot {
    unsafe fn new(egl: &Egl, display: *mut c_void, size: (i32, i32), modifier: u64) -> Result<Slot> {
        let bo = (egl.gbm.bo_create)(egl.device, size.0 as u32, size.1 as u32, FORMAT_ARGB8888, GBM_BO_USE_SCANOUT | GBM_BO_USE_RENDERING);
        if bo.is_null() {
            return Err(format!("gbm_bo_create of {}x{} AR24 failed", size.0, size.1));
        }
        let fd = (egl.gbm.bo_get_fd)(bo);
        let stride = (egl.gbm.bo_get_stride)(bo);
        if fd < 0 {
            (egl.gbm.bo_destroy)(bo);
            return Err("gbm_bo_get_fd failed".into());
        }
        let image = egl.image_from_dmabuf(size.0, size.1, FORMAT_ARGB8888, fd, 0, stride, modifier);
        let image = match image {
            Ok(i) => i,
            Err(e) => {
                libc::close(fd);
                (egl.gbm.bo_destroy)(bo);
                return Err(e);
            }
        };
        let target = new_texture_target(egl, size, Some(image))?;
        let fns = api_fns();
        let mut dup = libc::dup(fd);
        let (mut offset, mut pitch) = (0u32, stride);
        libc::close(fd);
        let buffer = (fns.wpe_buffer_dma_buf_new)(display, size.0, size.1, FORMAT_ARGB8888, 1, &mut dup, &mut offset, &mut pitch, modifier);
        if buffer.is_null() {
            return Err("wpe_buffer_dma_buf_new failed".into());
        }
        Ok(Slot { bo, image, target, buffer })
    }
}

impl Program {
    unsafe fn build(egl: &Egl, vertex: &str, fragment: &str) -> Result<Program> {
        let gl = &egl.gl;
        let compile = |kind: GLenum, source: &str| -> Result<GLuint> {
            let shader = (gl.create_shader)(kind);
            let text = CString::new(source).map_err(|_| "a shader has a NUL byte".to_string())?;
            (gl.shader_source)(shader, 1, &text.as_ptr(), std::ptr::null());
            (gl.compile_shader)(shader);
            let mut ok = 0;
            (gl.get_shaderiv)(shader, GL_COMPILE_STATUS, &mut ok);
            if ok == 0 {
                let mut log = vec![0u8; 2048];
                let mut len = 0;
                (gl.get_shader_info_log)(shader, 2048, &mut len, log.as_mut_ptr() as *mut _);
                (gl.delete_shader)(shader);
                return Err(format!("the {} shader does not compile: {}", if kind == GL_VERTEX_SHADER { "vertex" } else { "fragment" }, String::from_utf8_lossy(&log[..len.max(0) as usize])));
            }
            Ok(shader)
        };
        let (v, f) = (compile(GL_VERTEX_SHADER, vertex)?, compile(GL_FRAGMENT_SHADER, fragment)?);
        let id = (gl.create_program)();
        (gl.attach_shader)(id, v);
        (gl.attach_shader)(id, f);
        (gl.bind_attrib_location)(id, 0, c"a_pos".as_ptr());
        (gl.link_program)(id);
        (gl.delete_shader)(v);
        (gl.delete_shader)(f);
        let mut ok = 0;
        (gl.get_programiv)(id, GL_LINK_STATUS, &mut ok);
        if ok == 0 {
            let mut log = vec![0u8; 2048];
            let mut len = 0;
            (gl.get_program_info_log)(id, 2048, &mut len, log.as_mut_ptr() as *mut _);
            return Err(format!("the program does not link: {}", String::from_utf8_lossy(&log[..len.max(0) as usize])));
        }
        Ok(Program { id })
    }

    /// The location of a uniform; names the shader does not use give -1, which GL ignores.
    unsafe fn uniform(&self, gl: &GlFns, name: &'static str) -> GLint {
        let c = CString::new(name).expect("uniform names have no NUL");
        (gl.get_uniform_location)(self.id, c.as_ptr())
    }
}

unsafe fn set_filters(gl: &GlFns) {
    (gl.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    (gl.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
    (gl.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    (gl.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
}

/// A texture and a framebuffer that draws into it; the texture is a view of `image` or has storage of its own.
unsafe fn new_texture_target(egl: &Egl, size: (i32, i32), image: Option<Ptr>) -> Result<Target> {
    let gl = &egl.gl;
    let mut texture = 0;
    (gl.gen_textures)(1, &mut texture);
    (gl.bind_texture)(GL_TEXTURE_2D, texture);
    set_filters(gl);
    match image {
        Some(image) => egl.bind_image(image),
        None => (gl.tex_image_2d)(GL_TEXTURE_2D, 0, GL_RGBA8, size.0, size.1, 0, GL_RGBA, GL_UNSIGNED_BYTE, std::ptr::null()),
    }
    let mut fbo = 0;
    (gl.gen_framebuffers)(1, &mut fbo);
    (gl.bind_framebuffer)(GL_FRAMEBUFFER, fbo);
    (gl.framebuffer_texture_2d)(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, texture, 0);
    let status = (gl.check_framebuffer_status)(GL_FRAMEBUFFER);
    if status != GL_FRAMEBUFFER_COMPLETE {
        return Err(format!("a {}x{} framebuffer is incomplete (0x{status:x})", size.0, size.1));
    }
    Ok(Target { texture, fbo })
}

/// The corners of the quad, attribute 0.
unsafe fn quad_attribute(gl: &GlFns) {
    static QUAD: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];
    (gl.enable_vertex_attrib_array)(0);
    (gl.vertex_attrib_pointer)(0, 2, GL_FLOAT, 0, 0, QUAD.as_ptr() as *const c_void);
}

/// Waits until the fence is signalled; false after `timeout_ms`.
pub fn wait_fence(fd: c_int, timeout_ms: i32) -> bool {
    let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    unsafe { libc::poll(&mut p, 1, timeout_ms) > 0 && p.revents & libc::POLLIN != 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_buffer_follows_buffers_changed_after_the_gobject_class() {
        // GLib 2.8x: GTypeClass, construct_properties, eight function pointers, flags, n_construct_properties, pspecs, n_pspecs, three padding pointers
        let g_object_class = 8 + 8 + 8 * 8 + 8 + 8 + 8 + 8 + 3 * 8;
        assert_eq!(g_object_class, 136);
        assert_eq!(render_buffer_offset(g_object_class), 144);
        // render_buffer, lock, unlock, two cursor functions, opaque rectangles, can_be_mapped, get_accessible, 32 pointers of padding
        assert_eq!(view_class_size(144), 144 + 8 * 40);
    }

    #[test]
    fn defines_come_as_lines_before_the_shader() {
        assert_eq!(defines(&["A", "B"]), "#define A 1\n#define B 1\n");
        assert_eq!(defines(&[]), "");
    }

    #[test]
    fn the_opacity_of_a_panel_is_counted_in_64ths() {
        assert_eq!((osd_level(0.0), osd_level(0.5), osd_level(1.0), osd_level(7.0)), (0, 32, 64, 64));
        assert_eq!(osd_level(0.501), osd_level(0.5));
    }

    #[test]
    fn the_glass_shader_has_the_gradients_of_the_controls_for_the_video_only() {
        assert!(GLASS_FRAG.contains("uniform float u_osd;") && GLASS_FRAG.contains("vec3 osd_scrim(vec3 c, vec2 q)"));
        assert!(GLASS_FRAG.contains("return u_osd > 0.0 ? osd_scrim(c, page) : c;"));
        // the page snapshot and the artwork never get them
        let video = GLASS_FRAG.find("if (u_mode.x > 1.5)").unwrap();
        let after = GLASS_FRAG.find("vec3 c = texture2D(u_tex, clamp(uv, 0.001, 0.999)).rgb;\n  return scrimmed").unwrap();
        assert!(GLASS_FRAG[video..after].contains("osd_scrim") && !GLASS_FRAG[after..].contains("osd_scrim(c"));
    }

    #[test]
    fn the_shaders_are_the_ones_of_the_page() {
        assert!(GLASS_FRAG.contains("VIDEO_IS_RGB") && GLASS_FRAG.contains("profile(float s)"));
        assert!(GLASS_VERT.contains("FLIP_Y"));
    }

    #[test]
    fn the_modifier_is_read_as_decimal_or_hex_and_defaults_to_invalid() {
        assert_eq!(parse_modifier(None), MODIFIER_INVALID);
        assert_eq!(parse_modifier(Some("0")), 0);
        assert_eq!(parse_modifier(Some(" 0x10 ")), 16);
        assert_eq!(parse_modifier(Some("junk")), MODIFIER_INVALID);
    }

    #[test]
    fn a_signalled_fence_is_waited_for_and_an_open_one_times_out() {
        let mut fds = [0; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        assert!(!wait_fence(fds[0], 10));
        assert_eq!(unsafe { libc::write(fds[1], b"x".as_ptr() as *const c_void, 1) }, 1);
        assert!(wait_fence(fds[0], 10));
        unsafe {
            libc::close(fds[0]);
            libc::close(fds[1]);
        }
    }
}
