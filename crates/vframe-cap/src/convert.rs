//! Conversion of an NV12/NV21 frame, 8-bit or P010 (10 bits in the upper bits of 16-bit words), to a small
//! picture. Every output pixel takes the nearest source sample. The block layouts are the canvas block modes of
//! the Amlogic video layers: linear, 32x32 and 64x32 bytes.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Matrix {
    Bt601,
    Bt709,
    Bt2020,
}

/// A plane in memory; `stride` is in bytes per line, or per block row for the blocked layouts.
#[derive(Clone, Debug)]
pub struct Plane<'a> {
    pub data: &'a [u8],
    pub stride: usize,
    pub blk: u32,
}

impl Plane<'_> {
    fn offset(&self, x_byte: usize, line: usize) -> usize {
        let bw = match self.blk {
            1 => 32,
            2 => 64,
            _ => return line * self.stride + x_byte,
        };
        let per_row = self.stride / bw;
        ((line / 32) * per_row + x_byte / bw) * (bw * 32) + (line % 32) * bw + x_byte % bw
    }

    fn byte(&self, x_byte: usize, line: usize) -> Option<u8> {
        self.data.get(self.offset(x_byte, line)).copied()
    }
}

pub struct Frame<'a> {
    pub width: usize,
    pub height: usize,
    pub p010: bool,
    /// The chroma pairs are V then U (NV21).
    pub vu: bool,
    pub full_range: bool,
    pub matrix: Matrix,
    pub y: Plane<'a>,
    pub uv: Plane<'a>,
}

/// { y scale, r from cr, g from cb, g from cr, b from cb } in 1/256.
fn coefficients(matrix: Matrix, full: bool) -> [i32; 5] {
    match (full, matrix) {
        (false, Matrix::Bt601) => [298, 409, 100, 208, 516],
        (false, Matrix::Bt709) => [298, 459, 55, 136, 541],
        (false, Matrix::Bt2020) => [298, 430, 48, 167, 548],
        (true, Matrix::Bt601) => [256, 359, 88, 183, 454],
        (true, Matrix::Bt709) => [256, 403, 48, 120, 475],
        (true, Matrix::Bt2020) => [256, 378, 42, 146, 482],
    }
}

