//! Pure-Rust RIFF AVI demuxer supporting MPEG-4 (Xvid/DivX), H.264, HEVC, MPEG-2, VC-1 and MJPEG.
//!
//! Parses `hdrl` (`avih`, `strh`, `strf`), `movi`, and `idx1` (falling back to a `movi` scan
//! when `idx1` is absent), with instant keyframe seeking.

use crate::codec_frame;
use crate::demux::{AccessUnit, AudioInfo, AudioPacket, Codec, DvHandling, SubtitleCue, Transfer, VideoInfo};
use crate::Result;
use std::collections::VecDeque;
use std::io::{Read, Seek, SeekFrom};

pub fn detect(probe: &[u8]) -> bool {
    probe.len() >= 12 && &probe[0..4] == b"RIFF" && &probe[8..12] == b"AVI "
}

#[derive(Clone, Copy)]
struct AviEntry {
    stream: u8,
    offset: u64,
    size: u32,
    keyframe: bool,
    pts_us: u64,
}

pub struct AviDemuxer<R: Read + Seek> {
    reader: R,
    codec: Codec,
    width: u32,
    height: u32,
    extradata: Vec<u8>,
    video_stream: u8,
    audio_stream: Option<u8>,
    entries: Vec<AviEntry>,
    cursor: usize,
    audio_out: VecDeque<AudioPacket>,
}

impl<R: Read + Seek> AviDemuxer<R> {
    pub fn open(mut reader: R, _dv: DvHandling) -> Result<(AviDemuxer<R>, VideoInfo)> {
        let file_len = reader.seek(SeekFrom::End(0)).map_err(|e| format!("seek error: {e}"))?;
        reader.seek(SeekFrom::Start(0)).map_err(|e| format!("seek error: {e}"))?;
        let mut hdr = [0u8; 12];
        reader.read_exact(&mut hdr).map_err(|e| format!("read error: {e}"))?;
        if !detect(&hdr) {
            return Err("not an AVI file".into());
        }

        let mut video_stream: Option<u8> = None;
        let mut codec: Option<Codec> = None;
        let mut width = 0u32;
        let mut height = 0u32;
        let mut fps_num = 24000u32;
        let mut fps_den = 1001u32;
        let mut extradata = Vec::new();
        let mut audio_tracks: Vec<AudioInfo> = Vec::new();
        let mut stream_idx = 0u8;
        let mut movi_data_start = 0u64;
        let mut movi_end = 0u64;
        let mut idx1_raw: Vec<(u8, bool, u32, u32)> = Vec::new();

        let mut pos = 12u64;
        while pos + 8 <= file_len {
            reader.seek(SeekFrom::Start(pos)).map_err(|e| format!("seek error: {e}"))?;
            let mut ch = [0u8; 8];
            if reader.read_exact(&mut ch).is_err() {
                break;
            }
            let fourcc = [ch[0], ch[1], ch[2], ch[3]];
            let size = u32::from_le_bytes([ch[4], ch[5], ch[6], ch[7]]) as u64;
            let data_pos = pos + 8;
            let next_pos = (data_pos + size + (size & 1)).min(file_len);

            if &fourcc == b"LIST" && size >= 4 {
                let mut ltype = [0u8; 4];
                reader.read_exact(&mut ltype).map_err(|e| format!("read error: {e}"))?;
                if &ltype == b"hdrl" {
                    let mut buf = vec![0u8; (size as usize).saturating_sub(4).min(2 * 1024 * 1024)];
                    reader.read_exact(&mut buf).map_err(|e| format!("read error: {e}"))?;
                    parse_hdrl(&buf, &mut stream_idx, &mut video_stream, &mut codec, &mut width, &mut height, &mut fps_num, &mut fps_den, &mut extradata, &mut audio_tracks);
                } else if &ltype == b"movi" {
                    movi_data_start = data_pos + 4;
                    movi_end = data_pos + size;
                }
            } else if &fourcc == b"idx1" {
                let mut buf = vec![0u8; (size as usize).min(32 * 1024 * 1024)];
                reader.read_exact(&mut buf).map_err(|e| format!("read error: {e}"))?;
                for chunk in buf.chunks_exact(16) {
                    if let Some(sid) = parse_stream_id([chunk[0], chunk[1]]) {
                        let flags = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
                        let off = u32::from_le_bytes([chunk[8], chunk[9], chunk[10], chunk[11]]);
                        let sz = u32::from_le_bytes([chunk[12], chunk[13], chunk[14], chunk[15]]);
                        idx1_raw.push((sid, (flags & 0x10) != 0, off, sz));
                    }
                }
            }
            pos = next_pos;
        }

        let vstream = video_stream.ok_or("AVI has no supported video stream")?;
        let codec = codec.ok_or("AVI video codec unsupported")?;
        let frame_us = if fps_num > 0 { 1_000_000u64 * fps_den as u64 / fps_num as u64 } else { 41_708 };

        let mut entries = Vec::new();
        if !idx1_raw.is_empty() && movi_data_start > 0 {
            // idx1 offsets are either relative to `movi` fourcc (movi_data_start - 4) or absolute
            let base = if idx1_raw[0].2 as u64 + 8 < movi_data_start { movi_data_start - 4 } else { 0 };
            let mut vframe = 0u64;
            for (sid, kf, off, sz) in idx1_raw {
                let data_off = base + off as u64 + 8;
                if data_off + sz as u64 > file_len {
                    continue;
                }
                let pts_us = vframe * frame_us;
                if sid == vstream {
                    vframe += 1;
                }
                entries.push(AviEntry { stream: sid, offset: data_off, size: sz, keyframe: kf, pts_us });
            }
        } else if movi_data_start > 0 {
            // Fallback: scan `movi` linearly
            let mut p = movi_data_start;
            let mut vframe = 0u64;
            while p + 8 <= movi_end {
                reader.seek(SeekFrom::Start(p)).map_err(|e| format!("seek error: {e}"))?;
                let mut ch = [0u8; 8];
                if reader.read_exact(&mut ch).is_err() {
                    break;
                }
                let sz = u32::from_le_bytes([ch[4], ch[5], ch[6], ch[7]]);
                if &ch[0..4] == b"LIST" {
                    p += 12;
                    continue;
                }
                if let Some(sid) = parse_stream_id([ch[0], ch[1]]) {
                    let pts_us = vframe * frame_us;
                    let kf = vframe == 0;
                    if sid == vstream {
                        vframe += 1;
                    }
                    entries.push(AviEntry { stream: sid, offset: p + 8, size: sz, keyframe: kf, pts_us });
                }
                p += 8 + sz as u64 + (sz as u64 & 1);
            }
        }

        let duration_us = entries.iter().rev().find(|e| e.stream == vstream).map(|e| e.pts_us + frame_us).unwrap_or(0);
        let info = VideoInfo {
            width,
            height,
            fps_num,
            fps_den,
            duration_us,
            transfer: Transfer::Sdr,
            codec,
            aspect: width as f64 / height.max(1) as f64,
            bit_depth: 8,
            chroma: "4:2:0",
            primaries: None,
            audio: audio_tracks,
            subtitles: Vec::new(),
        };
        Ok((
            AviDemuxer {
                reader,
                codec,
                width,
                height,
                extradata,
                video_stream: vstream,
                audio_stream: None,
                entries,
                cursor: 0,
                audio_out: VecDeque::new(),
            },
            info,
        ))
    }

