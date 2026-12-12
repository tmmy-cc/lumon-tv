//! The decode pass: the planes of a frame as the decoder wrote them become R'G'B' in a texture of the caller's EGL
//! context.
//!
//! The decoder writes the double-write planes with the canvas endian mask of the plane (7: the 8 bytes of every group
//! are reversed) and the display un-swaps on read. Importing the planes as 4-byte-per-texel RGBA images gives the GPU
//! the bytes as they are; the pass picks byte `p ^ mask` of its group of 8 for byte `p` of a line, expands the range,
//! applies the matrix of the stream and writes R'G'B' (not tone mapped: a PQ frame stays PQ, see `Decoded::signal`) into an
//! RGBA8 texture of the size of the plane. Row 0 of the texture is the top line of the picture.
//!
//! Usage, with the EGL context current on the calling thread:
//! ```ignore
//! let gl = Gl::load()?;                       // dlopen of libEGL and libGLESv2: the libraries of the process
//! let mut decoder = Decoder::new(&gl)?;
//! let device = Device::open()?;
//! let frame = device.get(last_pts, 100)?;      // blocks until a new frame, at most 100 ms
//! let decoded = decoder.decode(&gl, display, &frame)?;   // decoded.texture: GL_TEXTURE_2D, filtering LINEAR
//! drop(frame);                                 // the descriptors can be closed as soon as decode returned
//! ```
//! `decode` restores the framebuffer, viewport, program, buffer, active texture, the textures of units 0 and 1 and the
//! enable flags it touches; attribute array 0 is left disabled with no buffer.

use crate::egl::*;
use crate::frame::{Frame, Signal, DRM_FORMAT_ABGR8888, DRM_FORMAT_ARGB8888, VFD_FORMAT_NV21};
use std::ffi::c_void;

pub const VERTEX: &str = "#version 100\nattribute vec2 p;\nvoid main() { gl_Position = vec4(p, 0.0, 1.0); }\n";

/// The decode pass. `geom` is (width, height, texels per line, chroma lines); `flags` is (swap_uv, full range, matrix,
/// endian mask); `argb` says that the planes were imported as ARGB8888 (components in the order B, G, R, A).
pub const FRAGMENT: &str = "#version 100
precision highp float;
uniform sampler2D ty;
uniform sampler2D tuv;
uniform vec4 geom;
uniform vec4 flags;
uniform float argb;
uniform float tone;
//PQ_TO_SDR
float flip(float w, float mask, float bit) {
    float m = mod(floor(mask / bit), 2.0);
    float d = mod(floor(w / bit), 2.0);
    return w + m * (1.0 - 2.0 * d) * bit;
}
// byte p of a line as the decoder wrote it: the position of byte p in memory
float source(float p) {
    float g = floor(p / 8.0);
    float w = p - g * 8.0;
    w = flip(w, flags.w, 1.0);
    w = flip(w, flags.w, 2.0);
    w = flip(w, flags.w, 4.0);
    return g * 8.0 + w;
}
float byte_at(sampler2D t, float p, float row, float rows) {
    float s = source(p);
    float texel = floor(s / 4.0);
    float comp = s - texel * 4.0;
    vec4 v = texture2D(t, vec2((texel + 0.5) / geom.z, (row + 0.5) / rows));
    if (argb > 0.5) v = v.bgra;
    return comp < 0.5 ? v.r : (comp < 1.5 ? v.g : (comp < 2.5 ? v.b : v.a));
}
void main() {
    float x = floor(gl_FragCoord.x);
    float row = floor(gl_FragCoord.y);
    float y = byte_at(ty, x, row, geom.y);
    float cp = floor(x / 2.0) * 2.0;
    float crow = floor(row / 2.0);
    float c0 = byte_at(tuv, cp, crow, geom.w);
    float c1 = byte_at(tuv, cp + 1.0, crow, geom.w);
    vec2 c = flags.x > 0.5 ? vec2(c1, c0) : vec2(c0, c1);
    if (flags.y < 0.5) { y = (y - 16.0 / 255.0) * (255.0 / 219.0); c = (c - 128.0 / 255.0) * (255.0 / 224.0); } else { c = c - 128.0 / 255.0; }
    float cb = c.x, cr = c.y;
    vec3 rgb;
    if (flags.z < 0.5)      rgb = vec3(y + 1.402 * cr, y - 0.344136 * cb - 0.714136 * cr, y + 1.772 * cb);
    else if (flags.z < 1.5) rgb = vec3(y + 1.5748 * cr, y - 0.187324 * cb - 0.468124 * cr, y + 1.8556 * cb);
    else                    rgb = vec3(y + 1.4746 * cr, y - 0.164553 * cb - 0.571353 * cr, y + 1.8814 * cb);
    vec3 o = clamp(rgb, 0.0, 1.0);
    // a PQ coded picture is tone mapped once here, so that the glass pass samples plain SDR R'G'B'
    if (tone > 0.5) o = pq_to_sdr(o);
    gl_FragColor = vec4(o, 1.0);
}
";

