//! Pure-Rust MPEG-TS (188-byte) and Blu-ray M2TS (192-byte) demuxer.
//!
//! Parses PAT/PMT to locate video and audio elementary streams, reassembles PES packets,
//! converts to hardware-decoder access units, and seeks by binary search on 90 kHz PTS.

use crate::codec_frame;
use crate::demux::{AccessUnit, AudioInfo, AudioPacket, Codec, DvHandling, SubtitleCue, SubtitleInfo, Transfer, VideoInfo};
use crate::sub_pic::{DvbSubDecoder, PgsDecoder, PgsEvent};
use crate::Result;
use std::collections::VecDeque;
use std::io::{Read, Seek, SeekFrom};

const TS_SYNC: u8 = 0x47;
const TS_PACKET: usize = 188;
const M2TS_PACKET: usize = 192;
const PROBE_PACKETS: usize = 4096;

/// Returns `Some((packet_size, sync_offset))` if `probe` looks like MPEG-TS (188, 0) or M2TS (192, 4).
pub fn detect(probe: &[u8]) -> Option<(usize, usize)> {
    for &(pkt_size, sync_off) in &[(TS_PACKET, 0usize), (M2TS_PACKET, 4usize)] {
        if probe.len() >= sync_off + pkt_size * 3
            && probe[sync_off] == TS_SYNC
            && probe[sync_off + pkt_size] == TS_SYNC
            && probe[sync_off + pkt_size * 2] == TS_SYNC
        {
            return Some((pkt_size, sync_off));
        }
    }
    None
}

struct PesAsm {
    buf: Vec<u8>,
    pts_us: Option<u64>,
    active: bool,
}

impl PesAsm {
    fn new() -> Self {
        Self { buf: Vec::new(), pts_us: None, active: false }
    }

    fn reset(&mut self) {
        self.buf.clear();
        self.pts_us = None;
        self.active = false;
    }

    fn push(&mut self, pusi: bool, payload: &[u8]) -> Option<(u64, Vec<u8>)> {
        let mut completed = None;
        if pusi {
            if self.active && !self.buf.is_empty() {
                if let Some(pts) = self.pts_us {
                    completed = Some((pts, std::mem::take(&mut self.buf)));
                } else {
                    self.buf.clear();
                }
            }
            self.active = false;
            self.pts_us = None;
            if let Some((pts, es)) = parse_pes_header(payload) {
                self.pts_us = pts;
                self.buf.extend_from_slice(es);
                self.active = true;
            }
        } else if self.active {
            self.buf.extend_from_slice(payload);
        }
        completed
    }

    fn flush(&mut self) -> Option<(u64, Vec<u8>)> {
        self.active = false;
        if let (Some(pts), false) = (self.pts_us.take(), self.buf.is_empty()) {
            Some((pts, std::mem::take(&mut self.buf)))
        } else {
            self.buf.clear();
            None
        }
    }
}

pub struct TsDemuxer<R: Read + Seek> {
    reader: R,
    pkt_size: usize,
    sync_off: usize,
    file_len: u64,
    codec: Codec,
    dv: DvHandling,
    video_pid: u16,
    video_asm: PesAsm,
    audio_pid: Option<u16>,
    audio_asm: PesAsm,
    sub_streams: Vec<(u16, String)>,
    sub_pid: Option<u16>,
    sub_codec: String,
    sub_asm: PesAsm,
    pgs: PgsDecoder,
    dvb: DvbSubDecoder,
    first_pts_us: u64,
    duration_us: u64,
    audio_out: VecDeque<AudioPacket>,
    sub_out: VecDeque<SubtitleCue>,
    pending: VecDeque<AccessUnit>,
    pkt_buf: Vec<u8>,
}

