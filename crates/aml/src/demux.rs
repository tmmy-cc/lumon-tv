//! Matroska demuxer for HEVC, H.264 and MPEG-1/2 video producing the byte streams the hardware decoder wants.
//!
//! H.264 is converted like HEVC (length-prefixed NAL units to Annex-B, parameter sets from the `avcC` record in
//! front of each keyframe); MPEG-1/2 is an elementary stream already and is passed on as it is.
//!
//! HEVC in Matroska is stored as length-prefixed NAL units with the parameter sets in the
//! `hvcC` record. The decoder wants an Annex-B stream: every access unit gets an access unit
//! delimiter, keyframes get the parameter sets in front, and the NAL units of a Dolby Vision
//! enhancement layer (type 63) and RPU (type 62) are dropped, so a profile 7 file plays as
//! its HDR10 base layer.

use crate::Result;
use matroska_demuxer::{Frame, MatroskaFile, TrackType};
use std::collections::VecDeque;
use std::io::{Read, Seek};

const CODEC_ID_HEVC: &str = "V_MPEGH/ISO/HEVC";
const CODEC_ID_H264: &str = "V_MPEG4/ISO/AVC";
const CODEC_ID_MPEG2: &str = "V_MPEG2";
const CODEC_ID_MPEG1: &str = "V_MPEG1";
const CODEC_ID_VP9: &str = "V_VP9";
const CODEC_ID_AV1: &str = "V_AV1";
const CODEC_ID_MPEG4_ASP: &str = "V_MPEG4/ISO/ASP";
const CODEC_ID_MPEG4_SP: &str = "V_MPEG4/ISO/SP";
const CODEC_ID_MPEG4_AP: &str = "V_MPEG4/ISO/AP";
const CODEC_ID_MS_VFW: &str = "V_MS/VFW/FOURCC";
const CODEC_ID_MJPEG: &str = "V_MJPEG";

/// The video codecs the hardware decoder plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    Hevc,
    H264,
    H264Mvc,
    /// MPEG-1 and MPEG-2 video share one decoder.
    Mpeg12,
    Mpeg4,
    Vp9,
    Av1,
    Vc1,
    Wmv3,
    Mjpeg,
}

impl Codec {
    /// Maps a 4-byte FourCC (from AVI, ASF/WMV, V_MS/VFW/FOURCC) to a hardware codec.
    pub fn from_fourcc(fourcc: [u8; 4]) -> Option<Codec> {
        let up = fourcc.map(|b| b.to_ascii_uppercase());
        match &up {
            b"HEVC" | b"HVC1" | b"HEV1" | b"H265" => Some(Codec::Hevc),
            b"H264" | b"AVC1" | b"X264" | b"VSSH" => Some(Codec::H264),
            b"MPG1" | b"MPG2" | b"MPEG" | b"MP2V" => Some(Codec::Mpeg12),
            b"XVID" | b"DIVX" | b"DX50" | b"FMP4" | b"MP4V" | b"M4S2" | b"3IV2" | b"MP4S" => Some(Codec::Mpeg4),
            b"VP90" | b"VP09" => Some(Codec::Vp9),
            b"AV01" => Some(Codec::Av1),
            b"WVC1" | b"VC-1" | b"WMVA" => Some(Codec::Vc1),
            b"WMV3" => Some(Codec::Wmv3),
            b"MJPG" | b"JPEG" => Some(Codec::Mjpeg),
            _ => None,
        }
    }

    fn from_mkv_track(id: &str, private: Option<&[u8]>) -> Option<Codec> {
        match id {
            CODEC_ID_HEVC => Some(Codec::Hevc),
            CODEC_ID_H264 => Some(Codec::H264),
            CODEC_ID_MPEG2 | CODEC_ID_MPEG1 => Some(Codec::Mpeg12),
            CODEC_ID_VP9 => Some(Codec::Vp9),
            CODEC_ID_AV1 => Some(Codec::Av1),
            CODEC_ID_MPEG4_ASP | CODEC_ID_MPEG4_SP | CODEC_ID_MPEG4_AP => Some(Codec::Mpeg4),
            CODEC_ID_MJPEG => Some(Codec::Mjpeg),
            CODEC_ID_MS_VFW => {
                // BITMAPINFOHEADER: biCompression FourCC sits at bytes 16..20
                let p = private?;
                if p.len() >= 20 {
                    Codec::from_fourcc([p[16], p[17], p[18], p[19]])
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Codec::Hevc => "HEVC",
            Codec::H264 => "H.264",
            Codec::H264Mvc => "H.264 MVC",
            Codec::Mpeg12 => "MPEG-2",
            Codec::Mpeg4 => "MPEG-4",
            Codec::Vp9 => "VP9",
            Codec::Av1 => "AV1",
            Codec::Vc1 => "VC-1",
            Codec::Wmv3 => "WMV3",
            Codec::Mjpeg => "MJPEG",
        }
    }
}
const NAL_AUD: u8 = 35;
const NAL_DV_RPU: u8 = 62;
const NAL_DV_EL: u8 = 63;
/// An access unit delimiter: start code, NAL header (type 35), pic_type 2 and the stop bit.
const AUD: [u8; 7] = [0, 0, 0, 1, 0x46, 0x01, 0x50];
const START_CODE: [u8; 4] = [0, 0, 0, 1];

/// What the demuxer does with the Dolby Vision NAL units of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DvHandling {
    /// RPU and enhancement layer are dropped: the file plays as its HDR10 base layer.
    Drop,
    /// Everything stays as it is (RPU and, for profile 7, the enhancement layer).
    Keep,
    /// The enhancement layer is dropped and the RPU is rewritten to profile 8.1, so a profile 7 file plays on
    /// the single-layer path.
    ConvertTo81,
}

/// The transfer function of the video, from the container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transfer {
    Sdr,
    /// SMPTE ST 2084 (HDR10, HDR10+ and Dolby Vision base layers).
    Pq,
    /// ARIB STD-B67.
    Hlg,
}

/// Mastering display and content light metadata of an HDR10 stream.
#[derive(Debug, Clone, PartialEq)]
pub struct Hdr10 {
    pub max_cll: Option<u32>,
    pub max_fall: Option<u32>,
    /// Display primaries R, G, B and the white point, as CIE xy.
    pub primaries: Option<[(f64, f64); 4]>,
    pub max_luminance: Option<f64>,
    pub min_luminance: Option<f64>,
}

/// What the packets of a DTS track carry beyond the core. The container does not say, and the name of the track often does
/// not either, so `probe_dts` reads the first packets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DtsExtension {
    /// Plain DTS, or not looked at.
    #[default]
    None,
    /// DTS-HD High Resolution: an extension substream without the lossless part.
    HighRes,
    /// DTS-HD Master Audio and DTS:X: an extension substream with the lossless part.
    Lossless,
}

/// An audio track of the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioInfo {
    /// The track number, for `select_audio`.
    pub track: u64,
    /// The Matroska codec id, for example `A_AC3`, `A_EAC3`, `A_DTS`, `A_TRUEHD`.
    pub codec: String,
    pub channels: u32,
    pub sample_rate: u32,
    pub language: Option<String>,
    /// The title of the track, such as `Director's commentary`.
    pub name: Option<String>,
    /// The file marks the track as the default one.
    pub default: bool,
    /// Codec-specific configuration bytes from the container (e.g. AAC AudioSpecificConfig, FLAC STREAMINFO, Vorbis headers).
    pub codec_private: Vec<u8>,
    /// For a DTS track: what its packets carry beyond the core, as far as it was probed.
    pub dts_ext: DtsExtension,
}

/// A subtitle track of the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleInfo {
    pub track: u64,
    /// The Matroska codec id, for example `S_TEXT/UTF8`, `S_TEXT/ASS` or `S_HDMV/PGS`.
    pub codec: String,
    pub language: Option<String>,
    pub name: Option<String>,
    pub default: bool,
    pub forced: bool,
    pub hearing_impaired: bool,
    /// The blocks are compressed or encrypted by the container (a content encoding), which is not undone here.
    pub encoded: bool,
}

impl SubtitleInfo {
    /// Whether the track holds text, which the screen can show as styled lines.
    pub fn is_text(&self) -> bool {
        !self.encoded && matches!(self.codec.as_str(), "S_TEXT/UTF8" | "S_TEXT/ASS" | "S_TEXT/SSA" | "S_TEXT/WEBVTT")
    }

    /// Whether the track holds bitmap picture subtitles (`S_HDMV/PGS`, `S_VOBSUB`, `S_DVBSUB`).
    pub fn is_picture(&self) -> bool {
        !self.encoded && matches!(self.codec.as_str(), "S_HDMV/PGS" | "S_VOBSUB" | "S_DVBSUB")
    }

    /// Whether the player can render this subtitle track (text or bitmap).
    pub fn is_playable(&self) -> bool {
        self.is_text() || self.is_picture()
    }
}

/// A line or bitmap of subtitles with the time it is on screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleCue {
    pub start_us: u64,
    pub end_us: u64,
    pub text: String,
    pub image: Option<crate::sub_pic::SubtitleImage>,
}

