//! Pure-Rust MPEG-PS / DVD VOB demuxer.
//!
//! Reads MPEG Program Stream packs (`00 00 01 BA`) and PES packets (`00 00 01 E0..EF` video,
//! `00 00 01 BD` DVD private stream 1 AC-3/DTS, `00 00 01 C0..DF` MPEG audio).

use crate::demux::{AccessUnit, AudioInfo, AudioPacket, Codec, DvHandling, SubtitleCue, SubtitleInfo, Transfer, VideoInfo};
use crate::sub_pic::VobSubDecoder;
use crate::ts::{parse_pes_header, scan_mpeg2_keyframe};
use crate::Result;
use std::collections::VecDeque;
use std::io::{Read, Seek, SeekFrom};

pub fn detect(probe: &[u8]) -> bool {
    probe.len() >= 4 && probe[0..4] == [0x00, 0x00, 0x01, 0xba]
}

pub struct PsDemuxer<R: Read + Seek> {
    reader: R,
    file_len: u64,
    first_pts_us: u64,
    duration_us: u64,
    video_stream_id: u8,
    audio_track: Option<u64>,
    audio_out: VecDeque<AudioPacket>,
    sub_track: Option<u64>,
    sub_out: VecDeque<SubtitleCue>,
    spu_buf: Vec<u8>,
    spu_pts_us: Option<u64>,
    vobsub: VobSubDecoder,
    pending: VecDeque<AccessUnit>,
    cur_es: Vec<u8>,
    cur_pts_us: Option<u64>,
    buf: Vec<u8>,
    buf_pos: usize,
    eof: bool,
}

