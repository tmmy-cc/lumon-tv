//! The interface of /dev/vframe_dmabuf (tools/kernel/dmabuf/vframe_dmabuf.h) and the colour constants of a frame.

pub const VFD_FORMAT_NV21: u32 = 2;

/// `struct vfd_get_frame`.
#[repr(C)]
#[derive(Default, Debug, Clone, Copy)]
pub struct GetFrame {
    pub size: u32,
    pub timeout_ms: u32,
    pub last_pts: u64,
    pub pts: u64,
    pub width: u32,
    pub height: u32,
    pub video_width: u32,
    pub video_height: u32,
    pub format: u32,
    pub range: u32,
    pub matrix: u32,
    pub signal: u32,
    pub y_fd: i32,
    pub y_offset: u32,
    pub y_pitch: u32,
    pub y_size: u32,
    pub uv_fd: i32,
    pub uv_offset: u32,
    pub uv_pitch: u32,
    pub uv_size: u32,
}

/// `_IOWR('F', 1, struct vfd_get_frame)` on aarch64.
pub const VFD_IOC_GET_FRAME: libc::c_ulong = (3 << 30) | ((std::mem::size_of::<GetFrame>() as libc::c_ulong) << 16) | ((b'F' as libc::c_ulong) << 8) | 1;

pub const DRM_FORMAT_NV12: u32 = fourcc(b"NV12");
pub const DRM_FORMAT_NV21: u32 = fourcc(b"NV21");
pub const DRM_FORMAT_R8: u32 = fourcc(b"R8  ");
pub const DRM_FORMAT_GR88: u32 = fourcc(b"GR88");

pub const fn fourcc(c: &[u8; 4]) -> u32 {
    c[0] as u32 | (c[1] as u32) << 8 | (c[2] as u32) << 16 | (c[3] as u32) << 24
}

/// { r from v, g from u, g from v, b from u } of the full-range matrix; the shader scales limited range itself.
pub fn matrix_coefficients(matrix: u32) -> [f32; 4] {
    match matrix {
        0 => [1.402, 0.344136, 0.714136, 1.772],
        2 => [1.4746, 0.164553, 0.571353, 1.8814],
        _ => [1.5748, 0.187324, 0.468124, 1.8556],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_request_is_88_bytes_and_the_ioctl_number_matches_the_kernel_header() {
        assert_eq!(std::mem::size_of::<GetFrame>(), 88);
        assert_eq!(VFD_IOC_GET_FRAME, 0xC058_4601);
    }

    #[test]
    fn fourcc_codes_are_those_of_drm_fourcc_h() {
        assert_eq!(DRM_FORMAT_NV12, 0x3231_564E);
        assert_eq!(DRM_FORMAT_NV21, 0x3132_564E);
        assert_eq!(DRM_FORMAT_R8, 0x2020_3852);
        assert_eq!(DRM_FORMAT_GR88, 0x3838_5247);
    }

    #[test]
    fn bt709_coefficients_give_red_for_the_red_primary() {
        let k = matrix_coefficients(1);
        // full range: Y 54, Cb 99, Cr 255 is (255, 0, 0) in BT.709
        let (y, u, v) = (54.0f32, 99.0 - 128.0, 255.0 - 128.0);
        assert!((y + k[0] * v - 255.0).abs() < 2.0);
        assert!((y - k[1] * u - k[2] * v).abs() < 2.0);
        assert!((y + k[3] * u).abs() < 2.0);
    }
}