/// The decode pass with `pq_to_sdr` of the glass shader (`ui/src/shaders/glass.frag`, the one source of the tone mapping) put in.
pub fn fragment_source() -> String {
    FRAGMENT.replace("//PQ_TO_SDR", pq_to_sdr_function())
}

/// Whether the chroma pairs are V first after the un-swap, which is what the pass wants to know. The `format` of the module names the
/// order of the two bytes of a pair as they lie in memory (NV21: V at the lower address). The endian mask of the plane reverses the bytes
/// of every group, and with bit 0 set (mask 7) that reverses the two bytes of each pair too: the logical pair is then the other way round.
/// (Measured on the box with a clip of colour bars: red, green, yellow, blue, magenta and cyan come out right with this rule, and as blue,
/// green, cyan, red, magenta and yellow without it.)
pub fn chroma_v_first(format: u32, endian: u32) -> bool {
    (format == VFD_FORMAT_NV21) != (endian & 1 != 0)
}

/// The text of `pq_to_sdr` in the shader of the glass.
pub fn pq_to_sdr_function() -> &'static str {
    const GLASS: &str = include_str!("../../../ui/src/shaders/glass.frag");
    let start = GLASS.find("vec3 pq_to_sdr(").expect("the glass shader has pq_to_sdr");
    let end = start + GLASS[start..].find("\n}\n").expect("pq_to_sdr ends") + 2;
    &GLASS[start..end]
}

/// The position in memory of byte `p` of a line for the canvas endian mask (the reference of the shader).
pub fn source_position(p: usize, endian: u32) -> usize {
    (p & !7) | ((p & 7) ^ (endian as usize & 7))
}

/// Bytes of a plane as the decoder writes them: the logical bytes, swapped by the mask.
pub fn swap_for_memory(logical: &[u8], endian: u32) -> Vec<u8> {
    let mut out = vec![0u8; logical.len()];
    for (p, b) in logical.iter().enumerate() {
        let s = source_position(p, endian);
        if s < out.len() {
            out[s] = *b;
        }
    }
    out
}

/// The texels per line of an image of a plane that is `width` bytes wide.
pub fn texels(width: u32) -> u32 {
    width.div_ceil(4)
}

/// How the planes are described to the pass.
#[derive(Clone, Copy, Debug)]
pub struct Params {
    pub width: u32,
    pub height: u32,
    pub nv21: bool,
    pub full_range: bool,
    pub matrix: u32,
    pub endian: u32,
    pub argb: bool,
    /// The planes carry a PQ coded picture: the pass tone maps it to SDR (BT.2020 to the primaries of the display).
    pub pq: bool,
}

pub struct Decoded {
    /// A GL_TEXTURE_2D of the decoder's context, `width` x `height`, filtering LINEAR, row 0 at the top of the picture.
    pub texture: u32,
    pub width: u32,
    pub height: u32,
    pub pts: u64,
    /// The size of the picture on the video layer, for the aspect fit.
    pub video_width: u32,
    pub video_height: u32,
    pub signal: Signal,
}