impl<R: Read + Seek> PsDemuxer<R> {
    pub fn open(mut reader: R, _dv: DvHandling) -> Result<(PsDemuxer<R>, VideoInfo)> {
        let file_len = reader.seek(SeekFrom::End(0)).map_err(|e| format!("seek error: {e}"))?;
        reader.seek(SeekFrom::Start(0)).map_err(|e| format!("seek error: {e}"))?;
        let probe_len = (512 * 1024).min(file_len as usize);
        let mut probe = vec![0u8; probe_len];
        reader.read_exact(&mut probe).map_err(|e| format!("read error: {e}"))?;
        if !detect(&probe) {
            return Err("not an MPEG-PS/VOB file".into());
        }

        let mut video_id = 0xe0u8;
        let mut width = 720u32;
        let mut height = 576u32;
        let mut fps_num = 25u32;
        let mut fps_den = 1u32;
        let mut first_pts_us: Option<u64> = None;
        let mut audio_ids: Vec<(u64, String)> = Vec::new();
        let mut sub_ids: Vec<u64> = Vec::new();

        let mut i = 0usize;
        while i + 6 < probe.len() {
            if probe[i] == 0 && probe[i + 1] == 0 && probe[i + 2] == 1 {
                let sid = probe[i + 3];
                if sid == 0xba {
                    i += skip_pack_header(&probe[i..]);
                    continue;
                }
                if sid == 0xbb || sid == 0xbe || sid == 0xbf || (0xc0..=0xef).contains(&sid) || sid == 0xbd {
                    let plen = u16::from_be_bytes([probe[i + 4], probe[i + 5]]) as usize;
                    let pkt_end = (i + 6 + plen).min(probe.len());
                    if (0xe0..=0xef).contains(&sid) {
                        video_id = sid;
                        if let Some((pts, es)) = parse_pes_header(&probe[i..pkt_end]) {
                            if first_pts_us.is_none() {
                                first_pts_us = pts;
                            }
                            if let Some((w, h, fn_, fd)) = parse_mpeg2_seq_hdr(es) {
                                width = w;
                                height = h;
                                fps_num = fn_;
                                fps_den = fd;
                            }
                        }
                    } else if sid == 0xbd {
                        if let Some((_, es)) = parse_pes_header(&probe[i..pkt_end]) {
                            if let Some(&sub) = es.first() {
                                if (0x20..=0x3f).contains(&sub) {
                                    if !sub_ids.contains(&(sub as u64)) {
                                        sub_ids.push(sub as u64);
                                    }
                                } else {
                                    let (tid, codec_id) = match sub {
                                        0x80..=0x87 => (sub as u64, "A_AC3"),
                                        0x88..=0x8f => (sub as u64, "A_DTS"),
                                        _ => (0, ""),
                                    };
                                    if !codec_id.is_empty() && !audio_ids.iter().any(|(t, _)| *t == tid) {
                                        audio_ids.push((tid, codec_id.to_string()));
                                    }
                                }
                            }
                        }
                    } else if (0xc0..=0xdf).contains(&sid) && !audio_ids.iter().any(|(t, _)| *t == sid as u64) {
                        audio_ids.push((sid as u64, "A_MPEG/L2".to_string()));
                    }
                    i = pkt_end;
                    continue;
                }
            }
            i += 1;
        }

        let first_pts = first_pts_us.unwrap_or(0);
        let tail_start = file_len.saturating_sub(512 * 1024);
        reader.seek(SeekFrom::Start(tail_start)).map_err(|e| format!("seek error: {e}"))?;
        let mut tail = vec![0u8; (file_len - tail_start) as usize];
        let _ = reader.read_exact(&mut tail);
        let last_pts = find_last_ps_pts(&tail, video_id).unwrap_or(first_pts);
        let duration_us = last_pts.saturating_sub(first_pts);

        let audio = audio_ids
            .into_iter()
            .enumerate()
            .map(|(idx, (track, codec))| AudioInfo {
                track,
                codec,
                channels: 2,
                sample_rate: 48_000,
                language: None,
                name: None,
                default: idx == 0,
                dts_ext: Default::default(), codec_private: Vec::new(),
            })
            .collect();

        let subtitles: Vec<SubtitleInfo> = sub_ids
            .into_iter()
            .enumerate()
            .map(|(idx, track)| SubtitleInfo {
                track,
                codec: "S_VOBSUB".to_string(),
                language: None,
                name: None,
                default: idx == 0,
                forced: false,
                hearing_impaired: false,
                encoded: false,
            })
            .collect();

        reader.seek(SeekFrom::Start(0)).map_err(|e| format!("seek error: {e}"))?;
        let info = VideoInfo {
            width,
            height,
            fps_num,
            fps_den,
            duration_us,
            transfer: Transfer::Sdr,
            codec: Codec::Mpeg12,
            aspect: width as f64 / height.max(1) as f64,
            bit_depth: 8,
            chroma: "4:2:0",
            primaries: None,
            audio,
            subtitles,
        };
        Ok((
            PsDemuxer {
                reader,
                file_len,
                first_pts_us: first_pts,
                duration_us,
                video_stream_id: video_id,
                audio_track: None,
                audio_out: VecDeque::new(),
                sub_track: None,
                sub_out: VecDeque::new(),
                spu_buf: Vec::new(),
                spu_pts_us: None,
                vobsub: VobSubDecoder::from_codec_private(format!("size: {width}x{height}\n").as_bytes()),
                pending: VecDeque::new(),
                cur_es: Vec::new(),
                cur_pts_us: None,
                buf: Vec::new(),
                buf_pos: 0,
                eof: false,
            },
            info,
        ))
    }

    pub fn select_audio(&mut self, track: Option<u64>) {
        self.audio_track = track;
        self.audio_out.clear();
    }

    pub fn select_subtitle(&mut self, track: Option<u64>) {
        self.sub_track = track;
        self.sub_out.clear();
        self.spu_buf.clear();
        self.spu_pts_us = None;
    }

    pub fn subtitle_track(&self) -> Option<u64> {
        self.sub_track
    }

    pub fn take_audio(&mut self) -> Vec<AudioPacket> {
        self.audio_out.drain(..).collect()
    }

    pub fn take_subtitles(&mut self) -> Vec<SubtitleCue> {
        self.sub_out.drain(..).collect()
    }

