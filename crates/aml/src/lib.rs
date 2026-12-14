//! Amlogic hardware video decoder through the vendor library `libamcodec`.
//!
//! The decoded frames go to the hardware video layer, below the UI plane. The open sequence
//! follows CoreELEC's Kodi (`CAMLCodec::OpenDecoder`) for HEVC without Dolby Vision.
//!
//! `bindings.rs` is generated from the headers of CoreELEC's libamcodec package by
//! `tools/gen-aml-bindings.sh`; the library is loaded with dlopen.

#[allow(non_camel_case_types, non_snake_case, non_upper_case_globals, dead_code, clippy::all)]
mod bindings;
mod asf;
mod audio;
mod avi;
mod avsync;
pub mod codec_frame;
mod demux;
pub mod disc;
mod flv;
mod iec61937;
pub mod lavc_audio;
mod mp4;
mod ogg;
pub mod pcm;
mod player;
mod ps;
mod source;
pub mod sub_ext;
pub mod sub_pic;
mod ts;
mod vblank;
mod video;

pub use audio::{passthrough_device, AudioKind, AudioOut, Sink};
pub use avsync::Position;
pub use demux::{cue_text, Codec, parse_hdr10_sei, parse_hdr10p_sei, AccessUnit, AudioInfo, AudioPacket, DvHandling, Demuxer, Hdr10, VideoDemuxer, SubtitleCue, SubtitleInfo, Transfer, VideoInfo};
pub use iec61937::{dts_core, has_dtshd_extension, pack_dtshd, TruehdPacker, DTSHD_BURST, TRUEHD_BURST, eac3_blocks, is_ac3, pack_ac3, pack_dts, Eac3Packer, AC3_BURST, EAC3_BURST};
pub use player::{audio_kind, audio_label, choose_audio, AudioTrackStatus, SubtitleTrackStatus, AudioOptions, ModeControl, ModeRequest, PlayOptions, Player, State, Status};
pub use source::{HttpRange, MediaRead, Source};
pub use sub_pic::{SubtitleImage, SubtitleImageMeta};
pub use video::{Frame, VideoOutput};

pub use bindings::{buf_status, vdec_status};
use bindings::*;
use std::time::Duration;

/// Entries of `vdec_type_t` in `amports/vformat.h`.
const VIDEO_DEC_FORMAT_MPEG4_5: u32 = 3;
const VIDEO_DEC_FORMAT_H264: u32 = 4;
const VIDEO_DEC_FORMAT_MJPEG: u32 = 5;
const VIDEO_DEC_FORMAT_WMV3: u32 = 10;
const VIDEO_DEC_FORMAT_WVC1: u32 = 11;
const VIDEO_DEC_FORMAT_H264_4K2K: u32 = 14;
const VIDEO_DEC_FORMAT_HEVC: u32 = 15;
const VIDEO_DEC_FORMAT_VP9: u32 = 16;
const VIDEO_DEC_FORMAT_AV1: u32 = 18;
/// `am_sysinfo.param` flag: the player supplies the timestamps.
const EXTERNAL_PTS: usize = 1;
/// Kodi's `AV_SYNC_THRESH`: 30 seconds on the 90 kHz clock.
const AV_SYNC_THRESH: u32 = 90_000 * 30;
/// Free input buffer kept back while the decoder is paused for the prefill.
const PREFILL_MARGIN: i64 = 256 * 1024;
/// Frame rate unit of `am_sysinfo.rate`: 96000 / fps.
const UNIT_FREQ: u64 = 96_000;

pub type Result<T> = std::result::Result<T, String>;

/// How the decoder treats Dolby Vision. `Rpu` is a single-layer stream (profiles 5, 8) whose RPU NAL units are
/// decoded on the frame path; `Layered` is a dual-layer stream (profile 7) that needs the stream path, which
/// takes the enhancement layer along.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DvMode {
    Off,
    Rpu,
    Layered,
}

impl DvMode {
    pub fn from_flags(rpu: bool, el: bool) -> DvMode {
        match (rpu, el) {
            (_, true) => DvMode::Layered,
            (true, false) => DvMode::Rpu,
            _ => DvMode::Off,
        }
    }

