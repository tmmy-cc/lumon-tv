//! Hands `/dev/vframe_dmabuf` frame descriptors to the WebKit web process over a Unix SEQPACKET
//! socket (`LUMON_VIDEO_SOCKET`) using `SCM_RIGHTS`. Only dma-buf handles and 72-byte metadata
//! travel; video pixels never enter user space.

#[cfg(target_os = "linux")]
use std::ffi::CString;
#[cfg(target_os = "linux")]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
#[cfg(target_os = "linux")]
use std::thread;
#[cfg(target_os = "linux")]
use std::time::Duration;

#[cfg(target_os = "linux")]
use crate::source::{classify, Poll};

pub const FRAME_MAGIC: u32 = 0x4C56_4631; // "LVF1"

/// Wire message sent to `WebCore::LumonVideoBackdrop` (must match `LumonVideoBackdrop::FrameMsg`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameMsg {
    pub magic: u32,
    pub active: u32,
    pub pts: u64,
    pub width: u32,
    pub height: u32,
    pub video_width: u32,
    pub video_height: u32,
    pub format: u32,
    pub range: u32,
    pub matrix: u32,
    pub signal: u32,
    pub y_offset: u32,
    pub y_pitch: u32,
    pub uv_offset: u32,
    pub uv_pitch: u32,
    pub y_endian: u32,
    pub uv_endian: u32,
}

impl FrameMsg {
    pub fn inactive() -> Self {
        Self { magic: FRAME_MAGIC, active: 0, ..Default::default() }
    }

    pub fn from_vframe(info: &vframe_gl::frame::GetFrame) -> Self {
        Self {
            magic: FRAME_MAGIC,
            active: 1,
            pts: info.pts,
            width: info.width,
            height: info.height,
            video_width: info.video_width,
            video_height: info.video_height,
            format: info.format,
            range: info.range,
            matrix: info.matrix,
            signal: info.signal,
            y_offset: info.y_offset,
            y_pitch: info.y_pitch,
            uv_offset: info.uv_offset,
            uv_pitch: info.uv_pitch,
            y_endian: info.y_endian,
            uv_endian: info.uv_endian,
        }
    }
}

pub struct VideoFeed {
    socket_path: PathBuf,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl VideoFeed {
    /// Creates the listening socket, sets `LUMON_VIDEO_SOCKET` for the web process to inherit,
    /// and starts the background feed thread. Call before spawning WebKit threads.
    #[cfg(target_os = "linux")]
    pub fn start() -> Result<Self, String> {
        let socket_path = PathBuf::from(format!("/tmp/lumon-video-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&socket_path);
        let listener = bind_seqpacket(&socket_path)?;
        // SAFETY: called once on the main thread before spawning worker or WebKit threads.
        unsafe { std::env::set_var("LUMON_VIDEO_SOCKET", &socket_path) };

        let stop = Arc::new(AtomicBool::new(false));
        let stop_worker = Arc::clone(&stop);
        let worker = thread::Builder::new()
            .name("video-feed".into())
            .spawn(move || run_feed(listener, stop_worker))
            .map_err(|e| format!("video-feed thread: {e}"))?;
        eprintln!("lumon-shell: video backdrop socket at {}", socket_path.display());
        Ok(Self { socket_path, stop, worker: Some(worker) })
    }

    #[cfg(not(target_os = "linux"))]
    pub fn start() -> Result<Self, String> {
        Err("video backdrop socket requires Linux".into())
    }
}

impl Drop for VideoFeed {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        let _ = std::fs::remove_file(&self.socket_path);
    }
}

#[cfg(target_os = "linux")]
fn bind_seqpacket(path: &std::path::Path) -> Result<OwnedFd, String> {
    let raw = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0) };
    if raw < 0 {
        return Err(format!("socket: {}", std::io::Error::last_os_error()));
    }
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    let cpath = CString::new(path.to_string_lossy().as_bytes()).map_err(|_| "invalid socket path".to_string())?;
    let bytes = cpath.as_bytes_with_nul();
    if bytes.len() > addr.sun_path.len() {
        return Err("socket path too long".into());
    }
    for (dst, &src) in addr.sun_path.iter_mut().zip(bytes.iter()) {
        *dst = src as libc::c_char;
    }
    let bind_rc = unsafe {
        libc::bind(fd.as_raw_fd(), (&addr as *const libc::sockaddr_un).cast::<libc::sockaddr>(), std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t)
    };
    if bind_rc < 0 {
        return Err(format!("bind {}: {}", path.display(), std::io::Error::last_os_error()));
    }
    let listen_rc = unsafe { libc::listen(fd.as_raw_fd(), 4) };
    if listen_rc < 0 {
        return Err(format!("listen: {}", std::io::Error::last_os_error()));
    }
    Ok(fd)
}

#[cfg(target_os = "linux")]
fn poll_readable(fd: RawFd, timeout_ms: i32) -> i32 {
    let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    unsafe { libc::poll(&mut pfd, 1, timeout_ms) }
}