/// The text of a subtitle block: ASS lines lose their fields and override tags, SubRip and WebVTT their markup.
pub fn cue_text(codec: &str, data: &[u8]) -> Option<String> {
    let raw = String::from_utf8_lossy(data);
    let body: &str = match codec {
        // ReadOrder,Layer,Style,Name,MarginL,MarginR,MarginV,Effect,Text
        "S_TEXT/ASS" | "S_TEXT/SSA" => raw.splitn(9, ',').nth(8)?,
        _ => &raw,
    };
    let mut out = String::new();
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            // {n8} and the other override blocks of ASS
            '{' => {
                for d in chars.by_ref() {
                    if d == '}' {
                        break;
                    }
                }
            }
            // <i> and the other tags of SubRip and WebVTT
            '<' => {
                let mut tag = String::new();
                let mut closed = false;
                for d in chars.by_ref() {
                    if d == '>' {
                        closed = true;
                        break;
                    }
                    tag.push(d);
                }
                // `<i>` is markup; a bracket that opens no tag (`a < b`) is text
                if !closed || tag.trim_start_matches('/').chars().next().is_none_or(|c| !c.is_ascii_alphabetic()) {
                    out.push('<');
                    out.push_str(&tag);
                    if closed {
                        out.push('>');
                    }
                }
            }
            '\\' if matches!(chars.peek(), Some('N') | Some('n')) => {
                chars.next();
                out.push('\n');
            }
            '\\' if chars.peek() == Some(&'h') => {
                chars.next();
                out.push(' ');
            }
            '\r' => {}
            c => out.push(c),
        }
    }
    let text = out.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
    (!text.is_empty()).then_some(text)
}

/// Gives the frames of a laced Matroska block their own times. The container stores one time for a block, and the
/// reader returns every frame of the block with it; a player that reads the times as they are hears each group of
/// frames as one that lasts a single frame (mkvmerge laces audio by default).
#[derive(Debug, Default)]
struct LaceClock {
    /// What one frame lasts in microseconds; 0 when it is not known, and the times are left as they are.
    frame_us: u64,
    /// The time of the block the last frame came from and how many frames of it were seen.
    last: Option<(u64, u64)>,
}

impl LaceClock {
    fn new(frame_us: u64) -> LaceClock {
        LaceClock { frame_us, last: None }
    }

    fn pts(&mut self, block_us: u64) -> u64 {
        if self.frame_us == 0 {
            return block_us;
        }
        match self.last {
            Some((time, seen)) if time == block_us => {
                self.last = Some((time, seen + 1));
                time + seen * self.frame_us
            }
            _ => {
                self.last = Some((block_us, 1));
                block_us
            }
        }
    }

    fn reset(&mut self) {
        self.last = None;
    }
}

/// The length of one frame of an audio track: the default duration of the track, else what the codec fixes.
fn audio_frame_us(default_duration_ns: Option<u64>, codec: &str, sample_rate: u32) -> u64 {
    if let Some(ns) = default_duration_ns.filter(|ns| *ns > 0) {
        return ns / 1000;
    }
    match codec {
        "A_AC3" | "A_EAC3" if sample_rate > 0 => 1536 * 1_000_000 / sample_rate as u64,
        _ => 0,
    }
}

/// One packet of the selected audio track: a frame of the codec as stored in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioPacket {
    pub pts_us: u64,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VideoInfo {
    pub codec: Codec,
    pub width: u32,
    pub height: u32,
    /// The shape of the picture as it is shown (width over height), after the pixel aspect ratio of the file.
    pub aspect: f64,
    pub fps_num: u32,
    pub fps_den: u32,
    pub duration_us: u64,
    pub transfer: Transfer,
    /// Bits per channel of the stream (8 or 10) and its chroma subsampling, from the hvcC record.
    pub bit_depth: u32,
    pub chroma: &'static str,
    /// The colour primaries the container flags, such as `Bt2020`.
    pub primaries: Option<String>,
    pub audio: Vec<AudioInfo>,
    pub subtitles: Vec<SubtitleInfo>,
}

#[derive(Debug)]
pub struct AccessUnit {
    pub pts_us: u64,
    pub keyframe: bool,
    /// The sample carries a Dolby Vision RPU (NAL unit type 62).
    pub dv_rpu: bool,
    /// The sample carries a Dolby Vision enhancement layer (NAL unit type 63), as profile 7 does.
    pub dv_el: bool,
    pub data: Vec<u8>,
}

/// The demuxer of a file in any supported container (Matroska/WebM, MP4/MOV, AVI,
/// MPEG-TS/M2TS, MPEG-PS/VOB, FLV, ASF/WMV, Ogg), detected by its leading magic bytes.
pub enum Demuxer<R: Read + Seek> {
    Mkv(VideoDemuxer<R>),
    Mp4(crate::mp4::Mp4Demuxer<R>),
    Avi(crate::avi::AviDemuxer<R>),
    Ts(crate::ts::TsDemuxer<R>),
    Ps(crate::ps::PsDemuxer<R>),
    Flv(crate::flv::FlvDemuxer<R>),
    Asf(crate::asf::AsfDemuxer<R>),
    Ogg(crate::ogg::OggDemuxer<R>),
}

macro_rules! dispatch_demux {
    ($self:expr, $method:ident $(, $arg:expr)*) => {
        match $self {
            Demuxer::Mkv(d) => d.$method($($arg),*),
            Demuxer::Mp4(d) => d.$method($($arg),*),
            Demuxer::Avi(d) => d.$method($($arg),*),
            Demuxer::Ts(d) => d.$method($($arg),*),
            Demuxer::Ps(d) => d.$method($($arg),*),
            Demuxer::Flv(d) => d.$method($($arg),*),
            Demuxer::Asf(d) => d.$method($($arg),*),
            Demuxer::Ogg(d) => d.$method($($arg),*),
        }
    };
}

impl<R: Read + Seek> Demuxer<R> {
    pub fn open(mut reader: R, dv: DvHandling) -> Result<(Demuxer<R>, VideoInfo)> {
        let mut head = [0u8; 640];
        let mut n = 0usize;
        while n < head.len() {
            match reader.read(&mut head[n..]) {
                Ok(0) => break,
                Ok(k) => n += k,
                Err(e) => return Err(format!("read error: {e}")),
            }
        }
        let probe = &head[..n];
        reader.seek(std::io::SeekFrom::Start(0)).map_err(|e| format!("read error: {e}"))?;
        if n >= 8 && matches!(&probe[4..8], b"ftyp" | b"moov" | b"mdat" | b"free" | b"wide") {
            let (d, info) = crate::mp4::Mp4Demuxer::open(reader, dv)?;
            Ok((Demuxer::Mp4(d), info))
        } else if crate::avi::detect(probe) {
            let (d, info) = crate::avi::AviDemuxer::open(reader, dv)?;
            Ok((Demuxer::Avi(d), info))
        } else if crate::flv::detect(probe) {
            let (d, info) = crate::flv::FlvDemuxer::open(reader, dv)?;
            Ok((Demuxer::Flv(d), info))
        } else if crate::asf::detect(probe) {
            let (d, info) = crate::asf::AsfDemuxer::open(reader, dv)?;
            Ok((Demuxer::Asf(d), info))
        } else if crate::ogg::detect(probe) {
            let (d, info) = crate::ogg::OggDemuxer::open(reader, dv)?;
            Ok((Demuxer::Ogg(d), info))
        } else if crate::ps::detect(probe) {
            let (d, info) = crate::ps::PsDemuxer::open(reader, dv)?;
            Ok((Demuxer::Ps(d), info))
        } else if crate::ts::detect(probe).is_some() {
            let (d, info) = crate::ts::TsDemuxer::open(reader, dv)?;
            Ok((Demuxer::Ts(d), info))
        } else {
            let (d, info) = VideoDemuxer::open(reader, dv)?;
            Ok((Demuxer::Mkv(d), info))
        }
    }

    pub fn next_access_unit(&mut self) -> Result<Option<AccessUnit>> { dispatch_demux!(self, next_access_unit) }
    pub fn seek(&mut self, target_us: u64) -> Result<Option<u64>> { dispatch_demux!(self, seek, target_us) }
    pub fn select_audio(&mut self, track: Option<u64>) { dispatch_demux!(self, select_audio, track) }
    pub fn select_subtitle(&mut self, track: Option<u64>) { dispatch_demux!(self, select_subtitle, track) }
    pub fn subtitle_track(&self) -> Option<u64> { dispatch_demux!(self, subtitle_track) }
    pub fn take_audio(&mut self) -> Vec<AudioPacket> { dispatch_demux!(self, take_audio) }
    pub fn take_subtitles(&mut self) -> Vec<SubtitleCue> { dispatch_demux!(self, take_subtitles) }
}

pub struct VideoDemuxer<R: Read + Seek> {
    mkv: MatroskaFile<R>,
    track: u64,
    codec: Codec,
    width: u32,
    height: u32,
    nal_length_size: usize,
    parameter_sets: Vec<u8>,
    scale_ns: u64,
    frame: Frame,
    dv: DvHandling,
    duration_us: u64,
    audio_track: Option<u64>,
    lace: LaceClock,
    audio_out: VecDeque<AudioPacket>,
    subtitles: Vec<SubtitleInfo>,
    subtitle_track: Option<u64>,
    subtitle_out: VecDeque<SubtitleCue>,
    pgs: crate::sub_pic::PgsDecoder,
    dvb: crate::sub_pic::DvbSubDecoder,
    vobsub_tracks: std::collections::HashMap<u64, crate::sub_pic::VobSubDecoder>,
    zlib_tracks: std::collections::HashSet<u64>,
    /// Access units read ahead by `seek`, handed out before the file is read again.
    pending: VecDeque<AccessUnit>,
    /// True right after an HEVC seek until the first non-RASL picture is emitted.
    skip_rasl: bool,
}