    /// The name used in mode requests and the status; empty for no Dolby Vision.
    pub fn name(self) -> &'static str {
        match self {
            DvMode::Off => "",
            DvMode::Rpu => "rpu",
            DvMode::Layered => "layered",
        }
    }
}

/// 3D output mode signalled through the Amlogic HDMI vendor infoframe (`/sys/class/amhdmitx/amhdmitx0/config`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stereo3d {
    Off,
    FramePacked,
    SideBySide,
    TopBottom,
}

impl Stereo3d {
    pub fn sysfs_cmd(self) -> &'static str {
        match self {
            Stereo3d::Off => "3doff",
            Stereo3d::FramePacked => "3dfp",
            Stereo3d::SideBySide => "3dlr",
            Stereo3d::TopBottom => "3dtb",
        }
    }
}

/// Applies the 3D HDMI vendor infoframe mode via Amlogic's `amhdmitx` sysfs config interface.
pub fn set_3d_mode(mode: Stereo3d) {
    write_sysfs("/sys/class/amhdmitx/amhdmitx0/config", mode.sysfs_cmd());
}

/// Formats HDR10 static mastering-display and content-light metadata into the `codec_para_t.config`
/// key-value string expected by CoreELEC's `libamcodec` / `amvdec_h265`.
pub fn hdr10_config(hdr: &Hdr10) -> String {
    let mut parts = Vec::new();
    if let Some(p) = hdr.primaries {
        let to_50k = |v: f64| (v * 50_000.0).round().clamp(0.0, 50_000.0) as u32;
        parts.push(format!(
            "primaries:{},{},{},{},{},{},{},{}",
            to_50k(p[0].0), to_50k(p[0].1),
            to_50k(p[1].0), to_50k(p[1].1),
            to_50k(p[2].0), to_50k(p[2].1),
            to_50k(p[3].0), to_50k(p[3].1),
        ));
    }
    if let (Some(max_l), Some(min_l)) = (hdr.max_luminance, hdr.min_luminance) {
        parts.push(format!("luminance:{},{}", (max_l * 10_000.0).round() as u32, (min_l * 10_000.0).round() as u32));
    }
    if let (Some(cll), Some(fall)) = (hdr.max_cll, hdr.max_fall) {
        parts.push(format!("content_light:{cll},{fall}"));
    }
    parts.join(";")
}

/// Default `pre_decode_buf_level` restored once stream-mode prefill finishes (matches Kodi's `0x1000`).
const PRE_DECODE_BUF_LEVEL_READY: &str = "4096";
const PRE_DECODE_BUF_LEVEL_PATH: &str = "/sys/module/amvdec_h265/parameters/pre_decode_buf_level";

/// An open hardware video decoder (HEVC, H.264, H.264 MVC, MPEG-1/2, MPEG-4, VP9, AV1, VC-1, MJPEG).
pub struct VideoDecoder {
    lib: amcodec,
    /// Optional `codec_checkin_hdr10p_data` symbol for HDR10+ dynamic metadata injection.
    hdr10p_fn: Option<unsafe extern "C" fn(*mut codec_para_t) -> std::os::raw::c_int>,
    /// Keep the raw `libloading::Library` alive for `hdr10p_fn`.
    _hdr10p_lib: Option<libloading::Library>,
    para: Box<codec_para_t>,
    /// Owned `codec_para_t.config` string (e.g. AV1 max picture size), kept alive while `para` is open.
    _config: Option<std::ffi::CString>,
    /// The decoder is paused while the first access units are written; `resume` ends this.
    prefilling: bool,
    /// Dual-layer Dolby Vision uses `STREAM_TYPE_STREAM` with `pre_decode_buf_level` gating.
    stream_mode: bool,
    /// True once stream-mode prefill has filled the input buffer (always true in frame mode).
    buffer_ready: bool,
}

// SAFETY: the raw pointers in codec_para_t are handles owned by libamcodec; the decoder is used
// from one thread at a time, as Kodi does across its player threads.
unsafe impl Send for VideoDecoder {}

impl VideoDecoder {
    /// Opens the decoder for a stream of `width` x `height` at `fps_num / fps_den`.
    pub fn open(codec: Codec, width: u32, height: u32, fps_num: u32, fps_den: u32, dv: DvMode) -> Result<VideoDecoder> {
        Self::open_with_hdr(codec, width, height, fps_num, fps_den, dv, None)
    }