/// How the planes were imported; the first variant that the driver accepts is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Variant {
    fourcc: u32,
    modifier: bool,
}

const VARIANTS: [Variant; 4] = [
    Variant { fourcc: DRM_FORMAT_ABGR8888, modifier: false },
    Variant { fourcc: DRM_FORMAT_ABGR8888, modifier: true },
    Variant { fourcc: DRM_FORMAT_ARGB8888, modifier: false },
    Variant { fourcc: DRM_FORMAT_ARGB8888, modifier: true },
];

/// The attributes of an EGL_LINUX_DMA_BUF_EXT image of a plane read as `texels(width)` x `rows` RGBA texels.
pub fn image_attribs(width: u32, rows: u32, fourcc: u32, modifier: bool, fd: i32, offset: u32, pitch: u32) -> Vec<i32> {
    let mut a = vec![
        EGL_WIDTH, texels(width) as i32, EGL_HEIGHT, rows as i32,
        EGL_LINUX_DRM_FOURCC_EXT, fourcc as i32,
        EGL_DMA_BUF_PLANE0_FD_EXT, fd, EGL_DMA_BUF_PLANE0_OFFSET_EXT, offset as i32, EGL_DMA_BUF_PLANE0_PITCH_EXT, pitch as i32,
    ];
    if modifier {
        a.extend([EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT, 0, EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT, 0]);
    }
    a.push(EGL_NONE);
    a
}

pub struct Decoder {
    program: u32,
    vbo: u32,
    fbo: u32,
    texture: u32,
    size: (u32, u32),
    variant: Option<Variant>,
    loc: [i32; 6],
    /// Tone map a PQ picture in the pass (on by default); the test client turns it off to read the PQ coded R'G'B'.
    pub tone_map: bool,
}

static QUAD: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];

struct Saved {
    fbo: i32,
    viewport: [i32; 4],
    program: i32,
    array_buffer: i32,
    active: i32,
    tex: [i32; 2],
    enabled: [(u32, bool); 6],
}

impl Saved {
    fn take(gl: &Gl) -> Saved {
        unsafe {
            let (mut fbo, mut program, mut array_buffer, mut active) = (0, 0, 0, 0);
            let mut viewport = [0; 4];
            (gl.get_integerv)(GL_FRAMEBUFFER_BINDING, &mut fbo);
            (gl.get_integerv)(GL_VIEWPORT, viewport.as_mut_ptr());
            (gl.get_integerv)(GL_CURRENT_PROGRAM, &mut program);
            (gl.get_integerv)(GL_ARRAY_BUFFER_BINDING, &mut array_buffer);
            (gl.get_integerv)(GL_ACTIVE_TEXTURE, &mut active);
            let mut tex = [0; 2];
            for (unit, slot) in tex.iter_mut().enumerate() {
                (gl.active_texture)(GL_TEXTURE0 + unit as u32);
                (gl.get_integerv)(GL_TEXTURE_BINDING_2D, slot);
            }
            let flags = [GL_BLEND, GL_SCISSOR_TEST, GL_DEPTH_TEST, GL_STENCIL_TEST, GL_CULL_FACE, GL_DITHER];
            let enabled = flags.map(|f| (f, (gl.is_enabled)(f) != 0));
            Saved { fbo, viewport, program, array_buffer, active, tex, enabled }
        }
    }