impl<R: Read + Seek> TsDemuxer<R> {
    pub fn open(mut reader: R, dv: DvHandling) -> Result<(TsDemuxer<R>, VideoInfo)> {
        let file_len = reader.seek(SeekFrom::End(0)).map_err(|e| format!("seek error: {e}"))?;
        reader.seek(SeekFrom::Start(0)).map_err(|e| format!("seek error: {e}"))?;
        let mut probe = vec![0u8; (M2TS_PACKET * 8).min(file_len as usize)];
        reader.read_exact(&mut probe).map_err(|e| format!("read error: {e}"))?;
        let (pkt_size, sync_off) = detect(&probe).ok_or("not an MPEG-TS or M2TS stream")?;

        reader.seek(SeekFrom::Start(0)).map_err(|e| format!("seek error: {e}"))?;
        let mut pkt = vec![0u8; pkt_size];
        let mut pmt_pid: Option<u16> = None;
        let mut video_stream: Option<(u16, Codec)> = None;
        let mut audio_streams: Vec<(u16, String)> = Vec::new();
        let mut sub_streams: Vec<(u16, String, Option<String>)> = Vec::new();
        let mut first_pts_us: Option<u64> = None;

        for _ in 0..PROBE_PACKETS {
            if reader.read_exact(&mut pkt).is_err() {
                break;
            }
            let ts = &pkt[sync_off..];
            if ts[0] != TS_SYNC {
                continue;
            }
            let pusi = (ts[1] & 0x40) != 0;
            let pid = (((ts[1] & 0x1f) as u16) << 8) | ts[2] as u16;
            let Some(payload) = ts_payload(ts) else { continue };

            if pid == 0 && pmt_pid.is_none() && pusi {
                pmt_pid = parse_pat(payload);
            } else if Some(pid) == pmt_pid && video_stream.is_none() && pusi {
                let (v, a, s) = parse_pmt(payload);
                video_stream = v;
                audio_streams = a;
                sub_streams = s;
            } else if let Some((vpid, _)) = video_stream {
                if pid == vpid && pusi && first_pts_us.is_none() {
                    if let Some((Some(pts), _)) = parse_pes_header(payload) {
                        first_pts_us = Some(pts);
                        break;
                    }
                }
            }
        }

        let (video_pid, codec) = video_stream.ok_or("MPEG-TS has no supported video stream")?;
        let first_pts = first_pts_us.unwrap_or(0);
        let last_pts = find_last_pts(&mut reader, file_len, pkt_size, sync_off, video_pid).unwrap_or(first_pts);
        let duration_us = last_pts.saturating_sub(first_pts);

        let audio = audio_streams
            .iter()
            .enumerate()
            .map(|(i, (pid, codec_id))| AudioInfo {
                track: *pid as u64,
                codec: codec_id.clone(),
                channels: 2,
                sample_rate: 48_000,
                language: None,
                name: None,
                default: i == 0,
                dts_ext: Default::default(), codec_private: Vec::new(),
            })
            .collect();

        let subtitles: Vec<SubtitleInfo> = sub_streams
            .iter()
            .enumerate()
            .map(|(i, (pid, codec_id, lang))| SubtitleInfo {
                track: *pid as u64,
                codec: codec_id.clone(),
                language: lang.clone(),
                name: None,
                default: i == 0,
                forced: false,
                hearing_impaired: false,
                encoded: false,
            })
            .collect();

        reader.seek(SeekFrom::Start(0)).map_err(|e| format!("seek error: {e}"))?;
        let info = VideoInfo {
            width: 1920,
            height: 1080,
            fps_num: 24000,
            fps_den: 1001,
            duration_us,
            transfer: Transfer::Sdr,
            codec,
            aspect: 16.0 / 9.0,
            bit_depth: if codec == Codec::Hevc { 10 } else { 8 },
            chroma: "4:2:0",
            primaries: None,
            audio,
            subtitles,
        };
        Ok((
            TsDemuxer {
                reader,
                pkt_size,
                sync_off,
                file_len,
                codec,
                dv,
                video_pid,
                video_asm: PesAsm::new(),
                audio_pid: None,
                audio_asm: PesAsm::new(),
                sub_streams: sub_streams.into_iter().map(|(pid, c, _)| (pid, c)).collect(),
                sub_pid: None,
                sub_codec: String::new(),
                sub_asm: PesAsm::new(),
                pgs: PgsDecoder::default(),
                dvb: DvbSubDecoder::default(),
                first_pts_us: first_pts,
                duration_us,
                audio_out: VecDeque::new(),
                sub_out: VecDeque::new(),
                pending: VecDeque::new(),
                pkt_buf: vec![0u8; pkt_size],
            },
            info,
        ))
    }