    /// Opens the decoder with optional HDR10 static mastering-display metadata in `codec_para_t.config`.
    pub fn open_with_hdr(codec: Codec, width: u32, height: u32, fps_num: u32, fps_den: u32, dv: DvMode, hdr10: Option<&Hdr10>) -> Result<VideoDecoder> {
        let lib = unsafe { amcodec::new("libamcodec.so") }.map_err(|e| format!("libamcodec.so: {e}"))?;
        let (_hdr10p_lib, hdr10p_fn) = match unsafe { libloading::Library::new("libamcodec.so") } {
            Ok(raw) => {
                let func = unsafe {
                    raw.get::<unsafe extern "C" fn(*mut codec_para_t) -> std::os::raw::c_int>(b"codec_checkin_hdr10p_data\0")
                        .ok()
                        .map(|s| *s)
                };
                (Some(raw), func)
            }
            Err(_) => (None, None),
        };

        // SAFETY: codec_para_t is plain data; all-zero is the state the C code expects before it is filled in.
        let mut para: Box<codec_para_t> = Box::new(unsafe { std::mem::zeroed() });
        para.handle = -1;
        para.cntl_handle = -1;
        para.sub_handle = -1;
        para.audio_utils_handle = -1;
        para.set_has_video(1);
        // writes return at once when the input buffer is full, so a writer can give up when a seek or a stop arrives
        para.set_noblock(1);
        para.set_dv_enable((dv != DvMode::Off) as _);
        para.video_pid = -1;
        // the vendor format and the decoder entry as CoreELEC's Kodi chooses them (CAMLCodec::OpenDecoder)
        let (video_type, format) = match codec {
            Codec::Hevc => (vformat_t_VFORMAT_HEVC, VIDEO_DEC_FORMAT_HEVC),
            Codec::H264 if width > 1920 || height > 1088 => (vformat_t_VFORMAT_H264_4K2K, VIDEO_DEC_FORMAT_H264_4K2K),
            Codec::H264 => (vformat_t_VFORMAT_H264, VIDEO_DEC_FORMAT_H264),
            Codec::H264Mvc => (vformat_t_VFORMAT_H264MVC, VIDEO_DEC_FORMAT_H264),
            // the MPEG-1/2 decoder takes the entry left at zero
            Codec::Mpeg12 => (vformat_t_VFORMAT_MPEG12, 0),
            Codec::Mpeg4 => (vformat_t_VFORMAT_MPEG4, VIDEO_DEC_FORMAT_MPEG4_5),
            Codec::Vp9 => (vformat_t_VFORMAT_VP9, VIDEO_DEC_FORMAT_VP9),
            Codec::Av1 => (vformat_t_VFORMAT_AV1, VIDEO_DEC_FORMAT_AV1),
            Codec::Vc1 => (vformat_t_VFORMAT_VC1, VIDEO_DEC_FORMAT_WVC1),
            Codec::Wmv3 => (vformat_t_VFORMAT_VC1, VIDEO_DEC_FORMAT_WMV3),
            Codec::Mjpeg => (vformat_t_VFORMAT_MJPEG, VIDEO_DEC_FORMAT_MJPEG),
        };
        para.video_type = video_type as i32;
        para.stream_type = stream_type_t_STREAM_TYPE_ES_VIDEO;
        para.am_sysinfo.format = format;
        para.am_sysinfo.width = width;
        para.am_sysinfo.height = height;
        para.am_sysinfo.rate = (UNIT_FREQ * fps_den as u64 / fps_num.max(1) as u64) as u32;
        para.am_sysinfo.param = if matches!(codec, Codec::Mpeg12 | Codec::Vc1 | Codec::Wmv3) { 0 } else { EXTERNAL_PTS } as *mut std::os::raw::c_void;
        para.dec_mode = if dv == DvMode::Layered {
            dec_mode_t_STREAM_TYPE_STREAM
        } else if matches!(codec, Codec::Vc1 | Codec::Wmv3 | Codec::H264Mvc) {
            dec_mode_t_STREAM_TYPE_SINGLE
        } else {
            dec_mode_t_STREAM_TYPE_FRAME
        };
        para.video_path = FRAME_BASE_VIDEO_PATH_FRAME_BASE_PATH_AMLVIDEO_AMVIDEO;

        // Build codec_para_t.config (AV1 max picture size + HDR10 static metadata when present).
        let mut cfg_parts = Vec::new();
        if codec == Codec::Av1 && width > 0 && height > 0 {
            cfg_parts.push(format!("av1_max_pic_w:{width};av1_max_pic_h:{height}"));
        }
        if dv == DvMode::Off {
            if let Some(hdr) = hdr10 {
                let h = hdr10_config(hdr);
                if !h.is_empty() {
                    cfg_parts.push(h);
                }
            }
        }
        let config_str = if !cfg_parts.is_empty() {
            let s = std::ffi::CString::new(cfg_parts.join(";")).ok();
            if let Some(ref c) = s {
                para.config = c.as_ptr() as *mut _;
                para.config_len = c.as_bytes().len() as i32;
            }
            s
        } else {
            None
        };

        // frame-based decoding skips NAL units differently from stream-based decoding
        match codec {
            Codec::Hevc => write_sysfs("/sys/module/amvdec_h265/parameters/nal_skip_policy", if dv == DvMode::Layered { "1" } else { "2" }),
            // DEC_CONTROL_FLAG_DISABLE_FAST_POC, as Kodi sets it
            Codec::H264 | Codec::H264Mvc => write_sysfs("/sys/module/amvdec_h264/parameters/dec_control", "4"),
            Codec::Av1 => write_sysfs("/sys/module/amvdec_av1_fb/parameters/front_back_mode", if width < 7680 || height < 4320 { "0" } else { "1" }),
            _ => {}
        }

        let stream_mode = dv == DvMode::Layered;
        let mut decoder = VideoDecoder { lib, hdr10p_fn, _hdr10p_lib, para, _config: config_str, prefilling: !stream_mode, stream_mode, buffer_ready: !stream_mode };
        let ret = unsafe { decoder.lib.codec_init(&mut *decoder.para) };
        if ret != 0 {
            // `decoder` is dropped here without an open codec; Drop only closes an open one
            decoder.para.handle = -1;
            return Err(format!("codec_init failed: 0x{:x}", -ret));
        }
        unsafe {
            decoder.lib.codec_pause(&mut *decoder.para);
            decoder.lib.codec_set_cntl_mode(&mut *decoder.para, 0);
            decoder.lib.codec_set_video_delay_limited_ms(&mut *decoder.para, 1000);
            decoder.lib.codec_set_cntl_avthresh(&mut *decoder.para, AV_SYNC_THRESH);
            decoder.lib.codec_set_cntl_syncthresh(&mut *decoder.para, 0);
        }
        // the video is played disconnected from audio
        write_sysfs("/sys/class/tsync/enable", "0");
        write_sysfs("/sys/class/video/freerun_mode", "1");
        if stream_mode {
            decoder.arm_stream_prefill();
            decoder.resume();
        }
        Ok(decoder)
    }

