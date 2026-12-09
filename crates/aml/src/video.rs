//! The frame queue of the Amlogic video path.
//!
//! With the frame-based AMVIDEO path, decoded frames are handed to the V4L2 device `/dev/video10`
//! (amlvideo). `VIDIOC_DQBUF` returns the next decoded frame (index and presentation time);
//! `VIDIOC_QBUF` with that index shows it, and with the DONE flag drops it. A frame that is
//! never dequeued stalls the decoder after two frames.

use crate::Result;
use std::fs::OpenOptions;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;

const V4L2_BUF_TYPE_VIDEO_CAPTURE: u32 = 1;
const V4L2_BUF_FLAG_DONE: u32 = 0x4;

/// `struct v4l2_buffer` on a 64-bit Linux target (88 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
struct V4l2Buffer {
    index: u32,
    type_: u32,
    bytesused: u32,
    flags: u32,
    field: u32,
    timestamp_sec: i64,
    timestamp_usec: i64,
    timecode: [u8; 16],
    sequence: u32,
    memory: u32,
    m: u64,
    length: u32,
    reserved2: u32,
    request_fd: i32,
}

const fn iowr(nr: u32, size: usize) -> libc::c_ulong {
    ((3u32 << 30) | ((size as u32) << 16) | ((b'V' as u32) << 8) | nr) as libc::c_ulong
}
const VIDIOC_QBUF: libc::c_ulong = iowr(15, std::mem::size_of::<V4l2Buffer>());
const VIDIOC_DQBUF: libc::c_ulong = iowr(17, std::mem::size_of::<V4l2Buffer>());

/// A decoded frame waiting to be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    pub index: u32,
    /// Presentation time in microseconds, as given to the decoder.
    pub pts_us: u64,
}

pub struct VideoOutput {
    file: std::fs::File,
}

impl VideoOutput {
    pub fn open() -> Result<VideoOutput> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open("/dev/video10")
            .map_err(|e| format!("/dev/video10: {e}"))?;
        Ok(VideoOutput { file })
    }

    /// The next decoded frame, `None` when there is none yet.
    pub fn dequeue(&self) -> Result<Option<Frame>> {
        let mut buffer: V4l2Buffer = unsafe { std::mem::zeroed() };
        buffer.type_ = V4L2_BUF_TYPE_VIDEO_CAPTURE;
        let ret = unsafe { libc::ioctl(self.file.as_raw_fd(), VIDIOC_DQBUF, &mut buffer) };
        if ret < 0 {
            let error = std::io::Error::last_os_error();
            return if error.raw_os_error() == Some(libc::EAGAIN) { Ok(None) } else { Err(format!("VIDIOC_DQBUF: {error}")) };
        }
        Ok(Some(Frame { index: buffer.index, pts_us: ((buffer.timestamp_sec as u64) << 32) | (buffer.timestamp_usec as u32 as u64) }))
    }

    /// Shows the frame, or drops it.
    pub fn queue(&self, index: u32, drop: bool) -> Result<()> {
        let mut buffer: V4l2Buffer = unsafe { std::mem::zeroed() };
        buffer.type_ = V4L2_BUF_TYPE_VIDEO_CAPTURE;
        buffer.index = index;
        if drop {
            buffer.flags |= V4L2_BUF_FLAG_DONE;
        }
        let ret = unsafe { libc::ioctl(self.file.as_raw_fd(), VIDIOC_QBUF, &mut buffer) };
        if ret < 0 {
            return Err(format!("VIDIOC_QBUF: {}", std::io::Error::last_os_error()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v4l2_buffer_has_the_kernel_layout() {
        assert_eq!(std::mem::size_of::<V4l2Buffer>(), 88);
        assert_eq!(std::mem::offset_of!(V4l2Buffer, timestamp_sec), 24);
        assert_eq!(std::mem::offset_of!(V4l2Buffer, sequence), 56);
        assert_eq!(std::mem::offset_of!(V4l2Buffer, m), 64);
        assert_eq!(std::mem::offset_of!(V4l2Buffer, request_fd), 80);
    }

    #[test]
    fn ioctl_numbers_match_the_kernel_headers() {
        assert_eq!(VIDIOC_QBUF, 0xC058560F);
        assert_eq!(VIDIOC_DQBUF, 0xC0585611);
    }
}
