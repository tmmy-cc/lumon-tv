//! Runtime-loaded `libavcodec` audio decoder fallback for formats not decoded by Symphonia
//! (Opus, WMA, and software-decoded AC-3 / E-AC-3 / DTS / TrueHD when passthrough is off).
//!
//! Uses `libloading` at runtime so the binary has no compile-time FFmpeg linkage and degrades
//! gracefully if `libavcodec` is absent on the host.

use libloading::Library;
use std::ffi::{c_char, c_int, c_void, CString};
use std::sync::OnceLock;

/// Frozen head of FFmpeg's `AVPacket` (FFmpeg 4–9, 64-bit).
#[repr(C)]
struct AvPacketHead {
    buf: *mut c_void,
    pts: i64,
    dts: i64,
    data: *mut u8,
    size: c_int,
}

/// Frozen head of FFmpeg's `AVFrame` (FFmpeg 4–9, 64-bit).
#[repr(C)]
struct AvFrameHead {
    data: [*mut u8; 8],
    linesize: [c_int; 8],
    extended_data: *mut *mut u8,
    width: c_int,
    height: c_int,
    nb_samples: c_int,
    format: c_int,
}

const AV_SAMPLE_FMT_S16: c_int = 1;
const AV_SAMPLE_FMT_S32: c_int = 2;
const AV_SAMPLE_FMT_FLT: c_int = 3;
const AV_SAMPLE_FMT_S16P: c_int = 6;
const AV_SAMPLE_FMT_S32P: c_int = 7;
const AV_SAMPLE_FMT_FLTP: c_int = 8;

struct LavcApi {
    _avcodec: Library,
    _avutil: Library,
    find_decoder_by_name: unsafe extern "C" fn(*const c_char) -> *const c_void,
    alloc_context3: unsafe extern "C" fn(*const c_void) -> *mut c_void,
    open2: unsafe extern "C" fn(*mut c_void, *const c_void, *mut *mut c_void) -> c_int,
    free_context: unsafe extern "C" fn(*mut *mut c_void),
    flush_buffers: unsafe extern "C" fn(*mut c_void),
    send_packet: unsafe extern "C" fn(*mut c_void, *const c_void) -> c_int,
    receive_frame: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int,
    packet_alloc: unsafe extern "C" fn() -> *mut AvPacketHead,
    packet_free: unsafe extern "C" fn(*mut *mut AvPacketHead),
    frame_alloc: unsafe extern "C" fn() -> *mut AvFrameHead,
    frame_free: unsafe extern "C" fn(*mut *mut AvFrameHead),
    frame_unref: unsafe extern "C" fn(*mut AvFrameHead),
    opt_set_int: unsafe extern "C" fn(*mut c_void, *const c_char, i64, c_int) -> c_int,
}

// SAFETY: loaded function pointers live for the process lifetime and are thread-safe to call on separate contexts.
unsafe impl Send for LavcApi {}
unsafe impl Sync for LavcApi {}

static API: OnceLock<Option<LavcApi>> = OnceLock::new();

fn load_first(names: &[&str]) -> Option<Library> {
    for name in names {
        if let Ok(lib) = unsafe { Library::new(name) } {
            return Some(lib);
        }
    }
    None
}

