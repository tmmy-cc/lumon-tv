//! Direct Linux ioctl interface to Amlogic's GPL-2.0 `/dev/amstream_*` and `/dev/amvideo`
//! kernel drivers (`media_modules-aml` / `common_drivers`).

use crate::bindings::{buf_status, dec_sysinfo_t, vdec_status};
use std::ffi::{c_int, c_ulong, c_void, CString};
use std::time::Duration;

const IOC_WRITE: c_ulong = 1 << 30;
const IOC_READ: c_ulong = 2 << 30;
const IOC_RDWR: c_ulong = IOC_READ | IOC_WRITE;
const AMSTREAM_MAGIC: c_ulong = b'S' as c_ulong;

const fn iow(nr: c_ulong, size: usize) -> c_ulong {
    IOC_WRITE | ((size as c_ulong) << 16) | (AMSTREAM_MAGIC << 8) | nr
}

const fn iowr(nr: c_ulong, size: usize) -> c_ulong {
    IOC_RDWR | ((size as c_ulong) << 16) | (AMSTREAM_MAGIC << 8) | nr
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AmIoctlParm {
    data: u64,
    cmd: u32,
    reserved: [u8; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AmIoctlParmPtr {
    pointer: *const c_void,
    cmd: u32,
    len: u32,
}

#[repr(C)]
union AmIoctlExData {
    status: buf_status,
    vstatus: vdec_status,
    raw: [u8; 112],
}

#[repr(C)]
struct AmIoctlParmEx {
    data: AmIoctlExData,
    cmd: u32,
    reserved: [u8; 4],
}

const AMSTREAM_IOC_SYSINFO: c_ulong = iow(0x0a, std::mem::size_of::<c_int>());
const AMSTREAM_IOC_GET: c_ulong = iowr(0xc1, std::mem::size_of::<AmIoctlParm>());
const AMSTREAM_IOC_SET: c_ulong = iow(0xc2, std::mem::size_of::<AmIoctlParm>());
const AMSTREAM_IOC_GET_EX: c_ulong = iowr(0xc3, std::mem::size_of::<AmIoctlParmEx>());
const AMSTREAM_IOC_SET_PTR: c_ulong = iow(0xc6, std::mem::size_of::<AmIoctlParmPtr>());

// Legacy `/dev/amvideo` ioctls used as fallback if `AMSTREAM_IOC_SET` is unsupported on the control fd.
const AMSTREAM_IOC_VPAUSE: c_ulong = iow(0x17, std::mem::size_of::<c_int>());
const AMSTREAM_IOC_AVTHRESH: c_ulong = iow(0x18, std::mem::size_of::<c_int>());
const AMSTREAM_IOC_SYNCTHRESH: c_ulong = iow(0x19, std::mem::size_of::<c_int>());
const AMSTREAM_IOC_SYNCENABLE: c_ulong = iow(0x43, std::mem::size_of::<c_int>());

// `AMSTREAM_IOC_SET` sub-commands.
pub const AMSTREAM_SET_VFORMAT: u32 = 0x105;
pub const AMSTREAM_SET_TSTAMP_US64: u32 = 0x10f;
pub const AMSTREAM_PORT_INIT: u32 = 0x111;
pub const AMSTREAM_SET_VIDEO_DELAY_LIMIT_MS: u32 = 0x11a;
pub const AMSTREAM_SET_VPAUSE: u32 = 0x161;
pub const AMSTREAM_SET_AVTHRESH: u32 = 0x162;
pub const AMSTREAM_SET_SYNCTHRESH: u32 = 0x163;
pub const AMSTREAM_SET_SYNCENABLE: u32 = 0x164;
pub const AMSTREAM_SET_FRAME_BASE_PATH: u32 = 0x174;

// `AMSTREAM_IOC_SET_PTR` sub-commands.
pub const AMSTREAM_SET_PTR_CONFIGS: u32 = 0x301;
pub const AMSTREAM_SET_PTR_HDR10P_DATA: u32 = 0x302;

// `AMSTREAM_IOC_GET` / `AMSTREAM_IOC_GET_EX` sub-commands.
pub const AMSTREAM_GET_VPTS_U64: u32 = 0x815;
pub const AMSTREAM_GET_EX_VB_STATUS: u32 = 0x900;
pub const AMSTREAM_GET_EX_VDECSTAT: u32 = 0x902;

/// Open parameters saved so `reset()` can close and reopen the exact same kernel stream.
pub struct StreamConfig {
    pub device: &'static str,
    pub video_type: u32,
    pub frame_mode: bool,
    pub video_path: u32,
    pub sysinfo: dec_sysinfo_t,
    pub config: Option<CString>,
}

/// Open file descriptors for an Amlogic hardware video stream (`/dev/amstream_*` + `/dev/amvideo`).
pub struct AmStream {
    vbuf_fd: c_int,
    cntl_fd: c_int,
    cfg: StreamConfig,
}

// SAFETY: `AmStream` owns raw POSIX file descriptors and is driven from a single player thread.
unsafe impl Send for AmStream {}

fn open_retry(path: &str, flags: c_int) -> Result<c_int, String> {
    let cpath = CString::new(path).map_err(|e| e.to_string())?;
    for attempt in 0..200 {
        let fd = unsafe { libc::open(cpath.as_ptr(), flags) };
        if fd >= 0 {
            return Ok(fd);
        }
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::EBUSY) || attempt == 199 {
            return Err(format!("open {path}: {err}"));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Err(format!("open {path}: busy"))
}

fn ioctl_set_u64(fd: c_int, subcmd: u32, val: u64) -> c_int {
    let mut parm = AmIoctlParm { data: val, cmd: subcmd, reserved: [0; 4] };
    unsafe { libc::ioctl(fd, AMSTREAM_IOC_SET as _, &mut parm) }
}

fn ioctl_set_u32(fd: c_int, subcmd: u32, val: u32) -> c_int {
    ioctl_set_u64(fd, subcmd, val as u64)
}

fn ioctl_set_cntl(fd: c_int, subcmd: u32, legacy: c_ulong, val: u32) {
    if fd < 0 {
        return;
    }
    if ioctl_set_u32(fd, subcmd, val) < 0 {
        unsafe { libc::ioctl(fd, legacy as _, val as c_ulong) };
    }
}

impl AmStream {
    pub fn open(cfg: StreamConfig) -> Result<Self, String> {
        let mut s = Self { vbuf_fd: -1, cntl_fd: -1, cfg };
        s.init_handles()?;
        Ok(s)
    }

    fn init_handles(&mut self) -> Result<(), String> {
        let vbuf_fd = open_retry(self.cfg.device, libc::O_WRONLY | libc::O_NONBLOCK)?;
        let init_res = (|| -> Result<c_int, String> {
            if ioctl_set_u32(vbuf_fd, AMSTREAM_SET_VFORMAT, self.cfg.video_type) < 0 {
                return Err(format!("AMSTREAM_SET_VFORMAT({}): {}", self.cfg.video_type, std::io::Error::last_os_error()));
            }
            if self.cfg.frame_mode && ioctl_set_u32(vbuf_fd, AMSTREAM_SET_FRAME_BASE_PATH, self.cfg.video_path) < 0 {
                return Err(format!("AMSTREAM_SET_FRAME_BASE_PATH: {}", std::io::Error::last_os_error()));
            }
            if unsafe { libc::ioctl(vbuf_fd, AMSTREAM_IOC_SYSINFO as _, &self.cfg.sysinfo) } < 0 {
                return Err(format!("AMSTREAM_IOC_SYSINFO: {}", std::io::Error::last_os_error()));
            }
            if let Some(ref c) = self.cfg.config {
                let mut ptr = AmIoctlParmPtr {
                    pointer: c.as_ptr() as *const c_void,
                    cmd: AMSTREAM_SET_PTR_CONFIGS,
                    len: c.as_bytes().len() as u32,
                };
                if unsafe { libc::ioctl(vbuf_fd, AMSTREAM_IOC_SET_PTR as _, &mut ptr) } < 0 {
                    eprintln!("amstream: AMSTREAM_SET_PTR_CONFIGS failed: {}", std::io::Error::last_os_error());
                }
            }
            if ioctl_set_u32(vbuf_fd, AMSTREAM_PORT_INIT, 0) < 0 {
                return Err(format!("AMSTREAM_PORT_INIT: {}", std::io::Error::last_os_error()));
            }
            open_retry("/dev/amvideo", libc::O_RDWR)
        })();
        match init_res {
            Ok(cntl_fd) => {
                self.vbuf_fd = vbuf_fd;
                self.cntl_fd = cntl_fd;
                Ok(())
            }
            Err(e) => {
                unsafe { libc::close(vbuf_fd) };
                Err(e)
            }
        }
    }

    pub fn close(&mut self) {
        if self.cntl_fd >= 0 {
            unsafe { libc::close(self.cntl_fd) };
            self.cntl_fd = -1;
        }
        if self.vbuf_fd >= 0 {
            unsafe { libc::close(self.vbuf_fd) };
            self.vbuf_fd = -1;
        }
    }

    pub fn reset(&mut self) -> Result<(), String> {
        self.pause();
        self.close();
        self.init_handles()
    }

    pub fn pause(&self) {
        ioctl_set_cntl(self.cntl_fd, AMSTREAM_SET_VPAUSE, AMSTREAM_IOC_VPAUSE, 1);
    }

    pub fn resume(&self) {
        ioctl_set_cntl(self.cntl_fd, AMSTREAM_SET_VPAUSE, AMSTREAM_IOC_VPAUSE, 0);
    }

    pub fn set_sync_enable(&self, enable: u32) {
        ioctl_set_cntl(self.cntl_fd, AMSTREAM_SET_SYNCENABLE, AMSTREAM_IOC_SYNCENABLE, enable);
    }

    pub fn set_avthresh(&self, thresh: u32) {
        ioctl_set_cntl(self.cntl_fd, AMSTREAM_SET_AVTHRESH, AMSTREAM_IOC_AVTHRESH, thresh);
    }

    pub fn set_syncthresh(&self, thresh: u32) {
        ioctl_set_cntl(self.cntl_fd, AMSTREAM_SET_SYNCTHRESH, AMSTREAM_IOC_SYNCTHRESH, thresh);
    }

    pub fn set_video_delay_limit_ms(&self, ms: u32) {
        if self.vbuf_fd >= 0 {
            let _ = ioctl_set_u32(self.vbuf_fd, AMSTREAM_SET_VIDEO_DELAY_LIMIT_MS, ms);
        }
    }

    pub fn checkin_pts_us64(&self, pts_us: u64) {
        if self.vbuf_fd >= 0 {
            let _ = ioctl_set_u64(self.vbuf_fd, AMSTREAM_SET_TSTAMP_US64, pts_us);
        }
    }

    pub fn checkin_hdr10p(&self, data: &[u8]) {
        if self.vbuf_fd >= 0 && !data.is_empty() && data.len() <= u32::MAX as usize {
            let mut ptr = AmIoctlParmPtr {
                pointer: data.as_ptr() as *const c_void,
                cmd: AMSTREAM_SET_PTR_HDR10P_DATA,
                len: data.len() as u32,
            };
            unsafe { libc::ioctl(self.vbuf_fd, AMSTREAM_IOC_SET_PTR as _, &mut ptr) };
        }
    }

    pub fn write(&self, chunk: &[u8]) -> isize {
        if self.vbuf_fd < 0 {
            return -1;
        }
        unsafe { libc::write(self.vbuf_fd, chunk.as_ptr() as *const c_void, chunk.len()) }
    }

    pub fn buffer_status(&self) -> Option<buf_status> {
        if self.vbuf_fd < 0 {
            return None;
        }
        let mut parm = AmIoctlParmEx { data: AmIoctlExData { raw: [0; 112] }, cmd: AMSTREAM_GET_EX_VB_STATUS, reserved: [0; 4] };
        let ret = unsafe { libc::ioctl(self.vbuf_fd, AMSTREAM_IOC_GET_EX as _, &mut parm) };
        (ret == 0).then(|| unsafe { parm.data.status })
    }

    pub fn decoder_status(&self) -> Option<vdec_status> {
        if self.vbuf_fd < 0 {
            return None;
        }
        let mut parm = AmIoctlParmEx { data: AmIoctlExData { raw: [0; 112] }, cmd: AMSTREAM_GET_EX_VDECSTAT, reserved: [0; 4] };
        let ret = unsafe { libc::ioctl(self.vbuf_fd, AMSTREAM_IOC_GET_EX as _, &mut parm) };
        (ret == 0).then(|| unsafe { parm.data.vstatus })
    }

    pub fn video_pts_us(&self) -> u64 {
        if self.vbuf_fd < 0 {
            return 0;
        }
        let mut parm = AmIoctlParm { data: 0, cmd: AMSTREAM_GET_VPTS_U64, reserved: [0; 4] };
        let ret = unsafe { libc::ioctl(self.vbuf_fd, AMSTREAM_IOC_GET as _, &mut parm) };
        if ret == 0 { parm.data } else { 0 }
    }

    pub fn is_open(&self) -> bool {
        self.vbuf_fd >= 0
    }
}

impl Drop for AmStream {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ioctl_numbers_match_amlogic_uapi() {
        assert_eq!(std::mem::size_of::<AmIoctlParm>(), 16);
        assert_eq!(std::mem::size_of::<AmIoctlParmPtr>(), 16);
        assert_eq!(std::mem::size_of::<AmIoctlParmEx>(), 120);
        assert_eq!(AMSTREAM_IOC_SYSINFO, 0x4004_530a);
        assert_eq!(AMSTREAM_IOC_GET, 0xc010_53c1);
        assert_eq!(AMSTREAM_IOC_SET, 0x4010_53c2);
        assert_eq!(AMSTREAM_IOC_GET_EX, 0xc078_53c3);
        assert_eq!(AMSTREAM_IOC_SET_PTR, 0x4010_53c6);
    }
}