impl<R: Read + Seek> VideoDemuxer<R> {
    /// `dv` says what happens to the Dolby Vision NAL units, see `DvHandling`.
    pub fn open(reader: R, dv: DvHandling) -> Result<(VideoDemuxer<R>, VideoInfo)> {
        let mkv = MatroskaFile::open(reader).map_err(|e| format!("not a Matroska file: {e}"))?;
        let track = mkv
            .tracks()
            .iter()
            .find(|t| t.track_type() == TrackType::Video && Codec::from_mkv_track(t.codec_id(), t.codec_private()).is_some())
            .ok_or("no video track in a format the decoder plays")?;
        let codec = Codec::from_mkv_track(track.codec_id(), track.codec_private()).expect("filtered above");
        let video = track.video().ok_or("video track without video settings")?;
        let private = track.codec_private().unwrap_or_default();
        // V_MS/VFW/FOURCC stores a 40-byte BITMAPINFOHEADER followed by codec extradata
        let vfw_extra = if track.codec_id() == CODEC_ID_MS_VFW && private.len() > 40 { &private[40..] } else { private };
        let (nal_length_size, parameter_sets) = match codec {
            Codec::Hevc => parse_hvcc(track.codec_private().ok_or("HEVC track without codec private data")?)?,
            Codec::H264 | Codec::H264Mvc => parse_avcc(track.codec_private().ok_or("H.264 track without codec private data")?)?,
            // sequence header / VOL extradata goes in front of each keyframe
            Codec::Mpeg12 | Codec::Mpeg4 | Codec::Vc1 | Codec::Wmv3 => (0, vfw_extra.to_vec()),
            Codec::Vp9 | Codec::Av1 | Codec::Mjpeg => (0, Vec::new()),
        };
        let (bit_depth, chroma) = match codec {
            Codec::Hevc => (hvcc_bit_depth(private), hvcc_chroma(private)),
            Codec::H264 | Codec::H264Mvc => avcc_format(private),
            Codec::Av1 => av1_format(private),
            _ => (8, "4:2:0"),
        };

        let (fps_num, fps_den) = track
            .default_duration()
            .map(|d| snap_fps(1_000_000_000, d.get()))
            .unwrap_or((24000, 1001));
        let scale_ns = mkv.info().timestamp_scale().get();
        let duration_us = mkv.info().duration().map(|d| (d * scale_ns as f64 / 1000.0) as u64).unwrap_or(0);

        // The crate's mastering and light-level getters return wrong values (the Y chromaticities repeat the X
        // values, the light levels read 9), so only the transfer function is taken from the container; the
        // metadata itself comes from the SEI messages of the stream, see `parse_hdr10_sei`.
        let transfer = match video.colour().and_then(|c| c.transfer_characteristics()) {
            Some(matroska_demuxer::TransferCharacteristics::Bt2100) => Transfer::Pq,
            Some(matroska_demuxer::TransferCharacteristics::Hlg) => Transfer::Hlg,
            _ => Transfer::Sdr,
        };

        let audio = mkv
            .tracks()
            .iter()
            .filter(|t| t.track_type() == TrackType::Audio)
            .map(|t| AudioInfo {
                track: t.track_number().get(),
                codec: t.codec_id().to_string(),
                channels: t.audio().map(|a| a.channels().get() as u32).unwrap_or(0),
                sample_rate: t.audio().map(|a| a.sampling_frequency() as u32).unwrap_or(0),
                language: track_language(t.language()),
                name: t.name().map(str::to_string),
                default: t.flag_default(),
                dts_ext: Default::default(), codec_private: t.codec_private().unwrap_or(&[]).to_vec(),
            })
            .collect();
        let mut vobsub_tracks = std::collections::HashMap::new();
        let mut zlib_tracks = std::collections::HashSet::new();
        let subtitles: Vec<SubtitleInfo> = mkv
            .tracks()
            .iter()
            .filter(|t| t.track_type() == TrackType::Subtitle)
            .map(|t| {
                let num = t.track_number().get();
                let mut unsupported_encoding = false;
                if let Some(encs) = t.content_encodings() {
                    for enc in encs {
                        match enc.encoding() {
                            matroska_demuxer::ContentEncodingValue::Compression(c)
                                if c.algo() == matroska_demuxer::ContentCompAlgo::Zlib =>
                            {
                                zlib_tracks.insert(num);
                            }
                            _ => unsupported_encoding = true,
                        }
                    }
                }
                if t.codec_id() == "S_VOBSUB" {
                    vobsub_tracks.insert(num, crate::sub_pic::VobSubDecoder::from_codec_private(t.codec_private().unwrap_or_default()));
                }
                SubtitleInfo {
                    track: num,
                    codec: t.codec_id().to_string(),
                    language: track_language(t.language()),
                    name: t.name().map(str::to_string),
                    default: t.flag_default(),
                    forced: t.flag_forced(),
                    hearing_impaired: t.flag_hearing_impaired(),
                    encoded: unsupported_encoding,
                }
            })
            .collect();

        let width = video.pixel_width().get() as u32;
        let height = video.pixel_height().get() as u32;
        let info = VideoInfo {
            width,
            height,
            fps_num,
            fps_den,
            duration_us,
            transfer,
            codec,
            aspect: display_aspect(video.pixel_width().get(), video.pixel_height().get(), video.display_width().map(|v| v.get()), video.display_height().map(|v| v.get())),
            bit_depth,
            chroma,
            primaries: video.colour().and_then(|c| c.primaries()).map(|p| format!("{p:?}")),
            audio,
            subtitles: subtitles.clone(),
        };
        let number = track.track_number().get();
        Ok((VideoDemuxer { mkv, track: number, codec, width, height, nal_length_size, parameter_sets, scale_ns, frame: Frame::default(), dv, duration_us, audio_track: None, lace: LaceClock::default(), audio_out: VecDeque::new(), subtitles, subtitle_track: None, subtitle_out: VecDeque::new(), pgs: crate::sub_pic::PgsDecoder::default(), dvb: crate::sub_pic::DvbSubDecoder::default(), vobsub_tracks, zlib_tracks, pending: VecDeque::new(), skip_rasl: false }, info))
    }

    /// Positions the demuxer so that the next access unit is the last keyframe at or before `target_us`.
    ///
    /// The container seek lands on the first frame after a timestamp, which can be a delta frame, so the
    /// file is read from a few seconds earlier and the access units since the latest keyframe are kept
    /// until one passes the target. Returns the presentation time of that keyframe, or `None` when the
    /// file ends before the target.
    pub fn seek(&mut self, target_us: u64) -> Result<Option<u64>> {
        const LEAD_US: u64 = 6_000_000;
        // a longer keyframe distance than this is not buffered; the first keyframe after the target is used
        const MAX_BUFFERED: usize = 480;
        self.pending.clear();
        self.audio_out.clear();
        self.subtitle_out.clear();
        self.pgs.reset();
        self.lace.reset();
        // a target at or past the end plays the last second
        let target_us = if self.duration_us > 0 { target_us.min(self.duration_us.saturating_sub(1_000_000)) } else { target_us };
        let from_ns = target_us.saturating_sub(LEAD_US) * 1000;
        self.mkv.seek(from_ns / self.scale_ns).map_err(|e| format!("seek failed: {e}"))?;
        // the access units since the best start keyframe so far
        let mut queue: VecDeque<AccessUnit> = VecDeque::new();
        while let Some(au) = self.read_access_unit()? {
            if au.keyframe {
                let past = au.pts_us > target_us;
                if !past {
                    queue.clear();
                }
                queue.push_back(au);
                if past {
                    // a keyframe after the target ends the search: the queue starts at the best earlier one, or
                    // at this keyframe when none was found
                    break;
                }
            } else if !queue.is_empty() {
                let past = au.pts_us > target_us;
                queue.push_back(au);
                if past || queue.len() > MAX_BUFFERED {
                    break;
                }
            }
            // delta frames without a keyframe before them cannot be decoded and are skipped
        }
        // Drop undecodable RASL leading pictures (NAL 8/9) immediately following a CRA keyframe so
        // Amlogic's dual-layer HEVC EL decoder never livelocks trying to decode missing references.
        if self.codec == Codec::Hevc {
            let mut filtered = VecDeque::with_capacity(queue.len());
            let mut skipping = false;
            for (idx, au) in queue.into_iter().enumerate() {
                if idx == 0 {
                    skipping = true;
                    filtered.push_back(au);
                } else if skipping && is_hevc_rasl(&au.data) {
                    continue;
                } else {
                    skipping = false;
                    filtered.push_back(au);
                }
            }
            self.skip_rasl = skipping;
            self.pending = filtered;
        } else {
            self.skip_rasl = false;
            self.pending = queue;
        }
        let start = self.pending.front().map(|au| au.pts_us);
        // audio read while looking for the keyframe that is older than the start is not needed
        if let Some(start) = start {
            self.audio_out.retain(|packet| packet.pts_us + 100_000 >= start);
        }
        Ok(start)
    }

    /// Chooses the audio track whose packets `take_audio` returns, `None` for no audio.
    pub fn select_audio(&mut self, track: Option<u64>) {
        self.audio_track = track;
        self.audio_out.clear();
        let frame_us = track
            .and_then(|n| self.mkv.tracks().iter().find(|t| t.track_number().get() == n))
            .map(|t| audio_frame_us(t.default_duration().map(|d| d.get()), t.codec_id(), t.audio().map(|a| a.sampling_frequency() as u32).unwrap_or(0)))
            .unwrap_or(0);
        self.lace = LaceClock::new(frame_us);
    }