    /// Sets `pre_decode_buf_level` to 10% of the stream buffer so `amvdec_h265` waits for a solid
    /// BL+EL+RPU run before decoding in `STREAM_TYPE_STREAM` mode, matching CoreELEC's Kodi.
    fn arm_stream_prefill(&mut self) {
        self.buffer_ready = false;
        let level = self.buffer_status().map(|b| stream_pre_decode_level(b.size)).unwrap_or(1_048_576);
        write_sysfs(PRE_DECODE_BUF_LEVEL_PATH, &level.to_string());
    }

    /// True once stream-mode prefill has completed (always true in frame mode).
    pub fn is_stream_ready(&self) -> bool {
        self.buffer_ready
    }

    /// Releases stream-mode prefill gating and restores `pre_decode_buf_level` to `0x1000`.
    pub fn mark_stream_ready(&mut self) {
        if !self.buffer_ready {
            self.buffer_ready = true;
            if self.stream_mode {
                write_sysfs(PRE_DECODE_BUF_LEVEL_PATH, PRE_DECODE_BUF_LEVEL_READY);
            }
        }
    }

    /// Starts (or resumes) output.
    pub fn resume(&mut self) {
        self.prefilling = false;
        unsafe { self.lib.codec_resume(&mut *self.para) };
    }

