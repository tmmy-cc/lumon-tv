//! What the glass shows behind it. A source hands over one decoded R'G'B' texture of the picture (in the shell's GL context);
//! the shader of the glass samples it as `u_tex` with `VIDEO_IS_RGB`.
//!
//! `TestSource` is a procedural picture for checking the pass without a video.

use crate::egl::*;

/// The picture a source offers now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoFrame {
    pub texture: GLuint,
    pub size: (i32, i32),
    /// The picture is PQ coded and the shader tone maps it.
    pub pq: bool,
    /// Changes whenever the picture does, so that the glass is drawn again.
    pub id: u64,
}

pub trait VideoSource {
    fn name(&self) -> &str;
    /// The newest picture; None while the source has none. The GL context is current.
    fn frame(&mut self, egl: &Egl) -> Result<Option<VideoFrame>>;
}

/// The pixels of the test picture, RGBA, `w` x `h`: a colour gradient with a grid, bars along the top and a bright disc, so
/// that bending, frost and colour fringes are all visible.
pub fn test_pattern(w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![255u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
            let mut rgb = [fx, 0.35 + 0.4 * fy, 1.0 - fx];
            if y < h / 8 {
                let bar = x * 8 / w;
                rgb = [(bar & 1) as f32, ((bar >> 1) & 1) as f32, ((bar >> 2) & 1) as f32];
            } else if x % (w / 16).max(1) < 2 || y % (h / 9).max(1) < 2 {
                rgb = [0.05, 0.05, 0.08];
            }
            let (dx, dy) = (fx - 0.62, fy - 0.58);
            if dx * dx + dy * dy < 0.012 {
                rgb = [1.0, 0.95, 0.8];
            }
            let i = (y * w + x) * 4;
            for c in 0..3 {
                out[i + c] = (rgb[c].clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
    }
    out
}

pub struct TestSource {
    texture: GLuint,
    size: (i32, i32),
}

impl TestSource {
    pub fn new(egl: &Egl) -> Result<TestSource> {
        let size = (960usize, 540usize);
        let pixels = test_pattern(size.0, size.1);
        let mut texture = 0;
        unsafe {
            (egl.gl.gen_textures)(1, &mut texture);
            (egl.gl.bind_texture)(GL_TEXTURE_2D, texture);
            (egl.gl.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
            (egl.gl.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
            (egl.gl.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
            (egl.gl.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
            (egl.gl.tex_image_2d)(GL_TEXTURE_2D, 0, GL_RGBA8, size.0 as GLint, size.1 as GLint, 0, GL_RGBA, GL_UNSIGNED_BYTE, pixels.as_ptr() as *const _);
        }
        Ok(TestSource { texture, size: (size.0 as i32, size.1 as i32) })
    }
}

impl VideoSource for TestSource {
    fn name(&self) -> &str {
        "test picture"
    }

    fn frame(&mut self, _egl: &Egl) -> Result<Option<VideoFrame>> {
        Ok(Some(VideoFrame { texture: self.texture, size: self.size, pq: false, id: 1 }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_test_pattern_has_the_size_it_is_asked_for_and_is_opaque() {
        let p = test_pattern(64, 36);
        assert_eq!(p.len(), 64 * 36 * 4);
        assert!(p.chunks(4).all(|px| px[3] == 255));
        assert_eq!(p, test_pattern(64, 36));
    }

    #[test]
    fn the_pattern_has_bars_on_top_a_gradient_below_and_a_bright_disc() {
        let (w, h) = (160usize, 90usize);
        let p = test_pattern(w, h);
        let at = |x: usize, y: usize| &p[(y * w + x) * 4..(y * w + x) * 4 + 3];
        // the first bar is black, the second red
        assert_eq!(at(3, 3), [0, 0, 0]);
        assert_eq!(at(w / 8 + 3, 3), [255, 0, 0]);
        // the disc around (0.62, 0.58)
        assert_eq!(at((0.62 * w as f32) as usize + 1, (0.58 * h as f32) as usize + 1), [255, 242, 204]);
        // the gradient runs from blue-ish on the left to red-ish on the right
        let (left, right) = (at(5, 75), at(w - 5, 75));
        assert!(left[2] > left[0] && right[0] > right[2]);
    }
}