    /// Chooses the subtitle track whose lines `take_subtitles` returns, `None` for no subtitles. Only text tracks
    /// produce lines.
    pub fn select_subtitle(&mut self, track: Option<u64>) {
        self.subtitle_track = track;
        self.subtitle_out.clear();
        self.pgs.reset();
        self.dvb.reset();
    }

    /// The subtitle track whose lines are collected.
    pub fn subtitle_track(&self) -> Option<u64> {
        self.subtitle_track
    }

    /// The lines of the selected subtitle track read so far, in file order.
    pub fn take_subtitles(&mut self) -> Vec<SubtitleCue> {
        self.subtitle_out.drain(..).collect()
    }

    /// The packets of the selected audio track read so far, in file order. They are collected while the
    /// video is read, so a caller takes them after each access unit.
    pub fn take_audio(&mut self) -> Vec<AudioPacket> {
        self.audio_out.drain(..).collect()
    }

    /// The next access unit in decode order, `None` at the end of the file.
    pub fn next_access_unit(&mut self) -> Result<Option<AccessUnit>> {
        if let Some(au) = self.pending.pop_front() {
            return Ok(Some(au));
        }
        while let Some(au) = self.read_access_unit()? {
            if self.skip_rasl {
                if is_hevc_rasl(&au.data) {
                    continue;
                }
                self.skip_rasl = false;
            }
            return Ok(Some(au));
        }
        Ok(None)
    }

    fn read_access_unit(&mut self) -> Result<Option<AccessUnit>> {
        loop {
            if !self.mkv.next_frame(&mut self.frame).map_err(|e| format!("read error: {e}"))? {
                return Ok(None);
            }
            if self.frame.track != self.track {
                if Some(self.frame.track) == self.audio_track {
                    let pts_us = self.lace.pts(self.frame.timestamp * self.scale_ns / 1000);
                    self.audio_out.push_back(AudioPacket { pts_us, data: self.frame.data.clone() });
                } else if Some(self.frame.track) == self.subtitle_track {
                    let codec = self.subtitles.iter().find(|t| t.track == self.frame.track).map(|t| t.codec.as_str()).unwrap_or("");
                    let start_us = self.frame.timestamp * self.scale_ns / 1000;
                    let decompressed;
                    let payload: &[u8] = if self.zlib_tracks.contains(&self.frame.track) {
                        match crate::sub_pic::zlib_decompress(&self.frame.data) {
                            Some(d) => {
                                decompressed = d;
                                &decompressed
                            }
                            None => continue,
                        }
                    } else {
                        &self.frame.data
                    };
                    match codec {
                        "S_HDMV/PGS" | "S_DVBSUB" => {
                            let events = if codec == "S_HDMV/PGS" {
                                self.pgs.feed(payload)
                            } else {
                                self.dvb.feed(payload)
                            };
                            for ev in events {
                                // Close any open-ended PGS cue that preceded this display set.
                                if let Some(prev) = self.subtitle_out.back_mut() {
                                    if prev.image.is_some() && prev.end_us > start_us {
                                        prev.end_us = start_us;
                                    }
                                }
                                match ev {
                                    crate::sub_pic::PgsEvent::Show(img) => {
                                        self.subtitle_out.push_back(SubtitleCue {
                                            start_us,
                                            end_us: start_us + 10_000_000,
                                            text: String::new(),
                                            image: Some(img),
                                        });
                                    }
                                    crate::sub_pic::PgsEvent::Clear => {
                                        self.subtitle_out.push_back(SubtitleCue {
                                            start_us,
                                            end_us: start_us,
                                            text: String::new(),
                                            image: None,
                                        });
                                    }
                                }
                            }
                        }
                        "S_VOBSUB" => {
                            if let Some(dec) = self.vobsub_tracks.get(&self.frame.track) {
                                if let Some((img, spu_dur)) = dec.decode(payload) {
                                    let dur = self.frame.duration.map(|d| d * self.scale_ns / 1000).unwrap_or(spu_dur);
                                    self.subtitle_out.push_back(SubtitleCue {
                                        start_us,
                                        end_us: start_us + dur,
                                        text: String::new(),
                                        image: Some(img),
                                    });
                                }
                            }
                        }
                        _ => {
                            if let Some(text) = cue_text(codec, payload) {
                                let end_us = start_us + self.frame.duration.map(|d| d * self.scale_ns / 1000).unwrap_or(4_000_000);
                                self.subtitle_out.push_back(SubtitleCue { start_us, end_us, text, image: None });
                            }
                        }
                    }
                }
                continue;
            }
            let pts_us = self.frame.timestamp * self.scale_ns / 1000;
            let container_key = self.frame.is_keyframe.unwrap_or(false);
            let (data, keyframe, dv_rpu, dv_el) = match self.codec {
                Codec::Hevc => to_annex_b(&self.frame.data, self.nal_length_size, &self.parameter_sets, self.dv)?,
                Codec::H264 | Codec::H264Mvc => (h264_annex_b(&self.frame.data, self.nal_length_size, &self.parameter_sets)?, h264_keyframe(&self.frame.data, self.nal_length_size), false, false),
                Codec::Mpeg12 => {
                    let keyframe = mpeg2_keyframe(&self.frame.data);
                    let mut data = Vec::with_capacity(self.frame.data.len() + self.parameter_sets.len());
                    if keyframe && !self.parameter_sets.is_empty() && !has_start_code(&self.frame.data, 0xb3) {
                        data.extend(&self.parameter_sets);
                    }
                    data.extend(&self.frame.data);
                    (data, keyframe, false, false)
                }
                Codec::Vp9 => (crate::codec_frame::vp9_frame_aml(&self.frame.data), container_key || vp9_keyframe(&self.frame.data), false, false),
                Codec::Av1 => (crate::codec_frame::av1_frame_aml(&self.frame.data), container_key, false, false),
                Codec::Vc1 => (crate::codec_frame::wvc1_frame_aml(&self.frame.data, &self.parameter_sets, container_key), container_key, false, false),
                Codec::Wmv3 => (crate::codec_frame::wmv3_frame_aml(&self.frame.data, &self.parameter_sets, self.width, self.height, container_key), container_key, false, false),
                Codec::Mpeg4 => (crate::codec_frame::mpeg4_frame_aml(&self.frame.data, &self.parameter_sets, container_key), container_key, false, false),
                Codec::Mjpeg => (self.frame.data.clone(), true, false, false),
            };
            return Ok(Some(AccessUnit { pts_us, keyframe, dv_rpu, dv_el, data }));
        }
    }
}

/// True when an Annex-B HEVC access unit's first VCL slice is a RASL leading picture (NAL 8 or 9).
fn is_hevc_rasl(annex_b: &[u8]) -> bool {
    let mut i = 0;
    while i + 3 < annex_b.len() {
        if annex_b[i] == 0 && annex_b[i + 1] == 0 && annex_b[i + 2] == 1 {
            let nal_type = (annex_b[i + 3] >> 1) & 0x3f;
            if nal_type <= 31 {
                return nal_type == 8 || nal_type == 9;
            }
            i += 4;
        } else {
            i += 1;
        }
    }
    false
}

/// Bit depth and chroma subsampling from an AV1CodecConfigurationRecord (`av1C`).
pub(crate) fn av1_format(av1c: &[u8]) -> (u32, &'static str) {
    if av1c.len() < 4 || (av1c[0] & 0x7f) != 1 {
        return (8, "4:2:0");
    }
    let flags = av1c[2];
    let high_bitdepth = (flags & 0x40) != 0;
    let twelve_bit = (flags & 0x20) != 0;
    let monochrome = (flags & 0x10) != 0;
    let sub_x = (flags & 0x08) != 0;
    let sub_y = (flags & 0x04) != 0;
    let depth = match (high_bitdepth, twelve_bit) {
        (true, true) => 12,
        (true, false) => 10,
        _ => 8,
    };
    let chroma = if monochrome {
        "4:0:0"
    } else if sub_x && sub_y {
        "4:2:0"
    } else if sub_x {
        "4:2:2"
    } else {
        "4:4:4"
    };
    (depth, chroma)
}

/// True when a VP9 uncompressed frame header signals a keyframe (frame_type == 0, show_existing_frame == 0).
pub(crate) fn vp9_keyframe(data: &[u8]) -> bool {
    let Some(&b) = data.first() else { return false };
    // frame_marker (2b == 2), profile_low (1b), profile_high (1b)
    if (b >> 6) != 2 {
        return false;
    }
    let profile = ((b >> 5) & 1) | (((b >> 4) & 1) << 1);
    let shift = if profile == 3 { 2 } else { 3 };
    let show_existing = ((b >> shift) & 1) != 0;
    let frame_type = (b >> (shift - 1)) & 1;
    !show_existing && frame_type == 0
}

/// Reads the mastering display and content light level SEI messages from an Annex-B access unit.
pub fn parse_hdr10_sei(annex_b: &[u8]) -> Option<Hdr10> {
    let mut hdr = Hdr10 { max_cll: None, max_fall: None, primaries: None, max_luminance: None, min_luminance: None };
    let mut found = false;
    let mut i = 0;
    while i + 3 < annex_b.len() {
        if annex_b[i] == 0 && annex_b[i + 1] == 0 && annex_b[i + 2] == 1 {
            let start = i + 3;
            let end = annex_b[start..].windows(3).position(|w| w == [0, 0, 1]).map(|p| start + p).unwrap_or(annex_b.len());
            // prefix SEI: NAL type 39
            if (annex_b[start] >> 1) & 0x3f == 39 {
                let rbsp = unescape(&annex_b[start + 2..end]);
                found |= read_sei_messages(&rbsp, &mut hdr);
            }
            i = end;
        } else {
            i += 1;
        }
    }
    found.then_some(hdr)
}

