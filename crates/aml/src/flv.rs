//! Pure-Rust FLV (classic + Enhanced FLV) demuxer.
//!
//! Supports H.264 (AVC), Enhanced FLV HEVC (`hvc1`), AV1 (`av01`) and VP9 (`vp09`),
//! plus AAC and MP3 audio, with keyframe seeking.

use crate::codec_frame;
use crate::demux::{h264_annex_b, parse_avcc, parse_hvcc, to_annex_b, AccessUnit, AudioInfo, AudioPacket, Codec, DvHandling, SubtitleCue, Transfer, VideoInfo};
use crate::Result;
use std::collections::VecDeque;
use std::io::{Read, Seek, SeekFrom};

pub fn detect(probe: &[u8]) -> bool {
    probe.len() >= 9 && &probe[0..3] == b"FLV" && probe[3] == 1
}

#[derive(Clone, Copy)]
struct FlvTag {
    kind: u8,
    pts_us: u64,
    offset: u64,
    size: u32,
    keyframe: bool,
}

pub struct FlvDemuxer<R: Read + Seek> {
    reader: R,
    codec: Codec,
    dv: DvHandling,
    nal_length_size: usize,
    parameter_sets: Vec<u8>,
    tags: Vec<FlvTag>,
    cursor: usize,
    audio_enabled: bool,
    audio_out: VecDeque<AudioPacket>,
}

impl<R: Read + Seek> FlvDemuxer<R> {
    pub fn open(mut reader: R, dv: DvHandling) -> Result<(FlvDemuxer<R>, VideoInfo)> {
        let file_len = reader.seek(SeekFrom::End(0)).map_err(|e| format!("seek error: {e}"))?;
        reader.seek(SeekFrom::Start(0)).map_err(|e| format!("seek error: {e}"))?;
        let mut hdr = [0u8; 9];
        reader.read_exact(&mut hdr).map_err(|e| format!("read error: {e}"))?;
        if !detect(&hdr) {
            return Err("not an FLV file".into());
        }
        let data_offset = u32::from_be_bytes([hdr[5], hdr[6], hdr[7], hdr[8]]) as u64;

        let mut codec: Option<Codec> = None;
        let mut nal_length_size = 4usize;
        let mut parameter_sets = Vec::new();
        let mut audio_codec: Option<String> = None;
        let mut tags = Vec::new();

        let mut pos = data_offset + 4; // skip PreviousTagSize0
        while pos + 11 <= file_len {
            reader.seek(SeekFrom::Start(pos)).map_err(|e| format!("seek error: {e}"))?;
            let mut th = [0u8; 11];
            if reader.read_exact(&mut th).is_err() {
                break;
            }
            let kind = th[0] & 0x1f;
            let size = ((th[1] as u32) << 16) | ((th[2] as u32) << 8) | th[3] as u32;
            let ts_ms = ((th[7] as u64) << 24) | ((th[4] as u64) << 16) | ((th[5] as u64) << 8) | th[6] as u64;
            let payload_off = pos + 11;
            let next_pos = payload_off + size as u64 + 4;
            if payload_off + size as u64 > file_len {
                break;
            }

            if kind == 9 && size >= 5 {
                let mut vh = [0u8; 5];
                reader.read_exact(&mut vh).map_err(|e| format!("read error: {e}"))?;
                let is_ex = (vh[0] & 0x80) != 0;
                let frame_type = (vh[0] >> 4) & 0x07;
                let keyframe = frame_type == 1;
                if is_ex {
                    let pkt_type = vh[0] & 0x0f;
                    let fourcc = [vh[1], vh[2], vh[3], vh[4]];
                    let c = match &fourcc {
                        b"hvc1" => Some(Codec::Hevc),
                        b"av01" => Some(Codec::Av1),
                        b"vp09" => Some(Codec::Vp9),
                        _ => None,
                    };
                    if let Some(c) = c {
                        codec = Some(c);
                        if pkt_type == 0 {
                            // SequenceStart
                            let mut cfg = vec![0u8; size as usize - 5];
                            reader.read_exact(&mut cfg).map_err(|e| format!("read error: {e}"))?;
                            if c == Codec::Hevc {
                                if let Ok((n, p)) = parse_hvcc(&cfg) {
                                    nal_length_size = n;
                                    parameter_sets = p;
                                }
                            }
                        } else if pkt_type == 1 || pkt_type == 3 {
                            // CodedFrames (1 has 3-byte SI24 cts; 3 CodedFramesX has none)
                            let hdr_len = if pkt_type == 1 { 8 } else { 5 };
                            if size as usize > hdr_len {
                                tags.push(FlvTag { kind: 9, pts_us: ts_ms * 1000, offset: payload_off + hdr_len as u64, size: size - hdr_len as u32, keyframe });
                            }
                        }
                    }
                } else {
                    let cid = vh[0] & 0x0f;
                    if cid == 7 {
                        codec = Some(Codec::H264);
                        let avc_pkt_type = vh[1];
                        if avc_pkt_type == 0 {
                            let mut cfg = vec![0u8; size as usize - 5];
                            reader.read_exact(&mut cfg).map_err(|e| format!("read error: {e}"))?;
                            if let Ok((n, p)) = parse_avcc(&cfg) {
                                nal_length_size = n;
                                parameter_sets = p;
                            }
                        } else if avc_pkt_type == 1 && size > 5 {
                            let cts = i32::from_be_bytes([if vh[2] & 0x80 != 0 { 0xff } else { 0 }, vh[2], vh[3], vh[4]]) as i64;
                            let pts_ms = (ts_ms as i64 + cts).max(0) as u64;
                            tags.push(FlvTag { kind: 9, pts_us: pts_ms * 1000, offset: payload_off + 5, size: size - 5, keyframe });
                        }
                    }
                }
            } else if kind == 8 && size >= 2 {
                let mut ah = [0u8; 2];
                reader.read_exact(&mut ah).map_err(|e| format!("read error: {e}"))?;
                let fmt = ah[0] >> 4;
                if fmt == 10 {
                    audio_codec = Some("A_AAC".to_string());
                    if ah[1] == 1 && size > 2 {
                        tags.push(FlvTag { kind: 8, pts_us: ts_ms * 1000, offset: payload_off + 2, size: size - 2, keyframe: false });
                    }
                } else if fmt == 2 {
                    audio_codec = Some("A_MPEG/L3".to_string());
                    tags.push(FlvTag { kind: 8, pts_us: ts_ms * 1000, offset: payload_off + 1, size: size - 1, keyframe: false });
                }
            }
            pos = next_pos;
        }

        let codec = codec.ok_or("FLV has no supported video stream")?;
        let duration_us = tags.iter().rev().find(|t| t.kind == 9).map(|t| t.pts_us).unwrap_or(0);
        let audio = audio_codec
            .map(|c| vec![AudioInfo { track: 1, codec: c, channels: 2, sample_rate: 48_000, language: None, name: None, default: true, dts_ext: Default::default(), codec_private: Vec::new() }])
            .unwrap_or_default();

        let info = VideoInfo {
            width: 1920,
            height: 1080,
            fps_num: 30,
            fps_den: 1,
            duration_us,
            transfer: Transfer::Sdr,
            codec,
            aspect: 16.0 / 9.0,
            bit_depth: 8,
            chroma: "4:2:0",
            primaries: None,
            audio,
            subtitles: Vec::new(),
        };
        Ok((
            FlvDemuxer {
                reader,
                codec,
                dv,
                nal_length_size,
                parameter_sets,
                tags,
                cursor: 0,
                audio_enabled: false,
                audio_out: VecDeque::new(),
            },
            info,
        ))
    }