fn api() -> Option<&'static LavcApi> {
    API.get_or_init(|| unsafe {
        let avcodec = load_first(&[
            "libavcodec.so.63",
            "libavcodec.so.62",
            "libavcodec.so.61",
            "libavcodec.so.60",
            "libavcodec.so.59",
            "libavcodec.so",
            "libavcodec.dylib",
        ])?;
        let avutil = load_first(&[
            "libavutil.so.61",
            "libavutil.so.60",
            "libavutil.so.59",
            "libavutil.so.58",
            "libavutil.so.57",
            "libavutil.so",
            "libavutil.dylib",
        ])?;
        let find_decoder_by_name = *avcodec.get(b"avcodec_find_decoder_by_name\0").ok()?;
        let alloc_context3 = *avcodec.get(b"avcodec_alloc_context3\0").ok()?;
        let open2 = *avcodec.get(b"avcodec_open2\0").ok()?;
        let free_context = *avcodec.get(b"avcodec_free_context\0").ok()?;
        let flush_buffers = *avcodec.get(b"avcodec_flush_buffers\0").ok()?;
        let send_packet = *avcodec.get(b"avcodec_send_packet\0").ok()?;
        let receive_frame = *avcodec.get(b"avcodec_receive_frame\0").ok()?;
        let packet_alloc = *avcodec.get(b"av_packet_alloc\0").ok()?;
        let packet_free = *avcodec.get(b"av_packet_free\0").ok()?;
        let frame_alloc = *avutil.get(b"av_frame_alloc\0").ok()?;
        let frame_free = *avutil.get(b"av_frame_free\0").ok()?;
        let frame_unref = *avutil.get(b"av_frame_unref\0").ok()?;
        let opt_set_int = *avutil.get(b"av_opt_set_int\0").ok()?;
        Some(LavcApi {
            _avcodec: avcodec,
            _avutil: avutil,
            find_decoder_by_name,
            alloc_context3,
            open2,
            free_context,
            flush_buffers,
            send_packet,
            receive_frame,
            packet_alloc,
            packet_free,
            frame_alloc,
            frame_free,
            frame_unref,
            opt_set_int,
        })
    })
    .as_ref()
}

/// Returns true if `libavcodec` + `libavutil` are loadable at runtime on this system.
pub fn is_available() -> bool {
    api().is_some()
}

/// Runtime `libavcodec` audio packet decoder producing interleaved `[-1.0, 1.0]` `f32` samples.
pub struct LavcAudioDecoder {
    ctx: *mut c_void,
    pkt: *mut AvPacketHead,
    frame: *mut AvFrameHead,
    channels: usize,
}

// SAFETY: each decoder owns its own FFmpeg context, packet, and frame and is driven from one audio thread.
unsafe impl Send for LavcAudioDecoder {}

impl LavcAudioDecoder {
    pub fn new(decoder_name: &str, sample_rate: u32, channels: u32) -> Result<Self, String> {
        let api = api().ok_or_else(|| "libavcodec not available at runtime".to_string())?;
        let cname = CString::new(decoder_name).map_err(|e| e.to_string())?;
        unsafe {
            let codec = (api.find_decoder_by_name)(cname.as_ptr());
            if codec.is_null() {
                return Err(format!("libavcodec decoder not found: {decoder_name}"));
            }
            let ctx = (api.alloc_context3)(codec);
            if ctx.is_null() {
                return Err("avcodec_alloc_context3 failed".to_string());
            }
            if sample_rate > 0 {
                let key = CString::new("ar").unwrap();
                let _ = (api.opt_set_int)(ctx, key.as_ptr(), sample_rate as i64, 0);
            }
            if channels > 0 {
                let key = CString::new("ac").unwrap();
                let _ = (api.opt_set_int)(ctx, key.as_ptr(), channels as i64, 0);
            }
            let ret = (api.open2)(ctx, codec, std::ptr::null_mut());
            if ret < 0 {
                let mut c = ctx;
                (api.free_context)(&mut c);
                return Err(format!("avcodec_open2({decoder_name}) failed: {ret}"));
            }
            let pkt = (api.packet_alloc)();
            let frame = (api.frame_alloc)();
            if pkt.is_null() || frame.is_null() {
                if !pkt.is_null() {
                    let mut p = pkt;
                    (api.packet_free)(&mut p);
                }
                if !frame.is_null() {
                    let mut f = frame;
                    (api.frame_free)(&mut f);
                }
                let mut c = ctx;
                (api.free_context)(&mut c);
                return Err("av_packet_alloc/av_frame_alloc failed".to_string());
            }
            Ok(Self {
                ctx,
                pkt,
                frame,
                channels: channels.max(1) as usize,
            })
        }
    }

    pub fn reset(&mut self) {
        if let Some(api) = api() {
            unsafe { (api.flush_buffers)(self.ctx) };
        }
    }