/// Extracts an HDR10+ (SMPTE ST 2094-40, ITU-T T.35 country=0xB5 provider=0x003C/0x0001 app=0x04)
/// dynamic metadata payload from HEVC prefix SEI NAL units in an Annex-B access unit.
pub fn parse_hdr10p_sei(annex_b: &[u8]) -> Option<Vec<u8>> {
    let mut i = 0;
    while i + 3 < annex_b.len() {
        if annex_b[i] == 0 && annex_b[i + 1] == 0 && annex_b[i + 2] == 1 {
            let start = i + 3;
            let end = annex_b[start..].windows(3).position(|w| w == [0, 0, 1]).map(|p| start + p).unwrap_or(annex_b.len());
            if (annex_b[start] >> 1) & 0x3f == 39 {
                let rbsp = unescape(&annex_b[start + 2..end]);
                let mut pos = 0;
                while pos + 2 < rbsp.len() {
                    let mut payload_type = 0usize;
                    while rbsp.get(pos) == Some(&0xff) {
                        payload_type += 255;
                        pos += 1;
                    }
                    payload_type += *rbsp.get(pos).unwrap_or(&0) as usize;
                    pos += 1;
                    let mut size = 0usize;
                    while rbsp.get(pos) == Some(&0xff) {
                        size += 255;
                        pos += 1;
                    }
                    size += *rbsp.get(pos).unwrap_or(&0) as usize;
                    pos += 1;
                    let Some(payload) = rbsp.get(pos..pos + size) else { break };
                    if payload_type == 4 && payload.len() >= 6 && payload[..6] == [0xB5, 0x00, 0x3C, 0x00, 0x01, 0x04] {
                        return Some(payload.to_vec());
                    }
                    pos += size;
                }
            }
            i = end;
        } else {
            i += 1;
        }
    }
    None
}