    /// Empties the decoder for a new start position, as Kodi's reset does: pause, `codec_reset`, then the
    /// delay limit again. The codec and the video path stay open, so no black frame appears in between.
    /// Frames taken from the video queue before the reset are gone and must not be queued back.
    pub fn reset(&mut self) {
        self.prefilling = !self.stream_mode;
        self.buffer_ready = !self.stream_mode;
        unsafe {
            self.lib.codec_pause(&mut *self.para);
            self.lib.codec_reset(&mut *self.para);
            self.lib.codec_set_video_delay_limited_ms(&mut *self.para, 1000);
        }
        if self.stream_mode {
            self.arm_stream_prefill();
            self.resume();
        }
    }

    pub fn pause(&mut self) {
        unsafe { self.lib.codec_pause(&mut *self.para) };
    }

    /// Submits an HDR10+ (SMPTE ST 2094-40) T.35 SEI payload to `libamcodec` when supported.
    pub fn checkin_hdr10p(&mut self, data: &[u8]) {
        if let Some(f) = self.hdr10p_fn {
            if !data.is_empty() && data.len() <= u32::MAX as usize {
                self.para.hdr10p_data = hdr10p_data {
                    pointer: data.as_ptr() as *mut _,
                    len: data.len() as u32,
                };
                unsafe { f(&mut *self.para) };
                self.para.hdr10p_data = hdr10p_data { pointer: std::ptr::null_mut(), len: 0 };
            }
        }
    }

    /// Writes one access unit with its presentation time in microseconds. Blocks while the decoder's buffer is full.
    pub fn write(&mut self, data: &[u8], pts_us: u64) -> Result<()> {
        self.write_until(data, pts_us, &|| false, &|| false)
    }