    pub fn decode_packet(&mut self, data: &[u8]) -> (Vec<f32>, usize) {
        let Some(api) = api() else {
            return (Vec::new(), self.channels);
        };
        if data.is_empty() {
            return (Vec::new(), self.channels);
        }
        // FFmpeg recommends AV_INPUT_BUFFER_PADDING_SIZE (64) zeroed padding bytes after packet data.
        let mut padded = Vec::with_capacity(data.len() + 64);
        padded.extend_from_slice(data);
        padded.resize(data.len() + 64, 0);
        let mut out = Vec::new();
        let ch = self.channels;
        unsafe {
            (*self.pkt).data = padded.as_mut_ptr();
            (*self.pkt).size = data.len() as c_int;
            if (api.send_packet)(self.ctx, self.pkt as *const c_void) < 0 {
                (*self.pkt).data = std::ptr::null_mut();
                (*self.pkt).size = 0;
                return (Vec::new(), ch);
            }
            (*self.pkt).data = std::ptr::null_mut();
            (*self.pkt).size = 0;
            loop {
                let ret = (api.receive_frame)(self.ctx, self.frame as *mut c_void);
                if ret < 0 {
                    break;
                }
                let nb = (*self.frame).nb_samples.max(0) as usize;
                let fmt = (*self.frame).format;
                if nb > 0 {
                    extract_frame_f32(&*self.frame, nb, ch, fmt, &mut out);
                }
                (api.frame_unref)(self.frame);
            }
        }
        (out, ch)
    }
}

impl Drop for LavcAudioDecoder {
    fn drop(&mut self) {
        if let Some(api) = api() {
            unsafe {
                (api.frame_free)(&mut self.frame);
                (api.packet_free)(&mut self.pkt);
                (api.free_context)(&mut self.ctx);
            }
        }
    }
}

unsafe fn extract_frame_f32(frame: &AvFrameHead, nb: usize, ch: usize, fmt: c_int, out: &mut Vec<f32>) {
    let planes = if !frame.extended_data.is_null() {
        frame.extended_data
    } else {
        frame.data.as_ptr() as *mut *mut u8
    };
    match fmt {
        AV_SAMPLE_FMT_FLTP => {
            out.reserve(nb * ch);
            for i in 0..nb {
                for c in 0..ch {
                    let p = *planes.add(c);
                    let v = if p.is_null() { 0.0 } else { *(p as *const f32).add(i) };
                    out.push(v.clamp(-1.0, 1.0));
                }
            }
        }
        AV_SAMPLE_FMT_FLT => {
            let p = frame.data[0] as *const f32;
            if !p.is_null() {
                let slice = std::slice::from_raw_parts(p, nb * ch);
                out.extend(slice.iter().map(|&v| v.clamp(-1.0, 1.0)));
            }
        }
        AV_SAMPLE_FMT_S16P => {
            out.reserve(nb * ch);
            for i in 0..nb {
                for c in 0..ch {
                    let p = *planes.add(c);
                    let v = if p.is_null() { 0.0 } else { *(p as *const i16).add(i) as f32 / 32768.0 };
                    out.push(v);
                }
            }
        }
        AV_SAMPLE_FMT_S16 => {
            let p = frame.data[0] as *const i16;
            if !p.is_null() {
                let slice = std::slice::from_raw_parts(p, nb * ch);
                out.extend(slice.iter().map(|&v| v as f32 / 32768.0));
            }
        }
        AV_SAMPLE_FMT_S32P => {
            out.reserve(nb * ch);
            for i in 0..nb {
                for c in 0..ch {
                    let p = *planes.add(c);
                    let v = if p.is_null() { 0.0 } else { *(p as *const i32).add(i) as f32 / 2_147_483_648.0 };
                    out.push(v);
                }
            }
        }
        AV_SAMPLE_FMT_S32 => {
            let p = frame.data[0] as *const i32;
            if !p.is_null() {
                let slice = std::slice::from_raw_parts(p, nb * ch);
                out.extend(slice.iter().map(|&v| v as f32 / 2_147_483_648.0));
            }
        }
        _ => {}
    }
}
