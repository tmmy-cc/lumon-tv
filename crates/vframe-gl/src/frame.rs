//! The interface of /dev/vframe_dmabuf (tools/kernel/dmabuf/vframe_dmabuf.h): the ioctl and the frame it returns.

use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

pub const VFD_FORMAT_NV12: u32 = 1;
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
    pub y_endian: u32,
    pub y_block_mode: u32,
    pub y_bit_depth: u32,
    pub uv_endian: u32,
    pub uv_block_mode: u32,
    pub uv_bit_depth: u32,
}

/// `_IOWR('F', 1, struct vfd_get_frame)` on aarch64.
pub const VFD_IOC_GET_FRAME: libc::c_ulong = (3 << 30) | ((std::mem::size_of::<GetFrame>() as libc::c_ulong) << 16) | ((b'F' as libc::c_ulong) << 8) | 1;

pub const DRM_FORMAT_NV12: u32 = fourcc(b"NV12");
pub const DRM_FORMAT_NV21: u32 = fourcc(b"NV21");
pub const DRM_FORMAT_ABGR8888: u32 = fourcc(b"AB24");
pub const DRM_FORMAT_ARGB8888: u32 = fourcc(b"AR24");

pub const fn fourcc(c: &[u8; 4]) -> u32 {
    c[0] as u32 | (c[1] as u32) << 8 | (c[2] as u32) << 16 | (c[3] as u32) << 24
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Sdr,
    Pq,
    Hlg,
}

impl Signal {
    pub fn from_raw(v: u32) -> Signal {
        match v {
            1 => Signal::Pq,
            2 => Signal::Hlg,
            _ => Signal::Sdr,
        }
    }
}

/// A frame of the video layer: what the ioctl returned and the two planes as owned descriptors, which are closed when
/// the frame is dropped.
pub struct Frame {
    pub info: GetFrame,
    pub y: OwnedFd,
    pub uv: OwnedFd,
}

impl Frame {
    pub fn signal(&self) -> Signal {
        Signal::from_raw(self.info.signal)
    }
}

pub struct Device(File);

impl Device {
    pub fn open() -> Result<Device, String> {
        File::options().read(true).write(true).open("/dev/vframe_dmabuf").map(Device).map_err(|e| format!("/dev/vframe_dmabuf: {e}"))
    }

    /// Waits up to `timeout_ms` for a frame other than `last_pts` (0: the current frame). The error is the errno:
    /// ENODATA nothing on the layer, ETIMEDOUT no new frame, EOPNOTSUPP no readable planes, EAGAIN try again.
    pub fn get(&self, last_pts: u64, timeout_ms: u32) -> Result<Frame, i32> {
        let mut f = GetFrame { size: std::mem::size_of::<GetFrame>() as u32, timeout_ms, last_pts, ..Default::default() };
        let r = unsafe { libc::ioctl(self.0.as_raw_fd(), VFD_IOC_GET_FRAME, &mut f) };
        if r < 0 {
            return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(0));
        }
        // SAFETY: the kernel installed both descriptors for this process; nothing else owns them.
        Ok(Frame { info: f, y: unsafe { OwnedFd::from_raw_fd(f.y_fd) }, uv: unsafe { OwnedFd::from_raw_fd(f.uv_fd) } })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_request_is_112_bytes_and_the_ioctl_number_matches_the_kernel_header() {
        assert_eq!(std::mem::size_of::<GetFrame>(), 112);
        assert_eq!(VFD_IOC_GET_FRAME, 0xC070_4601);
    }

    #[test]
    fn fourcc_codes_are_those_of_drm_fourcc_h() {
        assert_eq!(DRM_FORMAT_NV12, 0x3231_564E);
        assert_eq!(DRM_FORMAT_NV21, 0x3132_564E);
        assert_eq!(DRM_FORMAT_ABGR8888, 0x3432_4241);
        assert_eq!(DRM_FORMAT_ARGB8888, 0x3432_5241);
    }

    #[test]
    fn the_signal_follows_the_values_of_the_header() {
        assert_eq!([0, 1, 2, 9].map(Signal::from_raw), [Signal::Sdr, Signal::Pq, Signal::Hlg, Signal::Sdr]);
    }
}