    pub fn select_audio(&mut self, track: Option<u64>) {
        self.audio_pid = track.map(|t| t as u16);
        self.audio_asm = PesAsm::new();
        self.audio_out.clear();
    }

    pub fn select_subtitle(&mut self, track: Option<u64>) {
        self.sub_pid = track.map(|t| t as u16);
        self.sub_codec = self
            .sub_pid
            .and_then(|pid| self.sub_streams.iter().find(|(p, _)| *p == pid).map(|(_, c)| c.clone()))
            .unwrap_or_default();
        self.sub_asm = PesAsm::new();
        self.sub_out.clear();
        self.pgs.reset();
        self.dvb.reset();
    }

    pub fn subtitle_track(&self) -> Option<u64> {
        self.sub_pid.map(|p| p as u64)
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
        self.video_asm.reset();
        self.audio_asm.reset();
        let target_abs = self.first_pts_us.saturating_add(target_us);
        let offset = if self.duration_us > 0 && target_us > 0 {
            let frac = (target_us as f64 / self.duration_us as f64).clamp(0.0, 0.99);
            let approx = ((self.file_len as f64 * frac) as u64 / self.pkt_size as u64) * self.pkt_size as u64;
            approx.saturating_sub((self.pkt_size as u64) * 512)
        } else {
            0
        };
        self.reader.seek(SeekFrom::Start(offset)).map_err(|e| format!("seek error: {e}"))?;
        // Advance to the next keyframe at or near target
        while let Some(au) = self.read_unit()? {
            if au.keyframe {
                let start = au.pts_us;
                self.pending.push_back(au);
                if start + 1_000_000 >= target_abs.saturating_sub(self.first_pts_us) || offset == 0 {
                    return Ok(Some(start));
                }
                self.pending.clear();
            }
        }
        Ok(self.pending.front().map(|au| au.pts_us))
    }

    pub fn next_access_unit(&mut self) -> Result<Option<AccessUnit>> {
        if let Some(au) = self.pending.pop_front() {
            return Ok(Some(au));
        }
        self.read_unit()
    }

    fn read_unit(&mut self) -> Result<Option<AccessUnit>> {
        loop {
            match self.reader.read_exact(&mut self.pkt_buf) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    if let Some((pts, es)) = self.video_asm.flush() {
                        return Ok(Some(self.build_au(pts, es)));
                    }
                    return Ok(None);
                }
                Err(e) => return Err(format!("read error: {e}")),
            }
            let ts = &self.pkt_buf[self.sync_off..];
            if ts[0] != TS_SYNC {
                continue;
            }
            let pusi = (ts[1] & 0x40) != 0;
            let pid = (((ts[1] & 0x1f) as u16) << 8) | ts[2] as u16;
            let Some(payload) = ts_payload(ts) else { continue };