    pub fn seek(&mut self, target_us: u64) -> Result<Option<u64>> {
        self.pending.clear();
        self.audio_out.clear();
        self.cur_es.clear();
        self.cur_pts_us = None;
        self.buf.clear();
        self.buf_pos = 0;
        self.eof = false;
        let offset = if self.duration_us > 0 && target_us > 0 {
            let frac = (target_us as f64 / self.duration_us as f64).clamp(0.0, 0.99);
            ((self.file_len as f64 * frac) as u64).saturating_sub(256 * 1024)
        } else {
            0
        };
        self.reader.seek(SeekFrom::Start(offset)).map_err(|e| format!("seek error: {e}"))?;
        while let Some(au) = self.read_unit()? {
            if au.keyframe {
                let pts = au.pts_us;
                self.pending.push_back(au);
                return Ok(Some(pts));
            }
        }
        Ok(None)
    }

    pub fn next_access_unit(&mut self) -> Result<Option<AccessUnit>> {
        if let Some(au) = self.pending.pop_front() {
            return Ok(Some(au));
        }
        self.read_unit()
    }

    fn refill(&mut self) -> Result<bool> {
        if self.buf_pos > 0 {
            self.buf.drain(..self.buf_pos);
            self.buf_pos = 0;
        }
        if self.eof {
            return Ok(false);
        }
        let mut chunk = [0u8; 65536];
        let n = self.reader.read(&mut chunk).map_err(|e| format!("read error: {e}"))?;
        if n == 0 {
            self.eof = true;
            return Ok(false);
        }
        self.buf.extend_from_slice(&chunk[..n]);
        Ok(true)
    }