    pub fn select_audio(&mut self, track: Option<u64>) {
        self.audio_stream = track.map(|t| t as u8);
        self.audio_out.clear();
    }

    pub fn select_subtitle(&mut self, _track: Option<u64>) {}
    pub fn subtitle_track(&self) -> Option<u64> { None }
    pub fn take_audio(&mut self) -> Vec<AudioPacket> { self.audio_out.drain(..).collect() }
    pub fn take_subtitles(&mut self) -> Vec<SubtitleCue> { Vec::new() }

    pub fn seek(&mut self, target_us: u64) -> Result<Option<u64>> {
        self.audio_out.clear();
        let mut best: Option<(usize, u64)> = None;
        for (i, e) in self.entries.iter().enumerate() {
            if e.stream == self.video_stream && e.keyframe {
                if e.pts_us <= target_us {
                    best = Some((i, e.pts_us));
                } else {
                    if best.is_none() {
                        best = Some((i, e.pts_us));
                    }
                    break;
                }
            }
        }
        if let Some((idx, pts)) = best {
            self.cursor = idx;
            Ok(Some(pts))
        } else {
            self.cursor = 0;
            Ok(self.entries.first().map(|e| e.pts_us))
        }
    }

    pub fn next_access_unit(&mut self) -> Result<Option<AccessUnit>> {
        while self.cursor < self.entries.len() {
            let e = self.entries[self.cursor];
            self.cursor += 1;
            if e.size == 0 {
                continue;
            }
            if Some(e.stream) == self.audio_stream {
                let mut data = vec![0u8; e.size as usize];
                self.reader.seek(SeekFrom::Start(e.offset)).map_err(|err| format!("seek error: {err}"))?;
                self.reader.read_exact(&mut data).map_err(|err| format!("read error: {err}"))?;
                self.audio_out.push_back(AudioPacket { pts_us: e.pts_us, data });
                continue;
            }
            if e.stream != self.video_stream {
                continue;
            }
            let mut raw = vec![0u8; e.size as usize];
            self.reader.seek(SeekFrom::Start(e.offset)).map_err(|err| format!("seek error: {err}"))?;
            self.reader.read_exact(&mut raw).map_err(|err| format!("read error: {err}"))?;
            let data = match self.codec {
                Codec::Mpeg4 => codec_frame::mpeg4_frame_aml(&raw, &self.extradata, e.keyframe),
                Codec::Vc1 => codec_frame::wvc1_frame_aml(&raw, &self.extradata, e.keyframe),
                Codec::Wmv3 => codec_frame::wmv3_frame_aml(&raw, &self.extradata, self.width, self.height, e.keyframe),
                Codec::Vp9 => codec_frame::vp9_frame_aml(&raw),
                Codec::Av1 => codec_frame::av1_frame_aml(&raw),
                _ => raw,
            };
            return Ok(Some(AccessUnit { pts_us: e.pts_us, keyframe: e.keyframe, dv_rpu: false, dv_el: false, data }));
        }
        Ok(None)
    }
}

