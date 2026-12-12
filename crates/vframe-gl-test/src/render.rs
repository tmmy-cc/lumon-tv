//! The shaders and the rendering of one frame into an RGBA framebuffer.

use crate::egl::*;
use crate::frame::{matrix_coefficients, GetFrame, DRM_FORMAT_NV12, DRM_FORMAT_NV21, VFD_FORMAT_NV21};
use std::ffi::c_void;

pub const VERTEX: &str = "#version 100\nattribute vec2 p; varying vec2 uv;\nvoid main() { uv = vec2(p.x * 0.5 + 0.5, p.y * 0.5 + 0.5); gl_Position = vec4(p, 0.0, 1.0); }\n";

/// Two textures, Y as one channel and the interleaved chroma as two; the matrix is our own.
pub const FRAGMENT_PLANES: &str = "#version 100
precision mediump float;
varying vec2 uv;
uniform sampler2D ty;
uniform sampler2D tuv;
uniform vec4 k;
uniform float full;
uniform float swap_uv;
uniform float dbg;
void main() {
    float y = texture2D(ty, uv).r;
    vec2 c = texture2D(tuv, uv).rg;
    if (swap_uv > 0.5) c = c.gr;
    if (dbg > 0.5) { gl_FragColor = vec4(dbg < 1.5 ? y : (dbg < 2.5 ? c.x : c.y)); gl_FragColor.a = 1.0; return; }
    vec2 d = c - 128.0 / 255.0;
    if (full < 0.5) { y = (y - 16.0 / 255.0) * (255.0 / 219.0); d = d * (255.0 / 224.0); }
    vec3 rgb = vec3(y + k.x * d.y, y - k.y * d.x - k.z * d.y, y + k.w * d.x);
    gl_FragColor = vec4(clamp(rgb, 0.0, 1.0), 1.0);
}
";

/// One external texture: the driver converts.
pub const FRAGMENT_EXTERNAL: &str = "#version 100
#extension GL_OES_EGL_image_external : require
precision mediump float;
varying vec2 uv;
uniform samplerExternalOES t;
void main() { gl_FragColor = vec4(texture2D(t, uv).rgb, 1.0); }
";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Planes,
    External,
}

pub struct Target {
    pub width: i32,
    pub height: i32,
    fbo: u32,
    _tex: u32,
}

impl Target {
    pub fn new(gl: &Gl, width: i32, height: i32) -> Result<Target, String> {
        unsafe {
            let (mut tex, mut fbo) = (0, 0);
            (gl.gen_textures)(1, &mut tex);
            (gl.bind_texture)(GL_TEXTURE_2D, tex);
            (gl.tex_image_2d)(GL_TEXTURE_2D, 0, GL_RGBA as i32, width, height, 0, GL_RGBA, GL_UNSIGNED_BYTE, std::ptr::null());
            (gl.gen_framebuffers)(1, &mut fbo);
            (gl.bind_framebuffer)(GL_FRAMEBUFFER, fbo);
            (gl.framebuffer_texture_2d)(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, tex, 0);
            let status = (gl.check_framebuffer_status)(GL_FRAMEBUFFER);
            if status != GL_FRAMEBUFFER_COMPLETE {
                return Err(format!("framebuffer status {status:#x}"));
            }
            Ok(Target { width, height, fbo, _tex: tex })
        }
    }

    /// RGBA bytes, the bottom row of the framebuffer first, which is the top line of the picture.
    pub fn read(&self, gl: &Gl) -> Vec<u8> {
        let mut out = vec![0u8; (self.width * self.height * 4) as usize];
        unsafe {
            (gl.bind_framebuffer)(GL_FRAMEBUFFER, self.fbo);
            (gl.read_pixels)(0, 0, self.width, self.height, GL_RGBA, GL_UNSIGNED_BYTE, out.as_mut_ptr() as *mut c_void);
        }
        out
    }
}

pub struct Renderer {
    program: u32,
    loc_ty: i32,
    loc_tuv: i32,
    loc_k: i32,
    loc_full: i32,
    loc_swap: i32,
    loc_dbg: i32,
    loc_t: i32,
}

static QUAD: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];

impl Renderer {
    pub fn new(gl: &Gl, mode: Mode) -> Result<Renderer, String> {
        let program = gl.program(VERTEX, if mode == Mode::Planes { FRAGMENT_PLANES } else { FRAGMENT_EXTERNAL })?;
        Ok(Renderer {
            program,
            loc_ty: gl.uniform(program, "ty"),
            loc_tuv: gl.uniform(program, "tuv"),
            loc_k: gl.uniform(program, "k"),
            loc_full: gl.uniform(program, "full"),
            loc_swap: gl.uniform(program, "swap_uv"),
            loc_dbg: gl.uniform(program, "dbg"),
            loc_t: gl.uniform(program, "t"),
        })
    }