    fn restore(&self, gl: &Gl) {
        unsafe {
            for (unit, t) in self.tex.iter().enumerate() {
                (gl.active_texture)(GL_TEXTURE0 + unit as u32);
                (gl.bind_texture)(GL_TEXTURE_2D, *t as u32);
            }
            (gl.active_texture)(self.active as u32);
            (gl.bind_buffer)(GL_ARRAY_BUFFER, self.array_buffer as u32);
            (gl.use_program)(self.program as u32);
            (gl.bind_framebuffer)(GL_FRAMEBUFFER, self.fbo as u32);
            (gl.viewport)(self.viewport[0], self.viewport[1], self.viewport[2], self.viewport[3]);
            for (f, on) in self.enabled {
                if on { (gl.enable)(f) } else { (gl.disable)(f) }
            }
        }
    }
}

impl Decoder {
    /// Compiles the pass in the current context.
    pub fn new(gl: &Gl) -> Result<Decoder, String> {
        let program = gl.program(VERTEX, &fragment_source())?;
        let mut vbo = 0;
        unsafe {
            (gl.gen_buffers)(1, &mut vbo);
            (gl.bind_buffer)(GL_ARRAY_BUFFER, vbo);
            (gl.buffer_data)(GL_ARRAY_BUFFER, std::mem::size_of_val(&QUAD) as isize, QUAD.as_ptr() as *const c_void, GL_STATIC_DRAW);
            (gl.bind_buffer)(GL_ARRAY_BUFFER, 0);
        }
        let loc = ["ty", "tuv", "geom", "flags", "argb", "tone"].map(|n| gl.uniform(program, n));
        Ok(Decoder { program, vbo, fbo: 0, texture: 0, size: (0, 0), variant: None, loc, tone_map: true })
    }

    fn target(&mut self, gl: &Gl, w: u32, h: u32) -> Result<(), String> {
        if self.size == (w, h) && self.texture != 0 {
            return Ok(());
        }
        unsafe {
            if self.texture != 0 {
                (gl.delete_textures)(1, &self.texture);
                (gl.delete_framebuffers)(1, &self.fbo);
            }
            (gl.gen_textures)(1, &mut self.texture);
            (gl.active_texture)(GL_TEXTURE0);
            (gl.bind_texture)(GL_TEXTURE_2D, self.texture);
            (gl.tex_image_2d)(GL_TEXTURE_2D, 0, GL_RGBA as i32, w as i32, h as i32, 0, GL_RGBA, GL_UNSIGNED_BYTE, std::ptr::null());
            set_sampling(gl, GL_TEXTURE_2D);
            (gl.gen_framebuffers)(1, &mut self.fbo);
            (gl.bind_framebuffer)(GL_FRAMEBUFFER, self.fbo);
            (gl.framebuffer_texture_2d)(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, self.texture, 0);
            let status = (gl.check_framebuffer_status)(GL_FRAMEBUFFER);
            if status != GL_FRAMEBUFFER_COMPLETE {
                return Err(format!("framebuffer status {status:#x}"));
            }
        }
        self.size = (w, h);
        Ok(())
    }

    /// Draws the pass from the two plane textures bound to units 0 (luma) and 1 (chroma); the caller has saved the state.
    fn draw(&self, gl: &Gl, p: &Params) {
        unsafe {
            (gl.bind_framebuffer)(GL_FRAMEBUFFER, self.fbo);
            (gl.viewport)(0, 0, p.width as i32, p.height as i32);
            for f in [GL_BLEND, GL_SCISSOR_TEST, GL_DEPTH_TEST, GL_STENCIL_TEST, GL_CULL_FACE, GL_DITHER] {
                (gl.disable)(f);
            }
            (gl.use_program)(self.program);
            (gl.uniform1i)(self.loc[0], 0);
            (gl.uniform1i)(self.loc[1], 1);
            (gl.uniform4f)(self.loc[2], p.width as f32, p.height as f32, texels(p.width) as f32, (p.height / 2) as f32);
            (gl.uniform4f)(self.loc[3], f32::from(u8::from(p.nv21)), f32::from(u8::from(p.full_range)), p.matrix as f32, (p.endian & 7) as f32);
            (gl.uniform1f)(self.loc[4], f32::from(u8::from(p.argb)));
            (gl.uniform1f)(self.loc[5], f32::from(u8::from(p.pq)));
            (gl.bind_buffer)(GL_ARRAY_BUFFER, self.vbo);
            (gl.vertex_attrib_pointer)(0, 2, GL_FLOAT, 0, 0, std::ptr::null());
            (gl.enable_vertex_attrib_array)(0);
            (gl.draw_arrays)(GL_TRIANGLE_STRIP, 0, 4);
            (gl.disable_vertex_attrib_array)(0);
        }
    }

