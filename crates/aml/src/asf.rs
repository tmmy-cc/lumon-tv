//! Pure-Rust ASF / WMV demuxer supporting VC-1 (`WVC1`), WMV3, MPEG-4 and H.264.
//!
//! Parses ASF Header Object (`File Properties` and `Stream Properties`), reassembles media
//! objects across single/multiple/compressed data packet payloads, and supports seeking.

use crate::codec_frame;
use crate::demux::{AccessUnit, AudioInfo, AudioPacket, Codec, DvHandling, SubtitleCue, Transfer, VideoInfo};
use crate::Result;
use std::collections::VecDeque;
use std::io::{Read, Seek, SeekFrom};

const GUID_HEADER: [u8; 16] = [0x30, 0x26, 0xb2, 0x75, 0x8e, 0x66, 0xcf, 0x11, 0xa6, 0xd9, 0x00, 0xaa, 0x00, 0x62, 0xce, 0x6c];
const GUID_DATA: [u8; 16] = [0x36, 0x26, 0xb2, 0x75, 0x8e, 0x66, 0xcf, 0x11, 0xa6, 0xd9, 0x00, 0xaa, 0x00, 0x62, 0xce, 0x6c];
const GUID_FILE_PROPS: [u8; 16] = [0xa1, 0xdc, 0xab, 0x8c, 0x47, 0xa9, 0xcf, 0x11, 0x8e, 0xe4, 0x00, 0xc0, 0x0c, 0x20, 0x53, 0x65];
const GUID_STREAM_PROPS: [u8; 16] = [0x91, 0x07, 0xdc, 0xb7, 0xb7, 0xa9, 0xcf, 0x11, 0x8e, 0xe6, 0x00, 0xc0, 0x0c, 0x20, 0x53, 0x65];
const GUID_VIDEO_MEDIA: [u8; 16] = [0xc0, 0xef, 0x19, 0xbc, 0x4d, 0x5b, 0xcf, 0x11, 0xa8, 0xfd, 0x00, 0x80, 0x5f, 0x5c, 0x44, 0x2b];
const GUID_AUDIO_MEDIA: [u8; 16] = [0x40, 0x9e, 0x69, 0xf8, 0x4d, 0x5b, 0xcf, 0x11, 0xa8, 0xfd, 0x00, 0x80, 0x5f, 0x5c, 0x44, 0x2b];

pub fn detect(probe: &[u8]) -> bool {
    probe.len() >= 16 && probe[0..16] == GUID_HEADER
}

#[derive(Default)]
struct ObjAsm {
    media_obj: Option<u32>,
    pts_us: u64,
    keyframe: bool,
    total_len: usize,
    buf: Vec<u8>,
}

pub struct AsfDemuxer<R: Read + Seek> {
    reader: R,
    codec: Codec,
    width: u32,
    height: u32,
    extradata: Vec<u8>,
    video_stream: u8,
    audio_stream: Option<u8>,
    packet_size: usize,
    data_start: u64,
    data_packets: u64,
    packet_idx: u64,
    preroll_us: u64,
    duration_us: u64,
    video_asm: ObjAsm,
    audio_out: VecDeque<AudioPacket>,
    pending: VecDeque<AccessUnit>,
    pkt_buf: Vec<u8>,
}