    fn read_unit(&mut self) -> Result<Option<AccessUnit>> {
        loop {
            while self.buf.len() - self.buf_pos < 65536 && !self.eof {
                if !self.refill()? {
                    break;
                }
            }
            let avail = &self.buf[self.buf_pos..];
            if avail.len() < 6 {
                if let (Some(pts), false) = (self.cur_pts_us.take(), self.cur_es.is_empty()) {
                    let data = std::mem::take(&mut self.cur_es);
                    let kf = scan_mpeg2_keyframe(&data);
                    return Ok(Some(AccessUnit { pts_us: pts.saturating_sub(self.first_pts_us), keyframe: kf, dv_rpu: false, dv_el: false, data }));
                }
                return Ok(None);
            }
            // Find next start code 00 00 01
            let Some(sc) = avail.windows(3).position(|w| w == [0, 0, 1]) else {
                self.buf_pos = self.buf.len().saturating_sub(2);
                continue;
            };
            self.buf_pos += sc;
            if self.buf.len() - self.buf_pos < 6 {
                continue;
            }
            let sid = self.buf[self.buf_pos + 3];
            if sid == 0xba {
                let skip = skip_pack_header(&self.buf[self.buf_pos..]);
                self.buf_pos += skip.min(self.buf.len() - self.buf_pos);
                continue;
            }
            if sid == 0xb9 {
                // Program end code
                self.buf_pos += 4;
                continue;
            }
            let plen = u16::from_be_bytes([self.buf[self.buf_pos + 4], self.buf[self.buf_pos + 5]]) as usize;
            let total = 6 + plen;
            if self.buf.len() - self.buf_pos < total {
                if self.eof {
                    self.buf_pos = self.buf.len();
                    continue;
                }
                if !self.refill()? {
                    self.buf_pos = self.buf.len();
                }
                continue;
            }
            let pkt = self.buf[self.buf_pos..self.buf_pos + total].to_vec();
            self.buf_pos += total;

            if sid == self.video_stream_id {
                if let Some((pts_opt, es)) = parse_pes_header(&pkt) {
                    if let Some(pts) = pts_opt {
                        if let Some(prev_pts) = self.cur_pts_us.replace(pts) {
                            if !self.cur_es.is_empty() {
                                let data = std::mem::take(&mut self.cur_es);
                                self.cur_es.extend_from_slice(es);
                                let kf = scan_mpeg2_keyframe(&data);
                                return Ok(Some(AccessUnit { pts_us: prev_pts.saturating_sub(self.first_pts_us), keyframe: kf, dv_rpu: false, dv_el: false, data }));
                            }
                        }
                    }
                    self.cur_es.extend_from_slice(es);
                }
            } else if sid == 0xbd {
                if let Some((pts_opt, es)) = parse_pes_header(&pkt) {
                    if let Some(&sub) = es.first() {
                        if Some(sub as u64) == self.audio_track && es.len() > 4 {
                            if let Some(pts) = pts_opt {
                                // DVD private stream 1: 4-byte substream header before AC-3/DTS payload
                                self.audio_out.push_back(AudioPacket { pts_us: pts.saturating_sub(self.first_pts_us), data: es[4..].to_vec() });
                            }
                        } else if Some(sub as u64) == self.sub_track && es.len() > 1 {
                            if let Some(pts) = pts_opt {
                                if self.spu_buf.is_empty() {
                                    self.spu_pts_us = Some(pts);
                                }
                            }
                            self.spu_buf.extend_from_slice(&es[1..]);
                            if self.spu_buf.len() >= 4 {
                                let spu_size = u16::from_be_bytes([self.spu_buf[0], self.spu_buf[1]]) as usize;
                                if spu_size >= 4 && self.spu_buf.len() >= spu_size {
                                    let packet = self.spu_buf[..spu_size].to_vec();
                                    self.spu_buf.clear();
                                    let start_us = self.spu_pts_us.take().unwrap_or(self.first_pts_us).saturating_sub(self.first_pts_us);
                                    if let Some((img, dur)) = self.vobsub.decode(&packet) {
                                        self.sub_out.push_back(SubtitleCue {
                                            start_us,
                                            end_us: start_us + dur,
                                            text: String::new(),
                                            image: Some(img),
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            } else if Some(sid as u64) == self.audio_track {
                if let Some((Some(pts), es)) = parse_pes_header(&pkt) {
                    self.audio_out.push_back(AudioPacket { pts_us: pts.saturating_sub(self.first_pts_us), data: es.to_vec() });
                }
            }
        }
    }
}

fn skip_pack_header(b: &[u8]) -> usize {
    if b.len() >= 14 && (b[4] & 0xc0) == 0x40 {
        14 + (b[13] & 0x07) as usize
    } else {
        12
    }
}

fn parse_mpeg2_seq_hdr(es: &[u8]) -> Option<(u32, u32, u32, u32)> {
    let i = es.windows(4).position(|w| w == [0, 0, 1, 0xb3])?;
    if i + 8 > es.len() {
        return None;
    }
    let w = ((es[i + 4] as u32) << 4) | ((es[i + 5] as u32) >> 4);
    let h = (((es[i + 5] as u32) & 0x0f) << 8) | es[i + 6] as u32;
    let (fn_, fd) = match es[i + 7] & 0x0f {
        1 => (24000, 1001),
        2 => (24, 1),
        3 => (25, 1),
        4 => (30000, 1001),
        5 => (30, 1),
        6 => (50, 1),
        7 => (60000, 1001),
        8 => (60, 1),
        _ => (25, 1),
    };
    Some((w, h, fn_, fd))
}

fn find_last_ps_pts(buf: &[u8], video_id: u8) -> Option<u64> {
    let mut last = None;
    let mut i = 0;
    while i + 14 < buf.len() {
        if buf[i] == 0 && buf[i + 1] == 0 && buf[i + 2] == 1 && buf[i + 3] == video_id {
            let plen = u16::from_be_bytes([buf[i + 4], buf[i + 5]]) as usize;
            let end = (i + 6 + plen).min(buf.len());
            if let Some((Some(pts), _)) = parse_pes_header(&buf[i..end]) {
                last = Some(pts);
            }
            i = end;
        } else {
            i += 1;
        }
    }
    last
}