    pub fn select_audio(&mut self, track: Option<u64>) {
        self.audio_enabled = track.is_some();
        self.audio_out.clear();
    }

    pub fn select_subtitle(&mut self, _track: Option<u64>) {}
    pub fn subtitle_track(&self) -> Option<u64> { None }
    pub fn take_audio(&mut self) -> Vec<AudioPacket> { self.audio_out.drain(..).collect() }
    pub fn take_subtitles(&mut self) -> Vec<SubtitleCue> { Vec::new() }

    pub fn seek(&mut self, target_us: u64) -> Result<Option<u64>> {
        self.audio_out.clear();
        let mut best: Option<(usize, u64)> = None;
        for (i, t) in self.tags.iter().enumerate() {
            if t.kind == 9 && t.keyframe {
                if t.pts_us <= target_us {
                    best = Some((i, t.pts_us));
                } else {
                    if best.is_none() {
                        best = Some((i, t.pts_us));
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
            Ok(self.tags.first().map(|t| t.pts_us))
        }
    }

    pub fn next_access_unit(&mut self) -> Result<Option<AccessUnit>> {
        while self.cursor < self.tags.len() {
            let tag = self.tags[self.cursor];
            self.cursor += 1;
            if tag.kind == 8 {
                if self.audio_enabled {
                    let mut data = vec![0u8; tag.size as usize];
                    self.reader.seek(SeekFrom::Start(tag.offset)).map_err(|e| format!("seek error: {e}"))?;
                    self.reader.read_exact(&mut data).map_err(|e| format!("read error: {e}"))?;
                    self.audio_out.push_back(AudioPacket { pts_us: tag.pts_us, data });
                }
                continue;
            }
            let mut raw = vec![0u8; tag.size as usize];
            self.reader.seek(SeekFrom::Start(tag.offset)).map_err(|e| format!("seek error: {e}"))?;
            self.reader.read_exact(&mut raw).map_err(|e| format!("read error: {e}"))?;
            let (data, kf, rpu, el) = match self.codec {
                Codec::Hevc => to_annex_b(&raw, self.nal_length_size, &self.parameter_sets, self.dv)?,
                Codec::H264 => (h264_annex_b(&raw, self.nal_length_size, &self.parameter_sets)?, tag.keyframe, false, false),
                Codec::Vp9 => (codec_frame::vp9_frame_aml(&raw), tag.keyframe, false, false),
                Codec::Av1 => (codec_frame::av1_frame_aml(&raw), tag.keyframe, false, false),
                _ => (raw, tag.keyframe, false, false),
            };
            return Ok(Some(AccessUnit { pts_us: tag.pts_us, keyframe: kf, dv_rpu: rpu, dv_el: el, data }));
        }
        Ok(None)
    }
}