            if Some(pid) == self.audio_pid {
                if let Some((pts, data)) = self.audio_asm.push(pusi, payload) {
                    let rel = pts.saturating_sub(self.first_pts_us);
                    self.audio_out.push_back(AudioPacket { pts_us: rel, data });
                }
            } else if Some(pid) == self.sub_pid {
                if let Some((pts, data)) = self.sub_asm.push(pusi, payload) {
                    let start_us = pts.saturating_sub(self.first_pts_us);
                    let events = match self.sub_codec.as_str() {
                        "S_HDMV/PGS" => self.pgs.feed(&data),
                        "S_DVBSUB" => self.dvb.feed(&data),
                        _ => Vec::new(),
                    };
                    for ev in events {
                        if let Some(prev) = self.sub_out.back_mut() {
                            if prev.image.is_some() && prev.end_us > start_us {
                                prev.end_us = start_us;
                            }
                        }
                        match ev {
                            PgsEvent::Show(img) => self.sub_out.push_back(SubtitleCue {
                                start_us,
                                end_us: start_us + 10_000_000,
                                text: String::new(),
                                image: Some(img),
                            }),
                            PgsEvent::Clear => self.sub_out.push_back(SubtitleCue {
                                start_us,
                                end_us: start_us,
                                text: String::new(),
                                image: None,
                            }),
                        }
                    }
                }
            } else if pid == self.video_pid {
                if let Some((pts, es)) = self.video_asm.push(pusi, payload) {
                    return Ok(Some(self.build_au(pts, es)));
                }
            }
        }
    }

    fn build_au(&self, abs_pts_us: u64, es: Vec<u8>) -> AccessUnit {
        let pts_us = abs_pts_us.saturating_sub(self.first_pts_us);
        let (keyframe, dv_rpu, dv_el, data) = match self.codec {
            Codec::Hevc => {
                let (kf, rpu, el) = scan_hevc_annex_b(&es);
                let out = if self.dv == DvHandling::Keep { es } else { filter_hevc_annex_b(&es, self.dv) };
                (kf, rpu, el, out)
            }
            Codec::H264 | Codec::H264Mvc => (scan_h264_annex_b_keyframe(&es), false, false, es),
            Codec::Mpeg12 => (scan_mpeg2_keyframe(&es), false, false, es),
            Codec::Vc1 => {
                let kf = es.windows(4).any(|w| w == [0, 0, 1, 0x0f]);
                (kf, false, false, codec_frame::wvc1_frame_aml(&es, &[], kf))
            }
            Codec::Av1 => (true, false, false, codec_frame::av1_frame_aml(&es)),
            _ => (true, false, false, es),
        };
        AccessUnit { pts_us, keyframe, dv_rpu, dv_el, data }
    }
}

fn ts_payload(ts: &[u8]) -> Option<&[u8]> {
    let afc = (ts[3] >> 4) & 0x03;
    if (afc & 0x01) == 0 {
        return None;
    }
    let mut off = 4usize;
    if (afc & 0x02) != 0 {
        let len = *ts.get(4)? as usize;
        off = 5 + len;
    }
    ts.get(off..)
}

fn parse_pat(payload: &[u8]) -> Option<u16> {
    let ptr = *payload.first()? as usize;
    let sec = payload.get(1 + ptr..)?;
    if sec.len() < 12 || sec[0] != 0x00 {
        return None;
    }
    let sec_len = ((((sec[1] & 0x0f) as usize) << 8) | sec[2] as usize).min(sec.len() - 3);
    let mut i = 8;
    while i + 4 <= 3 + sec_len - 4 {
        let prog = u16::from_be_bytes([sec[i], sec[i + 1]]);
        let pid = (((sec[i + 2] & 0x1f) as u16) << 8) | sec[i + 3] as u16;
        if prog != 0 {
            return Some(pid);
        }
        i += 4;
    }
    None
}