    /// Draws the textures bound to units 0 (Y or external) and 1 (chroma) over the whole target.
    pub fn draw(&self, gl: &Gl, target: &Target, matrix: u32, full: bool, nv21: bool) {
        unsafe {
            (gl.bind_framebuffer)(GL_FRAMEBUFFER, target.fbo);
            (gl.viewport)(0, 0, target.width, target.height);
            (gl.use_program)(self.program);
            let k = matrix_coefficients(matrix);
            (gl.uniform1i)(self.loc_ty, 0);
            (gl.uniform1i)(self.loc_tuv, 1);
            (gl.uniform1i)(self.loc_t, 0);
            (gl.uniform4f)(self.loc_k, k[0], k[1], k[2], k[3]);
            (gl.uniform1f)(self.loc_full, if full { 1.0 } else { 0.0 });
            (gl.uniform1f)(self.loc_swap, if nv21 { 1.0 } else { 0.0 });
            let dbg = std::env::var("VFRAME_DEBUG_CHANNEL").ok().and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
            (gl.uniform1f)(self.loc_dbg, dbg);
            (gl.vertex_attrib_pointer)(0, 2, GL_FLOAT, 0, 0, QUAD.as_ptr() as *const c_void);
            (gl.enable_vertex_attrib_array)(0);
            (gl.draw_arrays)(GL_TRIANGLE_STRIP, 0, 4);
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

/// The attributes of an EGL_LINUX_DMA_BUF_EXT image of one plane of a frame (R8 or GR88).
pub fn plane_attribs(width: u32, height: u32, fourcc: u32, fd: i32, offset: u32, pitch: u32) -> Vec<i32> {
    vec![
        EGL_WIDTH, width as i32, EGL_HEIGHT, height as i32,
        EGL_LINUX_DRM_FOURCC_EXT, fourcc as i32,
        EGL_DMA_BUF_PLANE0_FD_EXT, fd, EGL_DMA_BUF_PLANE0_OFFSET_EXT, offset as i32, EGL_DMA_BUF_PLANE0_PITCH_EXT, pitch as i32,
        EGL_NONE,
    ]
}

/// The attributes of an image of both planes as NV12 or NV21 with the colour hints of the frame.
pub fn nv12_attribs(f: &GetFrame) -> Vec<i32> {
    let fourcc = if f.format == VFD_FORMAT_NV21 { DRM_FORMAT_NV21 } else { DRM_FORMAT_NV12 };
    vec![
        EGL_WIDTH, f.width as i32, EGL_HEIGHT, f.height as i32,
        EGL_LINUX_DRM_FOURCC_EXT, fourcc as i32,
        EGL_DMA_BUF_PLANE0_FD_EXT, f.y_fd, EGL_DMA_BUF_PLANE0_OFFSET_EXT, f.y_offset as i32, EGL_DMA_BUF_PLANE0_PITCH_EXT, f.y_pitch as i32,
        EGL_DMA_BUF_PLANE1_FD_EXT, f.uv_fd, EGL_DMA_BUF_PLANE1_OFFSET_EXT, f.uv_offset as i32, EGL_DMA_BUF_PLANE1_PITCH_EXT, f.uv_pitch as i32,
        EGL_YUV_COLOR_SPACE_HINT_EXT, match f.matrix { 0 => EGL_ITU_REC601_EXT, 2 => EGL_ITU_REC2020_EXT, _ => EGL_ITU_REC709_EXT },
        EGL_SAMPLE_RANGE_HINT_EXT, if f.range == 1 { EGL_YUV_FULL_RANGE_EXT } else { EGL_YUV_NARROW_RANGE_EXT },
        EGL_NONE,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::DRM_FORMAT_R8;

    #[test]
    fn the_plane_images_describe_one_plane_each() {
        let a = plane_attribs(960, 540, DRM_FORMAT_R8, 7, 0x800, 960);
        assert_eq!(a.last(), Some(&EGL_NONE));
        assert!(a.windows(2).any(|w| w == [EGL_DMA_BUF_PLANE0_FD_EXT, 7]));
        assert!(a.windows(2).any(|w| w == [EGL_DMA_BUF_PLANE0_OFFSET_EXT, 0x800]));
        assert!(!a.contains(&EGL_DMA_BUF_PLANE1_FD_EXT));
    }

    #[test]
    fn the_nv12_image_names_both_planes_and_the_colour_hints() {
        let f = GetFrame { width: 960, height: 540, format: VFD_FORMAT_NV21, matrix: 2, range: 0, y_fd: 5, uv_fd: 6, y_pitch: 960, uv_pitch: 960, ..Default::default() };
        let a = nv12_attribs(&f);
        assert!(a.windows(2).any(|w| w == [EGL_LINUX_DRM_FOURCC_EXT, DRM_FORMAT_NV21 as i32]));
        assert!(a.windows(2).any(|w| w == [EGL_DMA_BUF_PLANE1_FD_EXT, 6]));
        assert!(a.windows(2).any(|w| w == [EGL_YUV_COLOR_SPACE_HINT_EXT, EGL_ITU_REC2020_EXT]));
        assert!(a.windows(2).any(|w| w == [EGL_SAMPLE_RANGE_HINT_EXT, EGL_YUV_NARROW_RANGE_EXT]));
        assert_eq!(a.len() % 2, 1, "pairs and the terminator");
    }
}