    /// Like `write`, but gives up with an error as soon as `abort` returns true. While `waiting` is true (a pause) a full
    /// buffer is expected, so the wait is not counted as a stall.
    pub fn write_until(&mut self, data: &[u8], pts_us: u64, abort: &dyn Fn() -> bool, waiting: &dyn Fn() -> bool) -> Result<()> {
        // A paused decoder consumes nothing: when the first access units fill the input buffer (a 4K keyframe
        // with its enhancement layer is several megabytes), the write below would wait for ever. Start the
        // decoder as soon as the unit does not fit with room to spare.
        if self.prefilling {
            if let Some(buffer) = self.buffer_status() {
                if (buffer.free_len as i64) < data.len() as i64 + PREFILL_MARGIN {
                    self.resume();
                }
            }
        }
        if self.stream_mode {
            // Keep at least 25% (minimum 2 MiB) of the STREAM_TYPE_STREAM ring buffer free so a
            // dual-layer BL+EL+RPU access unit is never split across a 100%-full buffer, which jams
            // amvdec_h265's dual-layer stream parser (free=0, VD1 off).
            let mut headroom_stalls = 0;
            loop {
                let Some(buffer) = self.buffer_status() else { break };
                if buffer.size <= 0 {
                    break;
                }
                if !self.buffer_ready && stream_buffer_ready(buffer.size, buffer.data_len, buffer.free_len, data.len()) {
                    self.mark_stream_ready();
                }
                let reserve = (buffer.size / 4).min(4 * 1024 * 1024) as i64;
                if (buffer.free_len as i64) >= data.len() as i64 + reserve {
                    break;
                }
                if abort() {
                    return Err("aborted".into());
                }
                if waiting() {
                    headroom_stalls = 0;
                    std::thread::sleep(Duration::from_millis(20));
                    continue;
                }
                headroom_stalls += 1;
                if headroom_stalls == 200 {
                    let state = self.decoder_status().map(|v| (v.status, v.error_count, v.width, v.height, v.fps));
                    eprintln!("decoder: stream headroom wait for {} bytes stalled for a second: input buffer (size, data, free) {:?}, vdec (status, errors, width, height, fps) {:?}", data.len(), (buffer.size, buffer.data_len, buffer.free_len), state);
                }
                if headroom_stalls > 600 {
                    return Err("decoder stalled".into());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        unsafe { self.lib.codec_checkin_pts_us64(&mut *self.para, pts_us) };
        let mut offset = 0usize;
        let mut stalls = 0;
        while offset < data.len() {
            let chunk = &data[offset..];
            let written = unsafe { self.lib.codec_write(&mut *self.para, chunk.as_ptr() as *mut _, chunk.len() as i32) };
            if written > 0 {
                offset += written as usize;
                stalls = 0;
            } else {
                // the buffer is full: wait for the decoder to consume
                if abort() {
                    return Err("aborted".into());
                }
                if waiting() {
                    stalls = 0;
                    std::thread::sleep(Duration::from_millis(20));
                    continue;
                }
                stalls += 1;
                if stalls == 200 {
                    // a second without progress: record what the decoder reports
                    let buffer = self.buffer_status().map(|b| (b.size, b.data_len, b.free_len));
                    let state = self.decoder_status().map(|v| (v.status, v.error_count, v.width, v.height, v.fps));
                    eprintln!("decoder: write of {} bytes stalled for a second: input buffer (size, data, free) {:?}, vdec (status, errors, width, height, fps) {:?}, prefilling {}", data.len(), buffer, state, self.prefilling);
                }
                let max_stalls = if self.stream_mode { 600 } else { 6000 };
                if stalls > max_stalls {
                    return Err(if self.stream_mode { "decoder stalled" } else { "decoder buffer did not drain for thirty seconds" }.into());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        if self.stream_mode && data.len() > 50_000 {
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(())
    }

    pub fn decoder_status(&mut self) -> Option<vdec_status> {
        let mut status: vdec_status = unsafe { std::mem::zeroed() };
        (unsafe { self.lib.codec_get_vdec_state(&mut *self.para, &mut status) } == 0).then_some(status)
    }

    pub fn buffer_status(&mut self) -> Option<buf_status> {
        let mut status: buf_status = unsafe { std::mem::zeroed() };
        (unsafe { self.lib.codec_get_vbuf_state(&mut *self.para, &mut status) } == 0).then_some(status)
    }

    /// Presentation time of the frame on screen, in microseconds.
    pub fn video_pts_us(&mut self) -> u64 {
        unsafe { self.lib.codec_get_vpts_u64(&mut *self.para) }
    }
}

impl Drop for VideoDecoder {
    fn drop(&mut self) {
        if self.stream_mode {
            write_sysfs(PRE_DECODE_BUF_LEVEL_PATH, PRE_DECODE_BUF_LEVEL_READY);
        }
        if self.para.handle >= 0 {
            let start = std::time::Instant::now();
            unsafe { self.lib.codec_close(&mut *self.para) };
            eprintln!("decoder: codec_close took {} ms", start.elapsed().as_millis());
        }
        // the video was played disconnected from audio; give the clock sync back for other players
        write_sysfs("/sys/class/tsync/enable", "1");
    }
}

/// Computes the `pre_decode_buf_level` (10% of stream buffer, minimum 4096 bytes) for `STREAM_TYPE_STREAM`.
fn stream_pre_decode_level(buf_size: i32) -> i32 {
    (buf_size / 10).max(4096)
}

/// True once the `STREAM_TYPE_STREAM` input buffer has reached the `pre_decode_buf_level` prefill threshold
/// (10% of the stream buffer) or cannot fit the next packet with margin.
fn stream_buffer_ready(buf_size: i32, data_len: i32, free_len: i32, next_len: usize) -> bool {
    let min_prefill = stream_pre_decode_level(buf_size) as u64;
    let queued = data_len.max(0) as u64 + next_len as u64;
    queued >= min_prefill || (free_len as i64) < next_len as i64 + PREFILL_MARGIN
}

/// Writes a sysfs attribute; failures are ignored because some attributes exist on one SoC only.
pub fn write_sysfs(path: &str, value: &str) {
    let _ = std::fs::write(path, value);
}

/// Splits an Annex-B HEVC stream into access units at its access unit delimiters (NAL type 35).
/// A prefix before the first delimiter is attached to the first unit.
pub fn split_access_units(stream: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 < stream.len() {
        if stream[i] == 0 && stream[i + 1] == 0 && stream[i + 2] == 1 {
            let nal_type = (stream[i + 3] >> 1) & 0x3f;
            if nal_type == 35 {
                // include a four-byte start code's leading zero
                starts.push(if i > 0 && stream[i - 1] == 0 { i - 1 } else { i });
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut units = Vec::with_capacity(starts.len());
    for (n, &start) in starts.iter().enumerate() {
        let begin = if n == 0 { 0 } else { start };
        let end = starts.get(n + 1).copied().unwrap_or(stream.len());
        units.push(&stream[begin..end]);
    }
    units
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A start code, a NAL header for the given type and a payload byte.
    fn nal(long_start: bool, nal_type: u8, payload: u8) -> Vec<u8> {
        let mut v = if long_start { vec![0, 0, 0, 1] } else { vec![0, 0, 1] };
        v.extend([nal_type << 1, 1, payload]);
        v
    }

    #[test]
    fn splits_at_access_unit_delimiters() {
        let mut stream = Vec::new();
        stream.extend(nal(true, 35, 0x50)); // AUD
        stream.extend(nal(false, 32, 1)); // VPS
        stream.extend(nal(false, 19, 2)); // IDR slice
        stream.extend(nal(true, 35, 0x50)); // AUD
        stream.extend(nal(false, 1, 3)); // slice
        stream.extend(nal(true, 35, 0x50)); // AUD
        stream.extend(nal(false, 1, 4));
        let units = split_access_units(&stream);
        assert_eq!(units.len(), 3);
        assert_eq!(units.concat(), stream, "no byte is lost or duplicated");
        assert_eq!(units[1], [nal(true, 35, 0x50), nal(false, 1, 3)].concat());
    }

    #[test]
    fn hdr10_config_formats_primaries_luminance_and_light_levels() {
        let hdr = Hdr10 {
            primaries: Some([(0.68, 0.32), (0.265, 0.69), (0.15, 0.06), (0.3127, 0.329)]),
            max_luminance: Some(1000.0),
            min_luminance: Some(0.005),
            max_cll: Some(518),
            max_fall: Some(218),
        };
        let cfg = hdr10_config(&hdr);
        assert!(cfg.contains("primaries:34000,16000,13250,34500,7500,3000,15635,16450"), "{cfg}");
        assert!(cfg.contains("luminance:10000000,50"), "{cfg}");
        assert!(cfg.contains("content_light:518,218"), "{cfg}");
    }

    #[test]
    fn hdr10p_sei_extracts_t35_payload_and_3d_cmds_match_amhdmitx() {
        let mut au = vec![0, 0, 0, 1, 39 << 1, 1, 4, 8, 0xB5, 0x00, 0x3C, 0x00, 0x01, 0x04, 0x11, 0x22];
        assert_eq!(parse_hdr10p_sei(&au), Some(vec![0xB5, 0x00, 0x3C, 0x00, 0x01, 0x04, 0x11, 0x22]));
        au[8] = 0x00;
        assert_eq!(parse_hdr10p_sei(&au), None);
        assert_eq!((Stereo3d::Off.sysfs_cmd(), Stereo3d::FramePacked.sysfs_cmd(), Stereo3d::SideBySide.sysfs_cmd(), Stereo3d::TopBottom.sysfs_cmd()), ("3doff", "3dfp", "3dlr", "3dtb"));
    }

    #[test]
    fn a_prefix_before_the_first_delimiter_stays_with_the_first_unit() {
        let mut stream = nal(true, 32, 9);
        stream.extend(nal(true, 35, 0x50));
        stream.extend(nal(false, 1, 1));
        let units = split_access_units(&stream);
        assert_eq!(units.len(), 1);
        assert_eq!(units[0], stream.as_slice());
    }

    #[test]
    fn a_stream_without_delimiters_yields_no_units() {
        assert!(split_access_units(&nal(true, 1, 1)).is_empty());
    }

    #[test]
    fn bindings_match_the_c_layout() {
        // the generated layout checks are compile-time assertions; this pins the size the C library expects
        assert_eq!(std::mem::size_of::<codec_para_t>(), 4368);
    }

    #[test]
    fn stream_mode_prefill_thresholds_match_kodi() {
        assert_eq!(stream_pre_decode_level(9_437_184), 943_718);
        assert_eq!(stream_pre_decode_level(0), 4096);
        assert!(!stream_buffer_ready(10_000_000, 500_000, 9_500_000, 200_000));
        assert!(stream_buffer_ready(10_000_000, 900_000, 9_100_000, 200_000));
        assert!(stream_buffer_ready(10_000_000, 200_000, 300_000, 200_000));
    }
}