fn parse_stream_id(id: [u8; 2]) -> Option<u8> {
    if id[0].is_ascii_digit() && id[1].is_ascii_digit() {
        Some((id[0] - b'0') * 10 + (id[1] - b'0'))
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn parse_hdrl(
    buf: &[u8],
    stream_idx: &mut u8,
    video_stream: &mut Option<u8>,
    codec: &mut Option<Codec>,
    width: &mut u32,
    height: &mut u32,
    fps_num: &mut u32,
    fps_den: &mut u32,
    extradata: &mut Vec<u8>,
    audio_tracks: &mut Vec<AudioInfo>,
) {
    let mut i = 0;
    while i + 8 <= buf.len() {
        let tag = &buf[i..i + 4];
        let sz = u32::from_le_bytes([buf[i + 4], buf[i + 5], buf[i + 6], buf[i + 7]]) as usize;
        let payload = buf.get(i + 8..(i + 8 + sz).min(buf.len())).unwrap_or(&[]);
        i += 8 + sz + (sz & 1);
        if tag == b"LIST" && payload.len() >= 4 && &payload[0..4] == b"strl" {
            parse_strl(&payload[4..], *stream_idx, video_stream, codec, width, height, fps_num, fps_den, extradata, audio_tracks);
            *stream_idx = stream_idx.saturating_add(1);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn parse_strl(
    buf: &[u8],
    sid: u8,
    video_stream: &mut Option<u8>,
    codec: &mut Option<Codec>,
    width: &mut u32,
    height: &mut u32,
    fps_num: &mut u32,
    fps_den: &mut u32,
    extradata: &mut Vec<u8>,
    audio_tracks: &mut Vec<AudioInfo>,
) {
    let mut is_video = false;
    let mut is_audio = false;
    let mut handler = [0u8; 4];
    let mut scale = 1u32;
    let mut rate = 24u32;
    let mut i = 0;
    while i + 8 <= buf.len() {
        let tag = &buf[i..i + 4];
        let sz = u32::from_le_bytes([buf[i + 4], buf[i + 5], buf[i + 6], buf[i + 7]]) as usize;
        let payload = buf.get(i + 8..(i + 8 + sz).min(buf.len())).unwrap_or(&[]);
        i += 8 + sz + (sz & 1);
        if tag == b"strh" && payload.len() >= 28 {
            is_video = &payload[0..4] == b"vids";
            is_audio = &payload[0..4] == b"auds";
            handler.copy_from_slice(&payload[4..8]);
            scale = u32::from_le_bytes([payload[20], payload[21], payload[22], payload[23]]).max(1);
            rate = u32::from_le_bytes([payload[24], payload[25], payload[26], payload[27]]).max(1);
        } else if tag == b"strf" {
            if is_video && video_stream.is_none() && payload.len() >= 40 {
                let comp = [payload[16], payload[17], payload[18], payload[19]];
                if let Some(c) = Codec::from_fourcc(comp).or_else(|| Codec::from_fourcc(handler)) {
                    *video_stream = Some(sid);
                    *codec = Some(c);
                    *width = u32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]);
                    *height = i32::from_le_bytes([payload[8], payload[9], payload[10], payload[11]]).unsigned_abs();
                    *fps_num = rate;
                    *fps_den = scale;
                    if payload.len() > 40 {
                        *extradata = payload[40..].to_vec();
                    }
                }
            } else if is_audio && payload.len() >= 16 {
                let fmt_tag = u16::from_le_bytes([payload[0], payload[1]]);
                let channels = u16::from_le_bytes([payload[2], payload[3]]) as u32;
                let sample_rate = u32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]);
                let codec_id = match fmt_tag {
                    0x2000 => "A_AC3",
                    0x2001 => "A_DTS",
                    0x0055 => "A_MPEG/L3",
                    0x0050 => "A_MPEG/L2",
                    0x00ff => "A_AAC",
                    0x0001 => "A_PCM/INT/LIT",
                    _ => "A_UNKNOWN",
                };
                audio_tracks.push(AudioInfo {
                    track: sid as u64,
                    codec: codec_id.to_string(),
                    channels,
                    sample_rate,
                    language: None,
                    name: None,
                    default: audio_tracks.is_empty(),
                    dts_ext: Default::default(), codec_private: Vec::new(),
                });
            }
        }
    }
}