impl<R: Read + Seek> AsfDemuxer<R> {
    pub fn open(mut reader: R, _dv: DvHandling) -> Result<(AsfDemuxer<R>, VideoInfo)> {
        let file_len = reader.seek(SeekFrom::End(0)).map_err(|e| format!("seek error: {e}"))?;
        reader.seek(SeekFrom::Start(0)).map_err(|e| format!("seek error: {e}"))?;
        let mut top = [0u8; 30];
        reader.read_exact(&mut top).map_err(|e| format!("read error: {e}"))?;
        if !detect(&top) {
            return Err("not an ASF/WMV file".into());
        }
        let hdr_size = u64::from_le_bytes(top[16..24].try_into().unwrap());
        let mut hdr = vec![0u8; hdr_size.saturating_sub(30).min(4 * 1024 * 1024) as usize];
        reader.read_exact(&mut hdr).map_err(|e| format!("read error: {e}"))?;

        let mut packet_size = 0usize;
        let mut duration_us = 0u64;
        let mut preroll_us = 0u64;
        let mut video_stream: Option<u8> = None;
        let mut codec: Option<Codec> = None;
        let mut width = 0u32;
        let mut height = 0u32;
        let mut extradata = Vec::new();
        let mut audio_tracks = Vec::new();

        let mut i = 0usize;
        while i + 24 <= hdr.len() {
            let guid = &hdr[i..i + 16];
            let sz = u64::from_le_bytes(hdr[i + 16..i + 24].try_into().unwrap()) as usize;
            if sz < 24 || i + sz > hdr.len() {
                break;
            }
            let body = &hdr[i + 24..i + sz];
            if guid == GUID_FILE_PROPS && body.len() >= 80 {
                let play_dur_100ns = u64::from_le_bytes(body[40..48].try_into().unwrap());
                let preroll_ms = u64::from_le_bytes(body[56..64].try_into().unwrap());
                preroll_us = preroll_ms * 1000;
                duration_us = (play_dur_100ns / 10).saturating_sub(preroll_us);
                packet_size = u32::from_le_bytes(body[68..72].try_into().unwrap()) as usize;
            } else if guid == GUID_STREAM_PROPS && body.len() >= 54 {
                let stype = &body[0..16];
                let ts_len = u32::from_le_bytes(body[40..44].try_into().unwrap()) as usize;
                let flags = u16::from_le_bytes(body[48..50].try_into().unwrap());
                let stream_num = (flags & 0x7f) as u8;
                let ts_data = body.get(54..(54 + ts_len).min(body.len())).unwrap_or(&[]);
                if stype == GUID_VIDEO_MEDIA && video_stream.is_none() && ts_data.len() >= 51 {
                    // 11-byte video header + 40-byte BITMAPINFOHEADER + extradata
                    let bih = &ts_data[11..];
                    let comp = [bih[16], bih[17], bih[18], bih[19]];
                    if let Some(c) = Codec::from_fourcc(comp) {
                        video_stream = Some(stream_num);
                        codec = Some(c);
                        width = u32::from_le_bytes(bih[4..8].try_into().unwrap());
                        height = i32::from_le_bytes(bih[8..12].try_into().unwrap()).unsigned_abs();
                        if bih.len() > 40 {
                            extradata = bih[40..].to_vec();
                        }
                    }
                } else if stype == GUID_AUDIO_MEDIA && ts_data.len() >= 16 {
                    let tag = u16::from_le_bytes([ts_data[0], ts_data[1]]);
                    let channels = u16::from_le_bytes([ts_data[2], ts_data[3]]) as u32;
                    let sample_rate = u32::from_le_bytes(ts_data[4..8].try_into().unwrap());
                    let cname = match tag {
                        0x2000 => "A_AC3",
                        0x2001 => "A_DTS",
                        0x0055 => "A_MPEG/L3",
                        0x00ff => "A_AAC",
                        0x0161 | 0x0162 => "A_WMA",
                        _ => "A_UNKNOWN",
                    };
                    audio_tracks.push(AudioInfo {
                        track: stream_num as u64,
                        codec: cname.to_string(),
                        channels,
                        sample_rate,
                        language: None,
                        name: None,
                        default: audio_tracks.is_empty(),
                        dts_ext: Default::default(), codec_private: Vec::new(),
                    });
                }
            }
            i += sz;
        }

        let vstream = video_stream.ok_or("ASF/WMV has no supported video stream")?;
        let codec = codec.ok_or("ASF/WMV video codec unsupported")?;
        if packet_size < 16 {
            return Err("ASF/WMV invalid packet size".into());
        }

        // Locate Data Object right after Header Object
        reader.seek(SeekFrom::Start(hdr_size)).map_err(|e| format!("seek error: {e}"))?;
        let mut dh = [0u8; 50];
        reader.read_exact(&mut dh).map_err(|e| format!("read error: {e}"))?;
        if dh[0..16] != GUID_DATA {
            return Err("ASF/WMV missing Data Object".into());
        }
        let data_start = hdr_size + 50;
        let declared = u64::from_le_bytes(dh[40..48].try_into().unwrap());
        let max_pkts = file_len.saturating_sub(data_start) / packet_size as u64;
        let data_packets = if declared > 0 { declared.min(max_pkts) } else { max_pkts };

        let info = VideoInfo {
            width,
            height,
            fps_num: 24000,
            fps_den: 1001,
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
            AsfDemuxer {
                reader,
                codec,
                width,
                height,
                extradata,
                video_stream: vstream,
                audio_stream: None,
                packet_size,
                data_start,
                data_packets,
                packet_idx: 0,
                preroll_us,
                duration_us,
                video_asm: ObjAsm::default(),
                audio_out: VecDeque::new(),
                pending: VecDeque::new(),
                pkt_buf: vec![0u8; packet_size],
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
        self.pending.clear();
        self.audio_out.clear();
        self.video_asm = ObjAsm::default();
        let pkt = if self.duration_us > 0 && target_us > 0 {
            let frac = (target_us as f64 / self.duration_us as f64).clamp(0.0, 0.99);
            ((self.data_packets as f64 * frac) as u64).saturating_sub(16)
        } else {
            0
        };
        self.packet_idx = pkt;
        self.reader.seek(SeekFrom::Start(self.data_start + pkt * self.packet_size as u64)).map_err(|e| format!("seek error: {e}"))?;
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

    fn read_unit(&mut self) -> Result<Option<AccessUnit>> {
        while self.packet_idx < self.data_packets {
            self.reader.read_exact(&mut self.pkt_buf).map_err(|e| format!("read error: {e}"))?;
            self.packet_idx += 1;
            let pkt = self.pkt_buf.clone();
            self.parse_data_packet(&pkt);
            if let Some(au) = self.pending.pop_front() {
                return Ok(Some(au));
            }
        }
        Ok(self.pending.pop_front())
    }

    fn parse_data_packet(&mut self, pkt: &[u8]) {
        let mut p = 0usize;
        if p >= pkt.len() {
            return;
        }
        // Optional Error Correction Data
        if (pkt[p] & 0x80) != 0 {
            let ec_len = (pkt[p] & 0x0f) as usize;
            p += 1 + ec_len;
        }
        if p + 2 > pkt.len() {
            return;
        }
        let len_flags = pkt[p];
        let prop_flags = pkt[p + 1];
        p += 2;
        let multi = (len_flags & 0x01) != 0;
        let pad_len_type = (len_flags >> 3) & 0x03;
        let pkt_len_type = (len_flags >> 5) & 0x03;
        let seq_len_type = (len_flags >> 1) & 0x03;

        let _pkt_len = read_var_int(pkt, &mut p, pkt_len_type);
        let _seq = read_var_int(pkt, &mut p, seq_len_type);
        let pad_len = read_var_int(pkt, &mut p, pad_len_type) as usize;
        if p + 6 > pkt.len() {
            return;
        }
        let _send_time = u32::from_le_bytes(pkt[p..p + 4].try_into().unwrap());
        p += 6; // send_time (4) + duration (2)

        let data_end = pkt.len().saturating_sub(pad_len);
        let rep_len_type = prop_flags & 0x03;
        let off_len_type = (prop_flags >> 2) & 0x03;
        let obj_len_type = (prop_flags >> 4) & 0x03;

        let (num_payloads, pay_len_type) = if multi {
            if p >= data_end {
                return;
            }
            let b = pkt[p];
            p += 1;
            ((b & 0x3f) as usize, (b >> 6) & 0x03)
        } else {
            (1usize, 0u8)
        };

        for _ in 0..num_payloads {
            if p >= data_end {
                break;
            }
            let stream_byte = pkt[p];
            p += 1;
            let sid = stream_byte & 0x7f;
            let keyframe = (stream_byte & 0x80) != 0;
            let media_obj = read_var_int(pkt, &mut p, obj_len_type);
            let offset_or_pts = read_var_int(pkt, &mut p, off_len_type);
            let rep_len = read_var_int(pkt, &mut p, rep_len_type) as usize;

            if rep_len == 1 {
                // Compressed payload: offset_or_pts is presentation time (ms)
                if p >= data_end {
                    break;
                }
                let _delta = pkt[p];
                p += 1;
                let pay_len = if multi { read_var_int(pkt, &mut p, pay_len_type) as usize } else { data_end.saturating_sub(p) };
                let end = (p + pay_len).min(data_end);
                let mut sp = p;
                let pts_us = (offset_or_pts as u64 * 1000).saturating_sub(self.preroll_us);
                while sp < end {
                    let sub_len = pkt[sp] as usize;
                    sp += 1;
                    if sp + sub_len > end {
                        break;
                    }
                    self.emit_complete(sid, pts_us, keyframe, &pkt[sp..sp + sub_len]);
                    sp += sub_len;
                }
                p = end;
            } else {
                let mut obj_size = 0usize;
                let mut pts_ms = 0u64;
                if rep_len >= 8 && p + rep_len <= data_end {
                    obj_size = u32::from_le_bytes(pkt[p..p + 4].try_into().unwrap()) as usize;
                    pts_ms = u32::from_le_bytes(pkt[p + 4..p + 8].try_into().unwrap()) as u64;
                }
                p = (p + rep_len).min(data_end);
                let pay_len = if multi { read_var_int(pkt, &mut p, pay_len_type) as usize } else { data_end.saturating_sub(p) };
                let end = (p + pay_len).min(data_end);
                let slice = &pkt[p..end];
                p = end;
                let pts_us = (pts_ms * 1000).saturating_sub(self.preroll_us);
                if sid == self.video_stream {
                    if self.video_asm.media_obj != Some(media_obj) {
                        self.video_asm = ObjAsm { media_obj: Some(media_obj), pts_us, keyframe, total_len: obj_size, buf: Vec::with_capacity(obj_size) };
                    }
                    self.video_asm.buf.extend_from_slice(slice);
                    if self.video_asm.total_len > 0 && self.video_asm.buf.len() >= self.video_asm.total_len {
                        let raw = std::mem::take(&mut self.video_asm.buf);
                        let (pts, kf) = (self.video_asm.pts_us, self.video_asm.keyframe);
                        self.video_asm.media_obj = None;
                        self.emit_complete(sid, pts, kf, &raw);
                    }
                } else if Some(sid) == self.audio_stream {
                    self.audio_out.push_back(AudioPacket { pts_us, data: slice.to_vec() });
                }
            }
        }
    }

    fn emit_complete(&mut self, sid: u8, pts_us: u64, keyframe: bool, raw: &[u8]) {
        if sid == self.video_stream {
            let data = match self.codec {
                Codec::Vc1 => codec_frame::wvc1_frame_aml(raw, &self.extradata, keyframe),
                Codec::Wmv3 => codec_frame::wmv3_frame_aml(raw, &self.extradata, self.width, self.height, keyframe),
                Codec::Mpeg4 => codec_frame::mpeg4_frame_aml(raw, &self.extradata, keyframe),
                Codec::Vp9 => codec_frame::vp9_frame_aml(raw),
                Codec::Av1 => codec_frame::av1_frame_aml(raw),
                _ => raw.to_vec(),
            };
            self.pending.push_back(AccessUnit { pts_us, keyframe, dv_rpu: false, dv_el: false, data });
        } else if Some(sid) == self.audio_stream {
            self.audio_out.push_back(AudioPacket { pts_us, data: raw.to_vec() });
        }
    }
}

fn read_var_int(buf: &[u8], pos: &mut usize, kind: u8) -> u32 {
    match kind {
        1 if *pos < buf.len() => {
            let v = buf[*pos] as u32;
            *pos += 1;
            v
        }
        2 if *pos + 2 <= buf.len() => {
            let v = u16::from_le_bytes([buf[*pos], buf[*pos + 1]]) as u32;
            *pos += 2;
            v
        }
        3 if *pos + 4 <= buf.len() => {
            let v = u32::from_le_bytes([buf[*pos], buf[*pos + 1], buf[*pos + 2], buf[*pos + 3]]);
            *pos += 4;
            v
        }
        _ => 0,
    }
}
