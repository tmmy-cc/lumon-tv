//! Pure-Rust Ogg container demuxer (`OggS` page parser with granule-position seeking).
//!
//! Recognizes OGM/Ogg video streams (VP9, AV1, MPEG-4, H.264, HEVC, VC-1) via BOS header
//! and reassembles laced packets across pages.

use crate::codec_frame;
use crate::demux::{AccessUnit, AudioInfo, AudioPacket, Codec, DvHandling, SubtitleCue, Transfer, VideoInfo};
use crate::Result;
use std::collections::VecDeque;
use std::io::{Read, Seek, SeekFrom};

pub fn detect(probe: &[u8]) -> bool {
    probe.len() >= 4 && &probe[0..4] == b"OggS"
}

pub struct OggDemuxer<R: Read + Seek> {
    reader: R,
    file_len: u64,
    serial: u32,
    codec: Codec,
    fps_num: u32,
    fps_den: u32,
    duration_us: u64,
    frame_idx: u64,
    cur_pkt: Vec<u8>,
    audio_serial: Option<u32>,
    audio_rate: u32,
    audio_skip_headers: u8,
    audio_cur_pkt: Vec<u8>,
    audio_out: VecDeque<AudioPacket>,
    audio_streams: Vec<(u32, u32, u8)>, // (serial, sample_rate, header_packets_to_skip)
    pending: VecDeque<AccessUnit>,
}