/// Blue-green-red bytes, like /dev/amvideocap0, at `dw` x `dh`.
pub fn convert(frame: &Frame, dw: usize, dh: usize) -> Result<Vec<u8>, String> {
    let bps = if frame.p010 { 2 } else { 1 };
    if frame.width == 0 || frame.height == 0 || dw == 0 || dh == 0 {
        return Err("empty size".into());
    }
    if frame.width * bps > frame.y.stride {
        return Err(format!("stride {} is shorter than the picture ({} bytes)", frame.y.stride, frame.width * bps));
    }
    let k = coefficients(frame.matrix, frame.full_range);
    let mut out = Vec::with_capacity(dw * dh * 3);
    for oy in 0..dh {
        let sy = (2 * oy + 1) * frame.height / (2 * dh);
        for ox in 0..dw {
            let sx = (2 * ox + 1) * frame.width / (2 * dw);
            let cx = (sx / 2) * 2 * bps;
            let at = |p: &Plane, x: usize, line: usize| p.byte(x, line).ok_or_else(|| "the plane is shorter than the picture".to_string());
            let (y, mut cb, mut cr) = if frame.p010 {
                (at(&frame.y, sx * 2 + 1, sy)?, at(&frame.uv, cx + 1, sy / 2)?, at(&frame.uv, cx + 3, sy / 2)?)
            } else {
                (at(&frame.y, sx, sy)?, at(&frame.uv, cx, sy / 2)?, at(&frame.uv, cx + 1, sy / 2)?)
            };
            if frame.vu {
                std::mem::swap(&mut cb, &mut cr);
            }
            let (y, cb, cr) = (i32::from(y), i32::from(cb) - 128, i32::from(cr) - 128);
            let yy = (if frame.full_range { y } else { y - 16 }) * k[0];
            let r = (yy + k[1] * cr + 128) >> 8;
            let g = (yy - k[2] * cb - k[3] * cr + 128) >> 8;
            let b = (yy + k[4] * cb + 128) >> 8;
            out.extend([b, g, r].map(|v| v.clamp(0, 255) as u8));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 256;
    const H: usize = 128;

    fn ramp(x: usize, y: usize) -> u8 {
        16 + ((x / 4 + y / 4) % 220) as u8
    }

    /// Writes the test picture in the layout; the sample value of the 10-bit variants sits in the upper byte.
    fn build(p010: bool, blk: u32, luma: impl Fn(usize, usize) -> u8, cb: u8, cr: u8) -> (Vec<u8>, Vec<u8>, usize) {
        let bps = if p010 { 2 } else { 1 };
        let stride = if blk == 0 { W * bps + 64 } else { (W * bps).next_multiple_of(64) };
        let mut y = vec![0u8; stride * H.next_multiple_of(32)];
        let mut uv = vec![0u8; stride * H.next_multiple_of(32) / 2];
        let ply = Plane { data: &[], stride, blk };
        let off = |x: usize, line: usize| ply.offset(x, line);
        for line in 0..H {
            for x in 0..W {
                y[off(x * bps + bps - 1, line)] = luma(x, line);
            }
        }
        for line in 0..H / 2 {
            for x in 0..W / 2 {
                uv[off(x * 2 * bps + bps - 1, line)] = cb;
                uv[off(x * 2 * bps + 2 * bps - 1, line)] = cr;
            }
        }
        (y, uv, stride)
    }

    fn frame<'a>(y: &'a [u8], uv: &'a [u8], stride: usize, p010: bool, blk: u32) -> Frame<'a> {
        Frame {
            width: W,
            height: H,
            p010,
            vu: false,
            full_range: false,
            matrix: Matrix::Bt709,
            y: Plane { data: y, stride, blk },
            uv: Plane { data: uv, stride, blk },
        }
    }

    #[test]
    fn every_layout_and_bit_depth_gives_the_same_picture() {
        let (y, uv, s) = build(false, 0, ramp, 100, 160);
        let reference = convert(&frame(&y, &uv, s, false, 0), 64, 32).unwrap();
        for p010 in [false, true] {
            for blk in 0..3 {
                let (y, uv, s) = build(p010, blk, ramp, 100, 160);
                assert_eq!(convert(&frame(&y, &uv, s, p010, blk), 64, 32).unwrap(), reference, "p010 {p010} blk {blk}");
            }
        }
    }

    #[test]
    fn neutral_grey_stays_grey() {
        let (y, uv, s) = build(true, 2, |_, _| 126, 128, 128);
        let out = convert(&frame(&y, &uv, s, true, 2), 8, 8).unwrap();
        assert!(out.chunks(3).all(|p| p[0] == p[1] && p[1] == p[2] && p[0].abs_diff(130) <= 2));
    }

    #[test]
    fn red_in_bt709_and_the_nv21_order() {
        let (y, uv, s) = build(false, 0, |_, _| 63, 102, 240);
        let out = convert(&frame(&y, &uv, s, false, 0), 8, 8).unwrap();
        assert!(out[2] > 245 && out[1] < 12 && out[0] < 12, "{:?}", &out[..3]);
        let mut f = frame(&y, &uv, s, false, 0);
        f.vu = true;
        let out = convert(&f, 8, 8).unwrap();
        assert!(out[0] > 245 && out[2] < 100, "{:?}", &out[..3]);
    }

    #[test]
    fn a_short_stride_or_plane_is_refused() {
        let (y, uv, _) = build(false, 0, ramp, 100, 160);
        assert!(convert(&frame(&y, &uv, 8, false, 0), 8, 8).is_err());
        assert!(convert(&frame(&y[..100], &uv, W + 64, false, 0), 8, 8).is_err());
    }
}