    /// Decodes plane textures that the caller made (the test client uploads them; `decode` imports them). Returns the
    /// texture, which stays the decoder's.
    pub fn decode_textures(&mut self, gl: &Gl, p: &Params, ty: u32, tuv: u32) -> Result<u32, String> {
        let saved = Saved::take(gl);
        let result = (|| {
            self.target(gl, p.width, p.height)?;
            unsafe {
                (gl.active_texture)(GL_TEXTURE0);
                (gl.bind_texture)(GL_TEXTURE_2D, ty);
                (gl.active_texture)(GL_TEXTURE0 + 1);
                (gl.bind_texture)(GL_TEXTURE_2D, tuv);
            }
            self.draw(gl, p);
            Ok(self.texture)
        })();
        saved.restore(gl);
        result
    }

    /// Imports the two planes of a frame, runs the pass and waits for it (`glFinish`), so that the dma-buf pages can be
    /// released as soon as this returns. The first call finds out which import the driver accepts.
    pub fn decode(&mut self, gl: &Gl, display: Display, frame: &Frame) -> Result<Decoded, String> {
        use std::os::fd::AsRawFd;
        let f = &frame.info;
        if f.y_block_mode != 0 || f.uv_block_mode != 0 || f.y_bit_depth != 0 || f.uv_bit_depth != 0 {
            return Err(format!("planes with block mode {}/{} and bit depth {}/{} are not decoded", f.y_block_mode, f.uv_block_mode, f.y_bit_depth, f.uv_bit_depth));
        }
        let bind = gl.image_target_texture.ok_or("glEGLImageTargetTexture2DOES is not available")?;
        let candidates: Vec<Variant> = self.variant.map_or_else(|| VARIANTS.to_vec(), |v| vec![v]);
        let mut last = String::new();
        for v in candidates {
            let make = |fd: i32, offset: u32, pitch: u32, rows: u32| {
                let a = image_attribs(f.width, rows, v.fourcc, v.modifier, fd, offset, pitch);
                let image = unsafe { (gl.create_image)(display, std::ptr::null_mut(), EGL_LINUX_DMA_BUF_EXT, std::ptr::null_mut(), a.as_ptr()) };
                if image.is_null() { Err(format!("eglCreateImageKHR {:#x} modifier {}: error {:#x}", v.fourcc, v.modifier, unsafe { (gl.get_error)() })) } else { Ok(image) }
            };
            let y = match make(frame.y.as_raw_fd(), f.y_offset, f.y_pitch, f.height) {
                Ok(i) => i,
                Err(e) => {
                    last = e;
                    continue;
                }
            };
            let uv = match make(frame.uv.as_raw_fd(), f.uv_offset, f.uv_pitch, f.height / 2) {
                Ok(i) => i,
                Err(e) => {
                    unsafe { (gl.destroy_image)(display, y) };
                    last = e;
                    continue;
                }
            };
            let params = Params {
                width: f.width,
                height: f.height,
                nv21: chroma_v_first(f.format, f.uv_endian),
                full_range: f.range == 1,
                matrix: f.matrix,
                endian: f.y_endian,
                argb: v.fourcc == DRM_FORMAT_ARGB8888,
                pq: self.tone_map && f.signal == 1,
            };
            let mut tex = [0u32; 2];
            unsafe { (gl.gen_textures)(2, tex.as_mut_ptr()) };
            let saved = Saved::take(gl);
            let target = self.target(gl, params.width, params.height);
            for (unit, (t, image)) in tex.iter().zip([y, uv]).enumerate() {
                unsafe {
                    (gl.active_texture)(GL_TEXTURE0 + unit as u32);
                    (gl.bind_texture)(GL_TEXTURE_2D, *t);
                    bind(GL_TEXTURE_2D, image);
                    (gl.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, 0x2600);
                    (gl.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, 0x2600);
                    (gl.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
                    (gl.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
                }
            }
            let drawn = target.map(|()| self.draw(gl, &params));
            unsafe { (gl.finish)() };
            let gl_error = unsafe { (gl.get_error_gl)() };
            saved.restore(gl);
            unsafe {
                (gl.delete_textures)(2, tex.as_ptr());
                (gl.destroy_image)(display, y);
                (gl.destroy_image)(display, uv);
            }
            drawn?;
            if gl_error != 0 {
                last = format!("GL error {gl_error:#x} after the decode pass");
                continue;
            }
            self.variant = Some(v);
            return Ok(Decoded {
                texture: self.texture,
                width: f.width,
                height: f.height,
                pts: f.pts,
                video_width: f.video_width,
                video_height: f.video_height,
                signal: frame.signal(),
            });
        }
        Err(last)
    }

    /// The decoded picture as RGBA bytes, the top line first. For tests: the decoded frame stays on the GPU.
    pub fn read_back(&self, gl: &Gl) -> Vec<u8> {
        let (w, h) = self.size;
        let mut out = vec![0u8; (w * h * 4) as usize];
        let mut saved = 0;
        unsafe {
            (gl.get_integerv)(GL_FRAMEBUFFER_BINDING, &mut saved);
            (gl.bind_framebuffer)(GL_FRAMEBUFFER, self.fbo);
            (gl.read_pixels)(0, 0, w as i32, h as i32, GL_RGBA, GL_UNSIGNED_BYTE, out.as_mut_ptr() as *mut c_void);
            (gl.bind_framebuffer)(GL_FRAMEBUFFER, saved as u32);
        }
        out
    }

    /// Frees the GL objects; the context must be current.
    pub fn release(self, gl: &Gl) {
        unsafe {
            if self.texture != 0 {
                (gl.delete_textures)(1, &self.texture);
                (gl.delete_framebuffers)(1, &self.fbo);
            }
            (gl.delete_buffers)(1, &self.vbo);
            (gl.delete_program)(self.program);
        }
    }
}

pub fn set_sampling(gl: &Gl, target: u32) {
    unsafe {
        (gl.tex_parameteri)(target, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
        (gl.tex_parameteri)(target, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
        (gl.tex_parameteri)(target, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        (gl.tex_parameteri)(target, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    }
}

#[cfg(test)]
mod tests {
    /// The chroma of a pixel the way the decode pass fetches it: the two logical bytes of its pair, from the memory the decoder wrote.
    fn chroma_of_pair(memory: &[u8], pair: usize, endian: u32, format: u32) -> (u8, u8) {
        let c0 = memory[source_position(2 * pair, endian)];
        let c1 = memory[source_position(2 * pair + 1, endian)];
        if chroma_v_first(format, endian) { (c1, c0) } else { (c0, c1) }
    }

    #[test]
    fn the_chroma_order_follows_the_format_of_the_memory_and_the_endian_of_the_plane() {
        use crate::frame::{VFD_FORMAT_NV21, VFD_FORMAT_NV12};
        assert!(!chroma_v_first(VFD_FORMAT_NV21, 7), "NV21 in memory, mask 7: the logical pair is U first");
        assert!(chroma_v_first(VFD_FORMAT_NV12, 7));
        assert!(chroma_v_first(VFD_FORMAT_NV21, 0) && !chroma_v_first(VFD_FORMAT_NV12, 0));
        assert!(chroma_v_first(VFD_FORMAT_NV21, 6), "bit 0 clear: the pair is not reversed");
        // a plane the decoder wrote as NV21 (V at the lower address of each pair) with mask 7 and with mask 0: the pass finds (U, V)
        for endian in [0u32, 7] {
            let mut memory = vec![0u8; 16];
            for pair in 0..8 {
                let (u, v) = (10 + pair as u8, 200 + pair as u8);
                // the pair as the decoder wrote it into the group, in memory order
                memory[2 * pair] = v;
                memory[2 * pair + 1] = u;
            }
            // the picture pairs in the order the pass fetches them: pair j of a group of four comes from the mirrored place
            let mut found = Vec::new();
            for pair in 0..8 {
                found.push(chroma_of_pair(&memory, pair, endian, VFD_FORMAT_NV21));
            }
            for (u, v) in &found {
                assert!((10..18).contains(u) && (200..208).contains(v), "endian {endian}: {found:?}");
            }
        }
    }

    #[test]
    fn the_decode_pass_has_the_tone_mapping_of_the_glass_shader() {
        let f = super::pq_to_sdr_function();
        assert!(f.starts_with("vec3 pq_to_sdr(vec3 c) {") && f.ends_with('}'), "{f}");
        assert!(f.contains("bt2020_to_709") && f.contains("78.84375"));
        let source = super::fragment_source();
        assert!(source.contains(f) && !source.contains("//PQ_TO_SDR"));
        assert!(source.contains("if (tone > 0.5) o = pq_to_sdr(o);"));
    }

    use super::*;

    #[test]
    fn mask_7_reverses_every_group_of_eight_bytes() {
        let mapped: Vec<usize> = (0..16).map(|p| source_position(p, 7)).collect();
        assert_eq!(mapped, vec![7, 6, 5, 4, 3, 2, 1, 0, 15, 14, 13, 12, 11, 10, 9, 8]);
    }

    #[test]
    fn single_bits_swap_bytes_halves_and_words() {
        assert_eq!((0..8).map(|p| source_position(p, 1)).collect::<Vec<_>>(), vec![1, 0, 3, 2, 5, 4, 7, 6]);
        assert_eq!((0..8).map(|p| source_position(p, 2)).collect::<Vec<_>>(), vec![2, 3, 0, 1, 6, 7, 4, 5]);
        assert_eq!((0..8).map(|p| source_position(p, 4)).collect::<Vec<_>>(), vec![4, 5, 6, 7, 0, 1, 2, 3]);
        assert_eq!((0..8).map(|p| source_position(p, 0)).collect::<Vec<_>>(), (0..8).collect::<Vec<_>>());
        assert_eq!(source_position(3, 8), 3, "bit 3 of the mask is not a swap");
    }

    #[test]
    fn swapping_twice_gives_the_original_bytes() {
        let data: Vec<u8> = (0..64).collect();
        for mask in 0..8 {
            assert_eq!(swap_for_memory(&swap_for_memory(&data, mask), mask), data, "mask {mask}");
        }
    }

    #[test]
    fn a_plane_of_960_bytes_is_240_texels_per_line() {
        assert_eq!(texels(960), 240);
        assert_eq!(texels(962), 241);
    }

    #[test]
    fn the_image_of_a_plane_is_rgba_texels_with_the_pitch_of_the_plane() {
        let a = image_attribs(960, 540, DRM_FORMAT_ABGR8888, false, 9, 0, 960);
        assert!(a.windows(2).any(|w| w == [EGL_WIDTH, 240]));
        assert!(a.windows(2).any(|w| w == [EGL_HEIGHT, 540]));
        assert!(a.windows(2).any(|w| w == [EGL_DMA_BUF_PLANE0_PITCH_EXT, 960]));
        assert_eq!(a.last(), Some(&EGL_NONE));
        assert!(!a.contains(&EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT));
        let m = image_attribs(960, 540, DRM_FORMAT_ABGR8888, true, 9, 0, 960);
        assert!(m.windows(2).any(|w| w == [EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT, 0]));
        assert!(m.windows(2).any(|w| w == [EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT, 0]));
    }
}