impl<R: Read + Seek> OggDemuxer<R> {
    pub fn open(mut reader: R, _dv: DvHandling) -> Result<(OggDemuxer<R>, VideoInfo)> {
        let file_len = reader.seek(SeekFrom::End(0)).map_err(|e| format!("seek error: {e}"))?;
        reader.seek(SeekFrom::Start(0)).map_err(|e| format!("seek error: {e}"))?;

        let mut video: Option<(u32, Codec, u32, u32, u32, u32)> = None;
        let mut audio_tracks: Vec<AudioInfo> = Vec::new();
        let mut audio_streams: Vec<(u32, u32, u8)> = Vec::new();
        let mut vorbis_headers: std::collections::HashMap<u32, Vec<Vec<u8>>> = std::collections::HashMap::new();

        for _ in 0..32 {
            let Some(page) = read_ogg_page(&mut reader)? else { break };
            if (page.header_type & 0x02) != 0 {
                if video.is_none() {
                    if let Some((codec, w, h, fn_, fd)) = parse_ogg_video_bos(&page.payload) {
                        video = Some((page.serial, codec, w, h, fn_, fd));
                        continue;
                    }
                }
                if let Some((codec_id, ch, sr, skip, extra)) = parse_ogg_audio_bos(&page.payload) {
                    if codec_id == "A_VORBIS" {
                        vorbis_headers.insert(page.serial, vec![page.payload.clone()]);
                    }
                    audio_streams.push((page.serial, sr, skip));
                    audio_tracks.push(AudioInfo {
                        track: page.serial as u64,
                        codec: codec_id.to_string(),
                        channels: ch,
                        sample_rate: sr,
                        language: None,
                        name: None,
                        default: audio_tracks.is_empty(),
                        dts_ext: Default::default(), codec_private: extra,
                    });
                }
            } else if let Some(hdrs) = vorbis_headers.get_mut(&page.serial) {
                if hdrs.len() < 3 {
                    let mut off = 0usize;
                    let mut pkt = Vec::new();
                    for &seg in &page.segments {
                        let end = (off + seg as usize).min(page.payload.len());
                        pkt.extend_from_slice(&page.payload[off..end]);
                        off = end;
                        if seg < 255 {
                            if !pkt.is_empty() && hdrs.len() < 3 {
                                hdrs.push(std::mem::take(&mut pkt));
                            }
                        }
                    }
                }
            }
        }
        // Pack collected Vorbis ident + setup headers into codec_private for Symphonia.
        for track in &mut audio_tracks {
            if track.codec == "A_VORBIS" {
                if let Some(hdrs) = vorbis_headers.get(&(track.track as u32)) {
                    if hdrs.len() >= 3 {
                        let mut extra = Vec::with_capacity(hdrs[0].len() + hdrs[2].len());
                        extra.extend_from_slice(&hdrs[0]);
                        extra.extend_from_slice(&hdrs[2]);
                        track.codec_private = extra;
                    }
                }
            }
        }
        let (serial, codec, width, height, fps_num, fps_den) = video.ok_or("Ogg file has no supported hardware video stream")?;

        // Estimate duration from last page granule position
        let tail_off = file_len.saturating_sub(65536);
        reader.seek(SeekFrom::Start(tail_off)).map_err(|e| format!("seek error: {e}"))?;
        let mut last_granule = 0u64;
        while let Ok(Some(page)) = read_ogg_page(&mut reader) {
            if page.serial == serial && page.granule != u64::MAX {
                last_granule = page.granule;
            }
        }
        let duration_us = if fps_num > 0 { last_granule * 1_000_000 * fps_den as u64 / fps_num as u64 } else { 0 };

        reader.seek(SeekFrom::Start(0)).map_err(|e| format!("seek error: {e}"))?;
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
            OggDemuxer {
                reader,
                file_len,
                serial,
                codec,
                fps_num,
                fps_den,
                duration_us,
                frame_idx: 0,
                cur_pkt: Vec::new(),
                audio_serial: None,
                audio_rate: 48_000,
                audio_skip_headers: 0,
                audio_cur_pkt: Vec::new(),
                audio_out: VecDeque::new(),
                audio_streams,
                pending: VecDeque::new(),
            },
            info,
        ))
    }

    pub fn select_audio(&mut self, track: Option<u64>) {
        self.audio_out.clear();
        self.audio_cur_pkt.clear();
        if let Some(id) = track {
            if let Some(&(s, sr, skip)) = self.audio_streams.iter().find(|(s, _, _)| *s as u64 == id) {
                self.audio_serial = Some(s);
                self.audio_rate = sr.max(1);
                self.audio_skip_headers = skip;
                return;
            }
        }
        self.audio_serial = None;
    }

    pub fn select_subtitle(&mut self, _track: Option<u64>) {}
    pub fn subtitle_track(&self) -> Option<u64> { None }
    pub fn take_audio(&mut self) -> Vec<AudioPacket> { self.audio_out.drain(..).collect() }
    pub fn take_subtitles(&mut self) -> Vec<SubtitleCue> { Vec::new() }

    pub fn seek(&mut self, target_us: u64) -> Result<Option<u64>> {
        self.pending.clear();
        self.cur_pkt.clear();
        self.audio_cur_pkt.clear();
        self.audio_out.clear();
        let off = if self.duration_us > 0 && target_us > 0 {
            let frac = (target_us as f64 / self.duration_us as f64).clamp(0.0, 0.99);
            (self.file_len as f64 * frac) as u64
        } else {
            0
        };
        self.reader.seek(SeekFrom::Start(off)).map_err(|e| format!("seek error: {e}"))?;
        if off > 0 {
            self.audio_skip_headers = 0;
        }
        self.frame_idx = if self.fps_den > 0 { target_us * self.fps_num as u64 / (1_000_000 * self.fps_den as u64) } else { 0 };
        Ok(Some(target_us))
    }

    pub fn next_access_unit(&mut self) -> Result<Option<AccessUnit>> {
        if let Some(au) = self.pending.pop_front() {
            return Ok(Some(au));
        }
        while let Some(page) = read_ogg_page(&mut self.reader)? {
            if (page.header_type & 0x02) != 0 {
                continue;
            }
            if Some(page.serial) == self.audio_serial {
                let page_pts_us = if page.granule != u64::MAX {
                    page.granule.saturating_mul(1_000_000) / self.audio_rate as u64
                } else {
                    0
                };
                let mut off = 0usize;
                for &seg in &page.segments {
                    let end = (off + seg as usize).min(page.payload.len());
                    self.audio_cur_pkt.extend_from_slice(&page.payload[off..end]);
                    off = end;
                    if seg < 255 {
                        let raw = std::mem::take(&mut self.audio_cur_pkt);
                        if self.audio_skip_headers > 0 {
                            self.audio_skip_headers -= 1;
                        } else if !raw.is_empty() {
                            self.audio_out.push_back(AudioPacket { pts_us: page_pts_us, data: raw });
                        }
                    }
                }
                continue;
            }
            if page.serial != self.serial {
                continue;
            }
            let mut off = 0usize;
            for &seg in &page.segments {
                let end = (off + seg as usize).min(page.payload.len());
                self.cur_pkt.extend_from_slice(&page.payload[off..end]);
                off = end;
                if seg < 255 {
                    let raw = std::mem::take(&mut self.cur_pkt);
                    if !raw.is_empty() {
                        let pts_us = if self.fps_num > 0 { self.frame_idx * 1_000_000 * self.fps_den as u64 / self.fps_num as u64 } else { 0 };
                        self.frame_idx += 1;
                        let data = match self.codec {
                            Codec::Vp9 => codec_frame::vp9_frame_aml(&raw),
                            Codec::Av1 => codec_frame::av1_frame_aml(&raw),
                            _ => raw,
                        };
                        self.pending.push_back(AccessUnit { pts_us, keyframe: self.frame_idx == 1, dv_rpu: false, dv_el: false, data });
                    }
                }
            }
            if let Some(au) = self.pending.pop_front() {
                return Ok(Some(au));
            }
        }
        Ok(None)
    }
}