#[cfg(target_os = "linux")]
fn send_frame(sock: RawFd, msg: &FrameMsg, fds: Option<[RawFd; 2]>) -> Result<(), std::io::Error> {
    let mut iov = libc::iovec { iov_base: (msg as *const FrameMsg).cast_mut().cast(), iov_len: std::mem::size_of::<FrameMsg>() };
    let mut cmsg_buf = [0u8; 64];
    let mut hdr: libc::msghdr = unsafe { std::mem::zeroed() };
    hdr.msg_iov = &mut iov;
    hdr.msg_iovlen = 1;

    if let Some(pair) = fds {
        let space = unsafe { libc::CMSG_SPACE((std::mem::size_of::<RawFd>() * 2) as u32) as usize };
        assert!(space <= cmsg_buf.len());
        hdr.msg_control = cmsg_buf.as_mut_ptr().cast();
        hdr.msg_controllen = space;
        unsafe {
            let cmsg = libc::CMSG_FIRSTHDR(&hdr);
            (*cmsg).cmsg_level = libc::SOL_SOCKET;
            (*cmsg).cmsg_type = libc::SCM_RIGHTS;
            (*cmsg).cmsg_len = libc::CMSG_LEN((std::mem::size_of::<RawFd>() * 2) as u32) as usize;
            std::ptr::copy_nonoverlapping(pair.as_ptr().cast::<u8>(), libc::CMSG_DATA(cmsg), std::mem::size_of::<RawFd>() * 2);
        }
    }

    let n = unsafe { libc::sendmsg(sock, &hdr, libc::MSG_NOSIGNAL) };
    if n < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Drains any pending 1-byte demand updates from the web process. Returns `Err(())` if the peer disconnected.
#[cfg(target_os = "linux")]
fn drain_demand(sock: RawFd, demand: &mut bool) -> Result<bool, ()> {
    let mut changed = false;
    loop {
        let mut byte = 0u8;
        let n = unsafe { libc::recv(sock, (&mut byte as *mut u8).cast(), 1, libc::MSG_DONTWAIT) };
        if n > 0 {
            let next = byte != 0;
            if *demand != next {
                *demand = next;
                changed = true;
            }
        } else if n == 0 {
            return Err(());
        } else {
            let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            if err == libc::EAGAIN || err == libc::EWOULDBLOCK {
                return Ok(changed);
            }
            if err == libc::EINTR {
                continue;
            }
            return Err(());
        }
    }
}

#[cfg(target_os = "linux")]
fn run_feed(listener: OwnedFd, stop: Arc<AtomicBool>) {
    let mut device: Option<vframe_gl::frame::Device> = None;
    let mut logged_open_err = false;

    while !stop.load(Ordering::Relaxed) {
        if poll_readable(listener.as_raw_fd(), 200) <= 0 {
            continue;
        }
        let client_raw = unsafe { libc::accept4(listener.as_raw_fd(), std::ptr::null_mut(), std::ptr::null_mut(), libc::SOCK_CLOEXEC) };
        if client_raw < 0 {
            continue;
        }
        let client = unsafe { OwnedFd::from_raw_fd(client_raw) };
        let mut demand = false;
        let mut last_pts = 0u64;
        let mut sent_active = false;

        while !stop.load(Ordering::Relaxed) {
            match drain_demand(client.as_raw_fd(), &mut demand) {
                Ok(true) if demand => {
                    // Reset PTS so the current frame is sent immediately when glass appears.
                    last_pts = 0;
                }
                Ok(_) => {}
                Err(()) => break,
            }

            if !demand {
                let _ = poll_readable(client.as_raw_fd(), 100);
                continue;
            }

            if device.is_none() {
                match vframe_gl::frame::Device::open() {
                    Ok(d) => {
                        device = Some(d);
                        logged_open_err = false;
                    }
                    Err(e) => {
                        if !logged_open_err {
                            eprintln!("lumon-shell: video backdrop device unavailable: {e}");
                            logged_open_err = true;
                        }
                        thread::sleep(Duration::from_millis(250));
                        continue;
                    }
                }
            }

            let timeout_ms = if last_pts == 0 { 0 } else { 40 };
            match device.as_ref().unwrap().get(last_pts, timeout_ms) {
                Ok(frame) => {
                    let msg = FrameMsg::from_vframe(&frame.info);
                    if send_frame(client.as_raw_fd(), &msg, Some([frame.y.as_raw_fd(), frame.uv.as_raw_fd()])).is_err() {
                        break;
                    }
                    last_pts = frame.info.pts;
                    sent_active = true;
                }
                Err(errno) => match classify(errno) {
                    Poll::Keep => {
                        if last_pts == 0 {
                            thread::sleep(Duration::from_millis(25));
                        }
                    }
                    Poll::NoVideo(_) => {
                        if sent_active {
                            if send_frame(client.as_raw_fd(), &FrameMsg::inactive(), None).is_err() {
                                break;
                            }
                            sent_active = false;
                        }
                        last_pts = 0;
                        thread::sleep(Duration::from_millis(50));
                    }
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_msg_matches_cpp_layout_and_magic() {
        assert_eq!(std::mem::size_of::<FrameMsg>(), 72);
        let empty = FrameMsg::inactive();
        assert_eq!(empty.magic, 0x4C56_4631);
        assert_eq!(empty.active, 0);
    }

    #[test]
    fn frame_msg_copies_vframe_fields() {
        let info = vframe_gl::frame::GetFrame {
            pts: 90_000,
            width: 1920,
            height: 1080,
            video_width: 3840,
            video_height: 1600,
            format: 2,
            range: 0,
            matrix: 2,
            signal: 1,
            y_offset: 64,
            y_pitch: 1920,
            uv_offset: 128,
            uv_pitch: 1920,
            y_endian: 7,
            uv_endian: 7,
            ..Default::default()
        };
        let msg = FrameMsg::from_vframe(&info);
        assert_eq!(msg.magic, FRAME_MAGIC);
        assert_eq!(msg.active, 1);
        assert_eq!((msg.pts, msg.width, msg.height, msg.video_width, msg.video_height), (90_000, 1920, 1080, 3840, 1600));
        assert_eq!((msg.format, msg.matrix, msg.signal, msg.y_endian), (2, 2, 1, 7));
    }
}
