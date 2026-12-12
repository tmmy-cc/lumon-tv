//! What the glass shows behind it. A source hands over one decoded R'G'B' texture of the picture (in the shell's GL context);
//! the shader of the glass samples it as `u_tex` with `VIDEO_IS_RGB`.
//!
//! `KernelSource` is the frame on the video layer, decoded on the GPU from the dma-bufs of /dev/vframe_dmabuf (crates/vframe-gl);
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
    /// The picture the last `frame` returned, without asking again.
    fn current(&self) -> Option<VideoFrame>;
    /// How far the picture the source last decoded is behind the one on the video layer, in microseconds of presentation time.
    fn behind_us(&self) -> Option<i64> {
        None
    }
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

/// What a poll of /dev/vframe_dmabuf (without waiting) means for the glass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Poll {
    /// The frame on the layer is the one the source has (ETIMEDOUT) or the driver wants another try (EAGAIN, EBUSY): the last
    /// picture stays.
    Keep,
    /// There is no picture to show; the glass is translucent. The text is the reason.
    NoVideo(&'static str),
}

/// The meaning of the errno of a refused `VFD_IOC_GET_FRAME`.
pub fn classify(errno: i32) -> Poll {
    match errno {
        libc::ETIMEDOUT | libc::EAGAIN | libc::EBUSY => Poll::Keep,
        libc::ENODATA => Poll::NoVideo("no picture on the video layer"),
        libc::EOPNOTSUPP => Poll::NoVideo("the frame on the video layer has no readable planes"),
        libc::ENOTTY | libc::ENODEV => Poll::NoVideo("the module vframe_dmabuf does not answer"),
        _ => Poll::NoVideo("the module vframe_dmabuf refused the frame"),
    }
}

/// The frame of the video layer, decoded on the GPU in the shell's context.
pub struct KernelSource {
    gl: vframe_gl::egl::Gl,
    decoder: vframe_gl::decode::Decoder,
    device: vframe_gl::frame::Device,
    display: Ptr,
    last_pts: u64,
    id: u64,
    last: Option<VideoFrame>,
    note: Option<String>,
}

impl KernelSource {
    /// Opens the device and builds the decode pass; the context of `egl` is current.
    pub fn open(egl: &Egl) -> Result<KernelSource> {
        let device = vframe_gl::frame::Device::open()?;
        let gl = vframe_gl::egl::Gl::load()?;
        let decoder = vframe_gl::decode::Decoder::new(&gl)?;
        Ok(KernelSource { gl, decoder, device, display: egl.display, last_pts: 0, id: 0, last: None, note: None })
    }

    /// Logs a change of what the source can show once, not for every poll.
    fn say(&mut self, text: Option<&str>) {
        if self.note.as_deref() != text {
            if let Some(t) = text {
                eprintln!("lumon-shell: glass video: {t}");
            }
            self.note = text.map(String::from);
        }
    }
}

impl VideoSource for KernelSource {
    fn name(&self) -> &str {
        "video layer"
    }

    fn frame(&mut self, _egl: &Egl) -> Result<Option<VideoFrame>> {
        match self.device.get(self.last_pts, 0) {
            Ok(frame) => {
                let decoded = self.decoder.decode(&self.gl, self.display, &frame);
                // the descriptors are closed here: decode ended with glFinish
                drop(frame);
                match decoded {
                    Ok(d) => {
                        self.last_pts = d.pts;
                        self.id += 1;
                        // the decode pass has tone mapped a PQ picture: the glass samples plain SDR R'G'B'
                        let size = if d.video_width > 0 && d.video_height > 0 { (d.video_width as i32, d.video_height as i32) } else { (d.width as i32, d.height as i32) };
                        self.last = Some(VideoFrame { texture: d.texture, size, pq: false, id: self.id });
                        self.say(Some("showing the frame of the layer"));
                    }
                    Err(e) => {
                        // the page does not suffer from a frame that cannot be decoded: the glass keeps the last picture
                        let text = format!("decoding failed: {e}");
                        self.say(Some(&text));
                    }
                }
            }
            Err(errno) => match classify(errno) {
                Poll::Keep => {}
                Poll::NoVideo(reason) => {
                    self.last = None;
                    self.last_pts = 0;
                    self.say(Some(reason));
                }
            },
        }
        Ok(self.last)
    }

    fn current(&self) -> Option<VideoFrame> {
        self.last
    }

    fn behind_us(&self) -> Option<i64> {
        self.last?;
        // the frame is asked for without a wait and dropped at once, which closes its descriptors
        let now = self.device.get(0, 0).ok()?;
        Some(now.info.pts as i64 - self.last_pts as i64)
    }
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
        Ok(self.current())
    }

    fn current(&self) -> Option<VideoFrame> {
        Some(VideoFrame { texture: self.texture, size: self.size, pq: false, id: 1 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_errors_of_the_module_keep_the_picture_or_take_it_away() {
        assert_eq!(classify(libc::ETIMEDOUT), Poll::Keep);
        assert_eq!(classify(libc::EAGAIN), Poll::Keep);
        assert_eq!(classify(libc::EBUSY), Poll::Keep);
        assert!(matches!(classify(libc::ENODATA), Poll::NoVideo(r) if r.contains("no picture")));
        assert!(matches!(classify(libc::EOPNOTSUPP), Poll::NoVideo(r) if r.contains("no readable planes")));
        assert!(matches!(classify(libc::EIO), Poll::NoVideo(_)));
    }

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