fn parse_pmt(payload: &[u8]) -> (Option<(u16, Codec)>, Vec<(u16, String)>, Vec<(u16, String, Option<String>)>) {
    let mut video = None;
    let mut audio = Vec::new();
    let mut subs = Vec::new();
    let Some(&ptr) = payload.first() else { return (video, audio, subs) };
    let Some(sec) = payload.get(1 + ptr as usize..) else { return (video, audio, subs) };
    if sec.len() < 16 || sec[0] != 0x02 {
        return (video, audio, subs);
    }
    let sec_len = ((((sec[1] & 0x0f) as usize) << 8) | sec[2] as usize).min(sec.len().saturating_sub(3));
    let prog_info_len = (((sec[10] & 0x0f) as usize) << 8) | sec[11] as usize;
    let mut i = 12 + prog_info_len;
    let end = (3 + sec_len).saturating_sub(4);
    while i + 5 <= end {
        let stype = sec[i];
        let pid = (((sec[i + 1] & 0x1f) as u16) << 8) | sec[i + 2] as u16;
        let es_info_len = (((sec[i + 3] & 0x0f) as usize) << 8) | sec[i + 4] as usize;
        let desc = sec.get(i + 5..(i + 5 + es_info_len).min(end)).unwrap_or(&[]);
        i += 5 + es_info_len;

        match stype {
            0x24 if video.is_none() => video = Some((pid, Codec::Hevc)),
            0x1b if video.is_none() => video = Some((pid, Codec::H264)),
            0x20 if video.is_none() => video = Some((pid, Codec::H264Mvc)),
            0x01 | 0x02 if video.is_none() => video = Some((pid, Codec::Mpeg12)),
            0x10 if video.is_none() => video = Some((pid, Codec::Mpeg4)),
            0xea if video.is_none() => video = Some((pid, Codec::Vc1)),
            0x81 => audio.push((pid, "A_AC3".to_string())),
            0x87 | 0x84 => audio.push((pid, "A_EAC3".to_string())),
            0x82 | 0x85 | 0x86 => audio.push((pid, "A_DTS".to_string())),
            0x83 => audio.push((pid, "A_TRUEHD".to_string())),
            0x0f | 0x11 => audio.push((pid, "A_AAC".to_string())),
            0x03 | 0x04 => audio.push((pid, "A_MPEG/L2".to_string())),
            0x90 => subs.push((pid, "S_HDMV/PGS".to_string(), desc_language(desc))),
            0x06 => {
                // Private PES: AC-3 (0x6a), E-AC-3 (0x7a), DTS (0x7b), DVB subtitles (0x59), or registration descriptor
                if desc_has_tag(desc, 0x6a) || desc_has_reg(desc, b"AC-3") {
                    audio.push((pid, "A_AC3".to_string()));
                } else if desc_has_tag(desc, 0x7a) || desc_has_reg(desc, b"EAC3") {
                    audio.push((pid, "A_EAC3".to_string()));
                } else if desc_has_tag(desc, 0x7b) || desc_has_reg(desc, b"DTS1") {
                    audio.push((pid, "A_DTS".to_string()));
                } else if desc_has_tag(desc, 0x59) {
                    subs.push((pid, "S_DVBSUB".to_string(), desc_language(desc)));
                } else if desc_has_reg(desc, b"AV01") && video.is_none() {
                    video = Some((pid, Codec::Av1));
                }
            }
            _ => {}
        }
    }
    (video, audio, subs)
}

fn desc_language(desc: &[u8]) -> Option<String> {
    let mut i = 0;
    while i + 2 <= desc.len() {
        let tag = desc[i];
        let len = desc[i + 1] as usize;
        if (tag == 0x0a || tag == 0x59) && len >= 3 {
            if let Some(code) = desc.get(i + 2..i + 5) {
                if code.iter().all(|b| b.is_ascii_alphabetic()) {
                    return Some(String::from_utf8_lossy(code).to_ascii_lowercase());
                }
            }
        }
        i += 2 + len;
    }
    None
}

fn desc_has_tag(desc: &[u8], tag: u8) -> bool {
    let mut i = 0;
    while i + 2 <= desc.len() {
        let len = desc[i + 1] as usize;
        if desc[i] == tag {
            return true;
        }
        i += 2 + len;
    }
    false
}

fn desc_has_reg(desc: &[u8], fourcc: &[u8; 4]) -> bool {
    let mut i = 0;
    while i + 2 <= desc.len() {
        let len = desc[i + 1] as usize;
        if desc[i] == 0x05 && len >= 4 && desc.get(i + 2..i + 6) == Some(fourcc.as_slice()) {
            return true;
        }
        i += 2 + len;
    }
    false
}

/// Parses a PES header (`00 00 01 <stream_id> ...`) returning `(optional_pts_us, payload)`.
pub(crate) fn parse_pes_header(data: &[u8]) -> Option<(Option<u64>, &[u8])> {
    if data.len() < 9 || data[0] != 0 || data[1] != 0 || data[2] != 1 {
        return None;
    }
    let flags = data[7];
    let hdr_len = data[8] as usize;
    let payload_off = 9 + hdr_len;
    if payload_off > data.len() {
        return None;
    }
    let pts_us = if (flags & 0x80) != 0 && hdr_len >= 5 {
        Some(parse_pts_90k(&data[9..14]) * 100 / 9)
    } else {
        None
    };
    Some((pts_us, &data[payload_off..]))
}