/// Removes the emulation prevention bytes (00 00 03 -> 00 00).
fn unescape(nal: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(nal.len());
    let mut zeros = 0;
    for &b in nal {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

fn read_sei_messages(rbsp: &[u8], hdr: &mut Hdr10) -> bool {
    let mut found = false;
    let mut pos = 0;
    while pos + 2 < rbsp.len() {
        let mut payload_type = 0usize;
        while rbsp.get(pos) == Some(&0xff) {
            payload_type += 255;
            pos += 1;
        }
        payload_type += *rbsp.get(pos).unwrap_or(&0) as usize;
        pos += 1;
        let mut size = 0usize;
        while rbsp.get(pos) == Some(&0xff) {
            size += 255;
            pos += 1;
        }
        size += *rbsp.get(pos).unwrap_or(&0) as usize;
        pos += 1;
        let Some(payload) = rbsp.get(pos..pos + size) else { break };
        let u16_at = |o: usize| u16::from_be_bytes([payload[o], payload[o + 1]]);
        let u32_at = |o: usize| u32::from_be_bytes([payload[o], payload[o + 1], payload[o + 2], payload[o + 3]]);
        match payload_type {
            // mastering display colour volume: primaries in the order G, B, R (units of 0.00002), white point,
            // maximum and minimum luminance (units of 0.0001 cd/m2)
            137 if size >= 24 => {
                let xy = |c: usize| (u16_at(c * 4) as f64 * 0.00002, u16_at(c * 4 + 2) as f64 * 0.00002);
                hdr.primaries = Some([xy(2), xy(0), xy(1), (u16_at(12) as f64 * 0.00002, u16_at(14) as f64 * 0.00002)]);
                hdr.max_luminance = Some(u32_at(16) as f64 * 0.0001);
                hdr.min_luminance = Some(u32_at(20) as f64 * 0.0001);
                found = true;
            }
            // content light level
            144 if size >= 4 => {
                hdr.max_cll = Some(u16_at(0) as u32);
                hdr.max_fall = Some(u16_at(2) as u32);
                found = true;
            }
            _ => {}
        }
        pos += size;
        // stop at the trailing bits
        if rbsp.get(pos) == Some(&0x80) {
            break;
        }
    }
    found
}

/// Bits per luma sample from the hvcC record (byte 17 holds `bitDepthLumaMinus8`).
pub(crate) fn hvcc_bit_depth(hvcc: &[u8]) -> u32 {
    hvcc.get(17).map(|b| (b & 7) as u32 + 8).unwrap_or(8)
}

/// Chroma subsampling from the hvcC record (byte 16 holds `chromaFormat`).
pub(crate) fn hvcc_chroma(hvcc: &[u8]) -> &'static str {
    match hvcc.get(16).map(|b| b & 3) {
        Some(0) => "4:0:0",
        Some(2) => "4:2:2",
        Some(3) => "4:4:4",
        _ => "4:2:0",
    }
}

/// Reads the NAL length size and the parameter sets (as Annex-B) from an `hvcC` record.
pub(crate) fn parse_hvcc(hvcc: &[u8]) -> Result<(usize, Vec<u8>)> {
    if hvcc.len() < 23 || hvcc[0] != 1 {
        return Err("unsupported hvcC record".into());
    }
    let nal_length_size = (hvcc[21] & 3) as usize + 1;
    let arrays = hvcc[22] as usize;
    let mut pos = 23;
    let mut sets = Vec::new();
    for _ in 0..arrays {
        let count = u16::from_be_bytes([*hvcc.get(pos + 1).ok_or("truncated hvcC")?, *hvcc.get(pos + 2).ok_or("truncated hvcC")?]) as usize;
        pos += 3;
        for _ in 0..count {
            let len = u16::from_be_bytes([*hvcc.get(pos).ok_or("truncated hvcC")?, *hvcc.get(pos + 1).ok_or("truncated hvcC")?]) as usize;
            let nal = hvcc.get(pos + 2..pos + 2 + len).ok_or("truncated hvcC")?;
            sets.extend(START_CODE);
            sets.extend(nal);
            pos += 2 + len;
        }
    }
    Ok((nal_length_size, sets))
}

/// Reads the NAL length size and the parameter sets (as Annex-B) from an `avcC` record.
pub(crate) fn parse_avcc(avcc: &[u8]) -> Result<(usize, Vec<u8>)> {
    if avcc.len() < 7 || avcc[0] != 1 {
        return Err("unsupported avcC record".into());
    }
    let nal_length_size = (avcc[4] & 3) as usize + 1;
    let mut pos = 5;
    let mut sets = Vec::new();
    // the sequence parameter sets (count in the low five bits), then the picture parameter sets
    for mask in [0x1fu8, 0xff] {
        let count = (*avcc.get(pos).ok_or("truncated avcC")? & mask) as usize;
        pos += 1;
        for _ in 0..count {
            let len = u16::from_be_bytes([*avcc.get(pos).ok_or("truncated avcC")?, *avcc.get(pos + 1).ok_or("truncated avcC")?]) as usize;
            let nal = avcc.get(pos + 2..pos + 2 + len).ok_or("truncated avcC")?;
            sets.extend(START_CODE);
            sets.extend(nal);
            pos += 2 + len;
        }
    }
    Ok((nal_length_size, sets))
}

/// Bit depth and chroma format of an H.264 stream. The `avcC` record carries them only for the high profiles;
/// anything else is 8-bit 4:2:0.
pub(crate) fn avcc_format(avcc: &[u8]) -> (u32, &'static str) {
    let profile = avcc.get(1).copied().unwrap_or(0);
    if !matches!(profile, 100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135) {
        return (8, "4:2:0");
    }
    // skip the sequence and picture parameter sets to the extension
    let mut pos = 5;
    for mask in [0x1fu8, 0xff] {
        let Some(count) = avcc.get(pos).map(|b| (b & mask) as usize) else { return (8, "4:2:0") };
        pos += 1;
        for _ in 0..count {
            let Some(len) = avcc.get(pos..pos + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize) else { return (8, "4:2:0") };
            pos += 2 + len;
        }
    }
    let chroma = match avcc.get(pos).map(|b| b & 3) {
        Some(0) => "4:0:0",
        Some(2) => "4:2:2",
        Some(3) => "4:4:4",
        _ => "4:2:0",
    };
    (avcc.get(pos + 1).map(|b| (b & 7) as u32 + 8).unwrap_or(8), chroma)
}

/// An IDR picture (NAL unit type 5) or a recovery point SEI (type 6 with payload 6) starts a decodable group.
pub(crate) fn h264_keyframe(sample: &[u8], nal_length_size: usize) -> bool {
    let mut pos = 0;
    while pos + nal_length_size <= sample.len() {
        let len = sample[pos..pos + nal_length_size].iter().fold(0usize, |n, b| (n << 8) | *b as usize);
        pos += nal_length_size;
        let Some(nal) = sample.get(pos..pos + len) else { return false };
        pos += len;
        match nal.first().map(|b| b & 0x1f) {
            Some(5) => return true,
            Some(6) if nal.get(1) == Some(&6) => return true,
            _ => {}
        }
    }
    false
}

/// Converts one length-prefixed H.264 sample into Annex-B; keyframes get the parameter sets in front. Access unit
/// delimiters (type 9) are dropped and the decoder finds the picture boundaries itself.
pub(crate) fn h264_annex_b(sample: &[u8], nal_length_size: usize, parameter_sets: &[u8]) -> Result<Vec<u8>> {
    let mut body = Vec::with_capacity(sample.len() + 16);
    let mut pos = 0;
    while pos + nal_length_size <= sample.len() {
        let len = sample[pos..pos + nal_length_size].iter().fold(0usize, |n, b| (n << 8) | *b as usize);
        pos += nal_length_size;
        let nal = sample.get(pos..pos + len).ok_or("truncated NAL unit")?;
        pos += len;
        if nal.first().is_some_and(|b| b & 0x1f == 9) {
            continue;
        }
        body.extend(START_CODE);
        body.extend(nal);
    }
    let mut out = Vec::with_capacity(body.len() + parameter_sets.len());
    if h264_keyframe(sample, nal_length_size) {
        out.extend(parameter_sets);
    }
    out.extend(body);
    Ok(out)
}

/// Whether the MPEG-1/2 data holds the start code `00 00 01 <code>`.
fn has_start_code(data: &[u8], code: u8) -> bool {
    data.windows(4).any(|w| w == [0, 0, 1, code])
}

/// An MPEG-1/2 frame is a keyframe when its picture header (start code 0x00) says intra coded: the
/// picture coding type is bits 3 to 5 of the second byte after the start code.
fn mpeg2_keyframe(data: &[u8]) -> bool {
    data.windows(6).find(|w| w[..4] == [0, 0, 1, 0]).is_some_and(|w| (w[5] >> 3) & 7 == 1)
}

/// Converts one length-prefixed sample into an Annex-B access unit.
pub(crate) fn to_annex_b(sample: &[u8], nal_length_size: usize, parameter_sets: &[u8], dv: DvHandling) -> Result<(Vec<u8>, bool, bool, bool)> {
    let mut body = Vec::with_capacity(sample.len() + 16);
    let mut keyframe = false;
    let (mut dv_rpu, mut dv_el) = (false, false);
    let mut pos = 0;
    while pos + nal_length_size <= sample.len() {
        let len = sample[pos..pos + nal_length_size].iter().fold(0usize, |n, b| (n << 8) | *b as usize);
        pos += nal_length_size;
        let nal = sample.get(pos..pos + len).ok_or("truncated NAL unit")?;
        pos += len;
        let Some(&first) = nal.first() else { continue };
        let nal_type = (first >> 1) & 0x3f;
        match nal_type {
            NAL_AUD => continue,
            NAL_DV_RPU | NAL_DV_EL => {
                dv_rpu |= nal_type == NAL_DV_RPU;
                dv_el |= nal_type == NAL_DV_EL;
                match dv {
                    DvHandling::Drop => continue,
                    DvHandling::Keep => {}
                    DvHandling::ConvertTo81 => {
                        if nal_type == NAL_DV_EL {
                            continue;
                        }
                        // an RPU that cannot be rewritten is left out: the engine keeps the metadata of the last one
                        let Some(converted) = convert_rpu_to_81(nal) else { continue };
                        body.extend(START_CODE);
                        body.extend(converted);
                        continue;
                    }
                }
            }
            16..=21 => keyframe = true,
            _ => {}
        }
        body.extend(START_CODE);
        body.extend(nal);
    }
    let mut out = Vec::with_capacity(body.len() + parameter_sets.len() + AUD.len());
    out.extend(AUD);
    if keyframe {
        out.extend(parameter_sets);
    }
    out.extend(body);
    Ok((out, keyframe, dv_rpu, dv_el))
}

/// Rewrites a Dolby Vision RPU NAL unit (header included, no start code) to profile 8.1. `None` when it does not parse.
fn convert_rpu_to_81(nal: &[u8]) -> Option<Vec<u8>> {
    use dolby_vision::rpu::{dovi_rpu::DoviRpu, ConversionMode};
    let mut rpu = DoviRpu::parse_unspec62_nalu(nal).ok()?;
    rpu.convert_with_mode(ConversionMode::To81).ok()?;
    rpu.write_hevc_unspec62_nalu().ok()
}

/// The language of a track. The `Language` element of Matroska defaults to `eng`, and mkvmerge leaves it out when it
/// is English, so a track without one is English.
fn track_language(language: Option<&str>) -> Option<String> {
    Some(language.filter(|l| !l.is_empty()).unwrap_or("eng").to_string())
}

/// The shape the picture is shown in: the display size of the file when it gives one (in pixels, centimetres, inches
/// or as a ratio, which all have the shape as their quotient), else the coded size.
fn display_aspect(width: u64, height: u64, display_width: Option<u64>, display_height: Option<u64>) -> f64 {
    match (display_width, display_height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => w as f64 / h as f64,
        _ => width as f64 / height.max(1) as f64,
    }
}

/// Maps a frame duration in nanoseconds to the usual rational frame rates.
pub(crate) fn snap_fps(num: u64, duration_ns: u64) -> (u32, u32) {
    let fps = num as f64 / duration_ns as f64;
    for (n, d) in [(24000, 1001), (24, 1), (25, 1), (30000, 1001), (30, 1), (50, 1), (60000, 1001), (60, 1)] {
        if (fps - n as f64 / d as f64).abs() < 0.02 {
            return (n, d);
        }
    }
    (num as u32, duration_ns as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn a_track_without_a_language_element_is_english() {
        assert_eq!(track_language(None).as_deref(), Some("eng"));
        assert_eq!(track_language(Some("")).as_deref(), Some("eng"));
        assert_eq!(track_language(Some("ger")).as_deref(), Some("ger"));
        assert_eq!(track_language(Some("und")).as_deref(), Some("und"));
    }

    #[test]
    fn the_shape_of_the_picture_comes_from_the_display_size_or_the_coded_size() {
        assert!((display_aspect(3840, 1608, None, None) - 2.388).abs() < 0.001);
        assert!((display_aspect(720, 576, Some(1024), Some(576)) - 16.0 / 9.0).abs() < 0.001);
        assert!((display_aspect(720, 576, Some(16), Some(9)) - 16.0 / 9.0).abs() < 0.001, "a ratio works as well as pixels");
    }

    #[test]
    fn the_frames_of_a_laced_block_are_spaced_by_the_frame_length() {
        let mut clock = LaceClock::new(32_000);
        let times: Vec<u64> = [0, 0, 0, 0, 128_000, 128_000, 128_000, 128_000, 256_000].iter().map(|t| clock.pts(*t)).collect();
        assert_eq!(times, [0, 32_000, 64_000, 96_000, 128_000, 160_000, 192_000, 224_000, 256_000]);
        clock.reset();
        assert_eq!(clock.pts(256_000), 256_000, "after a seek the same block starts again");
        assert_eq!(LaceClock::new(0).pts(5), 5);
        assert_eq!(LaceClock::new(0).pts(5), 5);
    }

    #[test]
    fn the_frame_length_comes_from_the_track_or_the_codec() {
        assert_eq!(audio_frame_us(Some(32_000_000), "A_EAC3", 48000), 32_000);
        assert_eq!(audio_frame_us(None, "A_EAC3", 48000), 32_000);
        assert_eq!(audio_frame_us(None, "A_AC3", 44100), 34_829);
        assert_eq!(audio_frame_us(None, "A_TRUEHD", 48000), 0);
    }

    fn clip(name: &str) -> Vec<u8> {
        std::fs::read(format!("{}/tests/{name}", env!("CARGO_MANIFEST_DIR"))).expect("fixture")
    }

    #[test]
    fn plays_h264_as_annex_b_with_parameter_sets_on_keyframes() {
        let (mut d, info) = VideoDemuxer::open(Cursor::new(clip("h264.mkv")), DvHandling::Drop).unwrap();
        assert_eq!((info.codec, info.width, info.height, info.bit_depth, info.chroma), (Codec::H264, 320, 240, 8, "4:2:0"));
        let mut keyframes = 0;
        let mut units = 0;
        while let Some(au) = d.next_access_unit().unwrap() {
            units += 1;
            assert_eq!(&au.data[..4], START_CODE, "every unit starts with a start code");
            let first_type = au.data[4] & 0x1f;
            if au.keyframe {
                keyframes += 1;
                assert_eq!(first_type, 7, "a keyframe starts with the sequence parameter set");
            } else {
                assert_ne!(first_type, 7);
            }
        }
        assert_eq!(units, 48);
        assert_eq!(keyframes, 4, "a keyframe every 12 frames of 48");
    }

    #[test]
    fn plays_mpeg2_as_it_is_stored() {
        let (mut d, info) = VideoDemuxer::open(Cursor::new(clip("mpeg2.mkv")), DvHandling::Drop).unwrap();
        assert_eq!((info.codec, info.width, info.height, info.fps_num, info.fps_den), (Codec::Mpeg12, 320, 240, 25, 1));
        let mut keyframes = 0;
        let mut units = 0;
        while let Some(au) = d.next_access_unit().unwrap() {
            units += 1;
            if au.keyframe {
                keyframes += 1;
                assert!(has_start_code(&au.data, 0xb3), "a keyframe carries a sequence header");
            }
        }
        assert_eq!(units, 50);
        assert_eq!(keyframes, 5);
    }

    #[test]
    fn avcc_parameter_sets_and_format() {
        // profile 100, level 4.0, two-byte... length size 4, one SPS (3 bytes), one PPS (2 bytes), 4:2:2 10-bit extension
        let avcc = [1, 100, 0, 40, 0xff, 0xe1, 0, 3, 0x67, 1, 2, 1, 0, 2, 0x68, 9, 0xfe, 0xf2, 0xf2];
        let (len, sets) = parse_avcc(&avcc).unwrap();
        assert_eq!(len, 4);
        assert_eq!(sets, [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 9]);
        assert_eq!(avcc_format(&avcc), (10, "4:2:2"));
        assert_eq!(avcc_format(&[1, 77, 0, 30, 0xff, 0xe0, 0]), (8, "4:2:0"));
        assert!(parse_avcc(&avcc[..9]).is_err());
    }

    fn fixture() -> Vec<u8> {
        std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/hdr10.mkv")).expect("fixture")
    }

    #[test]
    fn reads_the_stream_properties_and_the_transfer_function() {
        let (_, info) = VideoDemuxer::open(Cursor::new(fixture()), DvHandling::Drop).unwrap();
        assert_eq!((info.width, info.height), (640, 360));
        assert_eq!((info.fps_num, info.fps_den), (24000, 1001));
        assert!(info.duration_us > 1_900_000 && info.duration_us < 2_200_000, "{}", info.duration_us);
        assert_eq!(info.transfer, Transfer::Pq);
    }

    #[test]
    fn hdr10_metadata_comes_from_the_sei_messages_of_the_first_keyframe() {
        let (mut demuxer, _) = VideoDemuxer::open(Cursor::new(fixture()), DvHandling::Drop).unwrap();
        let first = demuxer.next_access_unit().unwrap().unwrap();
        assert!(first.keyframe);
        let hdr = parse_hdr10_sei(&first.data).expect("SEI metadata");
        assert_eq!((hdr.max_cll, hdr.max_fall), (Some(1000), Some(400)));
        assert_eq!(hdr.max_luminance, Some(1000.0));
        assert!((hdr.min_luminance.unwrap() - 0.0001).abs() < 1e-9);
        let p = hdr.primaries.unwrap();
        for (got, want) in p.iter().zip([(0.68, 0.32), (0.265, 0.69), (0.15, 0.06), (0.3127, 0.329)]) {
            assert!((got.0 - want.0).abs() < 1e-4 && (got.1 - want.1).abs() < 1e-4, "{got:?} vs {want:?}");
        }
    }

    #[test]
    fn a_stream_without_sei_has_no_hdr10_metadata() {
        assert_eq!(parse_hdr10_sei(&[0, 0, 0, 1, 0x46, 0x01, 0x50]), None);
    }

    #[test]
    fn emulation_prevention_bytes_are_removed() {
        assert_eq!(unescape(&[1, 0, 0, 3, 1, 0, 0, 3, 0, 5]), [1, 0, 0, 1, 0, 0, 0, 5]);
    }

    #[test]
    fn every_access_unit_starts_with_a_delimiter_and_keyframes_carry_parameter_sets() {
        let (mut demuxer, _) = VideoDemuxer::open(Cursor::new(fixture()), DvHandling::Drop).unwrap();
        let (mut count, mut keyframes, mut max_pts) = (0, 0, 0);
        while let Some(au) = demuxer.next_access_unit().unwrap() {
            assert_eq!(&au.data[..7], &AUD, "access unit {count} starts with a delimiter");
            let types = nal_types(&au.data);
            assert_eq!(types[0], 35);
            if au.keyframe {
                keyframes += 1;
                assert_eq!(&types[1..4], &[32, 33, 34], "VPS, SPS, PPS in front of a keyframe: {types:?}");
            } else {
                assert!(!types.contains(&33), "no parameter sets in a delta frame");
            }
            assert!(!types.iter().any(|t| *t == 62 || *t == 63));
            max_pts = max_pts.max(au.pts_us);
            count += 1;
        }
        assert_eq!(count, 48, "two seconds at 24000/1001 fps");
        assert!(keyframes >= 4, "keyint 12 gives several keyframes, got {keyframes}");
        // access units come in decode order, so the last one need not carry the highest timestamp
        assert!(max_pts > 1_900_000, "{max_pts}");
    }

    #[test]
    fn the_delimiter_split_recovers_the_access_units() {
        let (mut demuxer, _) = VideoDemuxer::open(Cursor::new(fixture()), DvHandling::Drop).unwrap();
        let mut stream = Vec::new();
        let mut count = 0;
        while let Some(au) = demuxer.next_access_unit().unwrap() {
            stream.extend(au.data);
            count += 1;
        }
        assert_eq!(crate::split_access_units(&stream).len(), count);
    }

    #[test]
    fn dolby_vision_nal_units_are_dropped() {
        let mut sample = Vec::new();
        for (nal_type, payload) in [(19u8, 0xAAu8), (62, 0xBB), (63, 0xCC)] {
            sample.extend([0, 0, 0, 3, nal_type << 1, 1, payload]);
        }
        let (out, keyframe, rpu, el) = to_annex_b(&sample, 4, &[0, 0, 0, 1, 0x40, 1], DvHandling::Drop).unwrap();
        assert!(keyframe);
        assert_eq!(nal_types(&out), [35, 32, 19]);
        assert!(rpu && el, "the flags report what was dropped");
    }

    #[test]
    fn dolby_vision_nal_units_stay_when_asked_for() {
        let mut sample = Vec::new();
        for (nal_type, payload) in [(19u8, 0xAAu8), (62, 0xBB), (63, 0xCC)] {
            sample.extend([0, 0, 0, 3, nal_type << 1, 1, payload]);
        }
        let (out, _, rpu, el) = to_annex_b(&sample, 4, &[0, 0, 0, 1, 0x40, 1], DvHandling::Keep).unwrap();
        assert_eq!(nal_types(&out), [35, 32, 19, 62, 63]);
        assert!(rpu && el);
        let (plain, _, rpu, el) = to_annex_b(&[0, 0, 0, 3, 1 << 1, 1, 7], 4, &[], DvHandling::Keep).unwrap();
        assert_eq!(nal_types(&plain), [35, 1]);
        assert!(!rpu && !el);
    }

    #[test]
    fn a_profile_7_rpu_becomes_profile_8_and_the_enhancement_layer_goes() {
        let rpu = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/p7_rpu.nal")).unwrap();
        assert_eq!(rpu[..2], [0x7c, 0x01]);
        let converted = convert_rpu_to_81(&rpu).expect("the real RPU converts");
        assert_eq!(converted[..2], [0x7c, 0x01], "still an RPU NAL unit");
        assert!(converted.len() < rpu.len(), "{} vs {}", converted.len(), rpu.len());
        let reparsed = dolby_vision::rpu::dovi_rpu::DoviRpu::parse_unspec62_nalu(&converted).unwrap();
        assert_eq!(reparsed.dovi_profile, 8);

        // a sample with the base layer, the RPU and an enhancement layer
        let mut sample = vec![0, 0, 0, 4, 19 << 1, 1, 0xAA, 0xBB];
        sample.extend((rpu.len() as u32).to_be_bytes());
        sample.extend(&rpu);
        sample.extend([0, 0, 0, 3, 63 << 1, 1, 0xCC]);
        let (out, keyframe, has_rpu, has_el) = to_annex_b(&sample, 4, &[], DvHandling::ConvertTo81).unwrap();
        assert!(keyframe && has_rpu && has_el);
        assert_eq!(nal_types(&out), [35, 19, 62], "no enhancement layer, the RPU stays");
        let start = out.windows(4).position(|w| w == [0, 0, 0, 1] && (out.len() > 5)).map(|_| out.len() - converted.len() - 4).unwrap();
        assert_eq!(&out[start + 4..], &converted[..]);
        // an RPU that does not parse is left out
        let broken = [0, 0, 0, 5, 62 << 1, 1, 1, 2, 3];
        let (out, _, _, _) = to_annex_b(&broken, 4, &[], DvHandling::ConvertTo81).unwrap();
        assert_eq!(nal_types(&out), [35]);
    }

    const AUDIO_FIXTURE: &[u8] = include_bytes!("../tests/hdr10-audio.mkv");

    #[test]
    fn the_audio_tracks_are_listed_with_their_codec_channels_and_language() {
        let (_, info) = VideoDemuxer::open(Cursor::new(AUDIO_FIXTURE.to_vec()), DvHandling::Drop).unwrap();
        assert_eq!(info.audio.len(), 2);
        assert_eq!((info.audio[0].codec.as_str(), info.audio[0].channels, info.audio[0].sample_rate), ("A_AC3", 6, 48000));
        assert_eq!(info.audio[0].language.as_deref(), Some("eng"));
        assert_eq!((info.audio[1].codec.as_str(), info.audio[1].language.as_deref()), ("A_EAC3", Some("deu")));
        assert_ne!(info.audio[0].track, info.audio[1].track);
        // a file without audio has none
        let (_, plain) = VideoDemuxer::open(Cursor::new(fixture()), DvHandling::Drop).unwrap();
        assert!(plain.audio.is_empty());
    }

    #[test]
    fn the_packets_of_the_selected_track_come_with_the_video_in_order() {
        let (mut d, info) = VideoDemuxer::open(Cursor::new(AUDIO_FIXTURE.to_vec()), DvHandling::Drop).unwrap();
        d.select_audio(Some(info.audio[0].track));
        let mut packets = Vec::new();
        let mut video = 0;
        while d.next_access_unit().unwrap().is_some() {
            video += 1;
            packets.extend(d.take_audio());
        }
        // the audio after the last picture is read by the call that finds the end of the file
        packets.extend(d.take_audio());
        assert_eq!(video, 48);
        // two seconds of 1536-sample frames at 48 kHz
        assert!(packets.len() >= 62 && packets.len() <= 64, "{}", packets.len());
        assert!(packets.windows(2).all(|w| w[1].pts_us == w[0].pts_us + 32_000), "32 ms apart");
        assert!(packets.iter().all(|p| crate::is_ac3(&p.data) && crate::pack_ac3(&p.data).is_some()));
        // another track, or none
        let (mut d, _) = VideoDemuxer::open(Cursor::new(AUDIO_FIXTURE.to_vec()), DvHandling::Drop).unwrap();
        while d.next_access_unit().unwrap().is_some() {
            assert!(d.take_audio().is_empty(), "no track selected");
        }
        let (mut d, info) = VideoDemuxer::open(Cursor::new(AUDIO_FIXTURE.to_vec()), DvHandling::Drop).unwrap();
        d.select_audio(Some(info.audio[1].track));
        let mut e = Vec::new();
        while d.next_access_unit().unwrap().is_some() {
            e.extend(d.take_audio());
        }
        assert!(e.iter().all(|p| crate::eac3_blocks(&p.data) == Some(6)));
    }

    #[test]
    fn after_a_seek_the_audio_starts_with_the_video_keyframe() {
        let (mut d, info) = VideoDemuxer::open(Cursor::new(AUDIO_FIXTURE.to_vec()), DvHandling::Drop).unwrap();
        d.select_audio(Some(info.audio[0].track));
        let start = d.seek(1_100_000).unwrap().expect("a start keyframe");
        let mut packets = d.take_audio();
        while d.next_access_unit().unwrap().is_some() {
            packets.extend(d.take_audio());
        }
        packets.extend(d.take_audio());
        assert!(!packets.is_empty());
        assert!(packets.iter().all(|p| p.pts_us + 100_000 >= start), "nothing much older than the video start: {start} vs {}", packets[0].pts_us);
        assert!(packets.last().unwrap().pts_us > 1_900_000, "and up to the end");
    }

    fn keyframe_times(demuxer: &mut VideoDemuxer<Cursor<Vec<u8>>>) -> Vec<u64> {
        let mut times = Vec::new();
        while let Some(au) = demuxer.next_access_unit().unwrap() {
            if au.keyframe {
                times.push(au.pts_us);
            }
        }
        times
    }

    #[test]
    fn seek_starts_at_the_last_keyframe_at_or_before_the_target() {
        let (mut all, _) = VideoDemuxer::open(Cursor::new(fixture()), DvHandling::Drop).unwrap();
        let keyframes = keyframe_times(&mut all);
        assert!(keyframes.len() >= 4, "{keyframes:?}");
        let (mut d, _) = VideoDemuxer::open(Cursor::new(fixture()), DvHandling::Drop).unwrap();
        let target = keyframes[2] + 100_000;
        let start = d.seek(target).unwrap().expect("a start keyframe");
        assert_eq!(start, keyframes[2], "target {target}, keyframes {keyframes:?}");
        let first = d.next_access_unit().unwrap().unwrap();
        assert!(first.keyframe && first.pts_us == keyframes[2]);
        assert_eq!(&first.data[..7], &AUD);
        // everything after the start is still delivered, in order, to the end of the file
        let rest = keyframe_times(&mut d);
        assert_eq!(rest, keyframes[3..].to_vec());
    }

    #[test]
    fn seek_to_the_start_and_past_the_end() {
        let (mut d, _) = VideoDemuxer::open(Cursor::new(fixture()), DvHandling::Drop).unwrap();
        assert_eq!(d.seek(0).unwrap(), Some(0));
        let (mut d, _) = VideoDemuxer::open(Cursor::new(fixture()), DvHandling::Drop).unwrap();
        // past the end the last second plays: the start is the last keyframe before it
        let start = d.seek(60_000_000).unwrap().expect("a start keyframe");
        assert!(start > 0 && start < 2_200_000, "{start}");
        assert!(d.next_access_unit().unwrap().is_some());
    }

    #[test]
    fn frame_rates_snap_to_the_standard_ones() {
        assert_eq!(snap_fps(1_000_000_000, 41_708_333), (24000, 1001));
        assert_eq!(snap_fps(1_000_000_000, 41_666_667), (24, 1));
        assert_eq!(snap_fps(1_000_000_000, 16_683_333), (60000, 1001));
    }

    /// The NAL unit types of an Annex-B buffer.
    fn nal_types(data: &[u8]) -> Vec<u8> {
        let mut types = Vec::new();
        let mut i = 0;
        while i + 3 < data.len() {
            if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
                types.push((data[i + 3] >> 1) & 0x3f);
                i += 3;
            } else {
                i += 1;
            }
        }
        types
    }

    const SUBS_FIXTURE: &[u8] = include_bytes!("../tests/hdr10-audio-subs.mkv");

    #[test]
    fn the_subtitle_tracks_are_listed_with_codec_language_and_flags() {
        let (_, info) = VideoDemuxer::open(Cursor::new(SUBS_FIXTURE.to_vec()), DvHandling::Drop).unwrap();
        assert_eq!(info.subtitles.len(), 2);
        assert_eq!((info.subtitles[0].codec.as_str(), info.subtitles[0].language.as_deref(), info.subtitles[0].default), ("S_TEXT/UTF8", Some("eng"), false));
        assert_eq!((info.subtitles[1].codec.as_str(), info.subtitles[1].language.as_deref(), info.subtitles[1].default), ("S_TEXT/ASS", Some("ger"), true));
        assert!(info.subtitles.iter().all(|t| t.is_text()));
        assert!(!SubtitleInfo { track: 1, codec: "S_HDMV/PGS".into(), language: None, name: None, default: false, forced: false, hearing_impaired: false, encoded: false }.is_text());
        assert!(!SubtitleInfo { track: 1, codec: "S_TEXT/UTF8".into(), language: None, name: None, default: false, forced: false, hearing_impaired: false, encoded: true }.is_text(), "a compressed text track shows garbage");
    }

    fn read_all(demuxer: &mut VideoDemuxer<Cursor<Vec<u8>>>) -> Vec<SubtitleCue> {
        let mut cues = Vec::new();
        while demuxer.next_access_unit().unwrap().is_some() {
            cues.extend(demuxer.take_subtitles());
        }
        cues
    }

    #[test]
    fn the_lines_of_a_selected_subrip_track_come_with_their_times_and_without_markup() {
        let (mut demuxer, info) = VideoDemuxer::open(Cursor::new(SUBS_FIXTURE.to_vec()), DvHandling::Drop).unwrap();
        demuxer.select_subtitle(Some(info.subtitles[0].track));
        let cues = read_all(&mut demuxer);
        assert_eq!(cues.len(), 2, "{cues:?}");
        assert_eq!((cues[0].start_us, cues[0].end_us, cues[0].text.as_str()), (100_000, 900_000, "Hello there"));
        assert_eq!((cues[1].start_us, cues[1].text.as_str()), (1_000_000, "Second\nline"));
    }

    #[test]
    fn an_ass_line_loses_its_fields_override_tags_and_keeps_its_commas() {
        let (mut demuxer, info) = VideoDemuxer::open(Cursor::new(SUBS_FIXTURE.to_vec()), DvHandling::Drop).unwrap();
        demuxer.select_subtitle(Some(info.subtitles[1].track));
        let cues = read_all(&mut demuxer);
        assert_eq!(cues.len(), 1, "{cues:?}");
        assert_eq!((cues[0].start_us, cues[0].end_us, cues[0].text.as_str()), (200_000, 900_000, "Hallo\nzusammen, mit, Komma"));
    }

    #[test]
    fn nothing_is_collected_without_a_selection() {
        let (mut demuxer, _) = VideoDemuxer::open(Cursor::new(SUBS_FIXTURE.to_vec()), DvHandling::Drop).unwrap();
        assert!(read_all(&mut demuxer).is_empty());
    }

    #[test]
    fn cue_text_handles_the_markup_of_each_codec() {
        assert_eq!(cue_text("S_TEXT/UTF8", b"<b>Bold</b> and <font color=\"red\">red</font>").as_deref(), Some("Bold and red"));
        assert_eq!(cue_text("S_TEXT/UTF8", b"a < b").as_deref(), Some("a < b"), "a lone angle bracket is text");
        assert_eq!(cue_text("S_TEXT/ASS", b"12,0,Default,,0,0,0,,{\\i1}Italic{\\i0}\\Nnext\\hline").as_deref(), Some("Italic\nnext line"));
        assert_eq!(cue_text("S_TEXT/ASS", b"not an ass line"), None);
        assert_eq!(cue_text("S_TEXT/UTF8", b"  \r\n "), None);
    }
}

#[cfg(test)]
mod real_file {
    use super::*;

    /// Seeks in a real file: LUMON_TEST_MKV=/path/to/file.mkv cargo test -p aml real_file -- --ignored --nocapture
    #[test]
    #[ignore]
    fn seek_in_a_real_file() {
        let Some(path) = std::env::var_os("LUMON_TEST_MKV") else { return };
        let (mut d, info) = VideoDemuxer::open(std::fs::File::open(&path).unwrap(), DvHandling::Drop).unwrap();
        println!("duration {} us, {}x{}", info.duration_us, info.width, info.height);
        for target in [0u64, 10_000_000, 60_000_000, 90_000_000] {
            let (mut d, _) = VideoDemuxer::open(std::fs::File::open(&path).unwrap(), DvHandling::Drop).unwrap();
            let start = d.seek(target);
            println!("seek {target}: {start:?}");
        }
        let _ = d.next_access_unit();
    }
}