struct OggPage {
    header_type: u8,
    granule: u64,
    serial: u32,
    segments: Vec<u8>,
    payload: Vec<u8>,
}

fn read_ogg_page<R: Read>(reader: &mut R) -> Result<Option<OggPage>> {
    // Sync to "OggS"
    let mut win = [0u8; 4];
    match reader.read_exact(&mut win) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(format!("read error: {e}")),
    }
    while &win != b"OggS" {
        win.rotate_left(1);
        match reader.read_exact(&mut win[3..4]) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(e) => return Err(format!("read error: {e}")),
        }
    }
    let mut rest = [0u8; 23];
    if reader.read_exact(&mut rest).is_err() {
        return Ok(None);
    }
    let header_type = rest[1];
    let granule = u64::from_le_bytes(rest[2..10].try_into().unwrap());
    let serial = u32::from_le_bytes(rest[10..14].try_into().unwrap());
    let nsegs = rest[22] as usize;
    let mut segments = vec![0u8; nsegs];
    if reader.read_exact(&mut segments).is_err() {
        return Ok(None);
    }
    let total: usize = segments.iter().map(|&s| s as usize).sum();
    let mut payload = vec![0u8; total];
    if reader.read_exact(&mut payload).is_err() {
        return Ok(None);
    }
    Ok(Some(OggPage { header_type, granule, serial, segments, payload }))
}

fn parse_ogg_video_bos(payload: &[u8]) -> Option<(Codec, u32, u32, u32, u32)> {
    // OGM video header: [0x01, 'v','i','d','e','o',0,0,0, fourcc(4), size(4), time_unit(8), ..., width(4), height(4)]
    if payload.len() >= 52 && payload[0] == 0x01 && &payload[1..6] == b"video" {
        let fourcc = [payload[9], payload[10], payload[11], payload[12]];
        let codec = Codec::from_fourcc(fourcc)?;
        let time_unit = u64::from_le_bytes(payload[17..25].try_into().unwrap()).max(1);
        let fps_num = (10_000_000u64 / time_unit).max(1) as u32;
        let width = u32::from_le_bytes(payload[44..48].try_into().unwrap());
        let height = u32::from_le_bytes(payload[48..52].try_into().unwrap());
        return Some((codec, width, height, fps_num, 1));
    }
    None
}

/// Parses an Ogg audio BOS header (`\x01vorbis`, `OpusHead`, or `\x7fFLAC`).
/// Returns `(codec_id, channels, sample_rate, extra_header_packets_to_skip, codec_private)`.
fn parse_ogg_audio_bos(payload: &[u8]) -> Option<(&'static str, u32, u32, u8, Vec<u8>)> {
    if payload.len() >= 16 && &payload[0..7] == b"\x01vorbis" {
        let ch = payload[11] as u32;
        let sr = u32::from_le_bytes(payload[12..16].try_into().ok()?);
        return Some(("A_VORBIS", ch.max(1), sr.max(1), 2, Vec::new()));
    }
    if payload.len() >= 19 && &payload[0..8] == b"OpusHead" {
        let ch = payload[9] as u32;
        return Some(("A_OPUS", ch.max(1), 48_000, 1, payload.to_vec()));
    }
    if payload.len() >= 51 && &payload[0..5] == b"\x7fFLAC" && &payload[9..13] == b"fLaC" {
        let si = &payload[17..51];
        let packed = u64::from_be_bytes(si[10..18].try_into().ok()?);
        let sr = ((packed >> 44) & 0xFFFFF) as u32;
        let ch = (((packed >> 41) & 0x07) + 1) as u32;
        return Some(("A_FLAC", ch, sr.max(1), 0, si.to_vec()));
    }
    None
}