pub(crate) fn parse_pts_90k(b: &[u8]) -> u64 {
    ((b[0] as u64 & 0x0e) << 29)
        | ((b[1] as u64) << 22)
        | (((b[2] as u64) & 0xfe) << 14)
        | ((b[3] as u64) << 7)
        | ((b[4] as u64) >> 1)
}

fn find_last_pts<R: Read + Seek>(reader: &mut R, file_len: u64, pkt_size: usize, sync_off: usize, pid: u16) -> Option<u64> {
    let tail_pkts = 1024u64;
    let start = (file_len / pkt_size as u64).saturating_sub(tail_pkts) * pkt_size as u64;
    reader.seek(SeekFrom::Start(start)).ok()?;
    let mut pkt = vec![0u8; pkt_size];
    let mut last = None;
    while reader.read_exact(&mut pkt).is_ok() {
        let ts = &pkt[sync_off..];
        if ts[0] == TS_SYNC && (ts[1] & 0x40) != 0 {
            let p = (((ts[1] & 0x1f) as u16) << 8) | ts[2] as u16;
            if p == pid {
                if let Some(pl) = ts_payload(ts) {
                    if let Some((Some(pts), _)) = parse_pes_header(pl) {
                        last = Some(pts);
                    }
                }
            }
        }
    }
    last
}

pub(crate) fn scan_hevc_annex_b(es: &[u8]) -> (bool, bool, bool) {
    let (mut kf, mut rpu, mut el) = (false, false, false);
    let mut i = 0;
    while i + 3 < es.len() {
        if es[i] == 0 && es[i + 1] == 0 && es[i + 2] == 1 {
            let nal = (es[i + 3] >> 1) & 0x3f;
            if (16..=21).contains(&nal) { kf = true; }
            if nal == 62 { rpu = true; }
            if nal == 63 { el = true; }
            i += 3;
        } else {
            i += 1;
        }
    }
    (kf, rpu, el)
}

fn filter_hevc_annex_b(es: &[u8], dv: DvHandling) -> Vec<u8> {
    if dv == DvHandling::Keep {
        return es.to_vec();
    }
    // Split Annex-B NALUs and drop/convert type 62/63
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 < es.len() {
        if es[i] == 0 && es[i + 1] == 0 && es[i + 2] == 1 {
            let sc = if i > 0 && es[i - 1] == 0 { i - 1 } else { i };
            starts.push((sc, i + 3));
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::with_capacity(es.len());
    for (idx, &(sc, hdr)) in starts.iter().enumerate() {
        let end = starts.get(idx + 1).map(|&(s, _)| s).unwrap_or(es.len());
        let nal_type = (es[hdr] >> 1) & 0x3f;
        if nal_type == 63 || (nal_type == 62 && dv == DvHandling::Drop) {
            continue;
        }
        out.extend_from_slice(&es[sc..end]);
    }
    out
}

pub(crate) fn scan_h264_annex_b_keyframe(es: &[u8]) -> bool {
    let mut i = 0;
    while i + 3 < es.len() {
        if es[i] == 0 && es[i + 1] == 0 && es[i + 2] == 1 {
            if (es[i + 3] & 0x1f) == 5 {
                return true;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    false
}

pub(crate) fn scan_mpeg2_keyframe(es: &[u8]) -> bool {
    let mut i = 0;
    while i + 5 < es.len() {
        if es[i] == 0 && es[i + 1] == 0 && es[i + 2] == 1 && es[i + 3] == 0x00 {
            let pic_type = (es[i + 5] >> 3) & 0x07;
            if pic_type == 1 {
                return true;
            }
            i += 4;
        } else {
            i += 1;
        }
    }
    false
}
