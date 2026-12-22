//! MP4 (ISO base media) demuxer with the interface of the Matroska one: HEVC and H.264 video as Annex-B access units,
//! the packets of the selected audio track.
//!
//! The index of the file (the `moov` box) is read whole when the file is opened and turned into a list of samples per
//! track; the samples are then read in the order of their position in the file, which keeps reads on a network source
//! sequential. Fragmented files are not supported. A Dolby Vision file whose enhancement layer is a track of its own
//! plays as its base layer.

use crate::demux::{
    avcc_format, h264_annex_b, h264_keyframe, hvcc_bit_depth, hvcc_chroma, parse_avcc, parse_hvcc, snap_fps, to_annex_b, AccessUnit, AudioInfo, AudioPacket, Codec, DvHandling, SubtitleCue,
    SubtitleInfo, Transfer, VideoInfo,
};
use crate::Result;
use std::collections::VecDeque;
use std::io::{Read, Seek, SeekFrom};

/// One sample of a track: where it is, how big, when it is decoded and shown.
#[derive(Debug, Clone, Copy)]
struct Sample {
    offset: u64,
    size: u32,
    /// Presentation time in microseconds, after the edit list.
    pts_us: u64,
    sync: bool,
}

#[derive(Debug)]
struct Track {
    id: u32,
    handler: [u8; 4],
    language: Option<String>,
    /// The four letters of the sample entry (`hvc1`, `ac-3`, ...) and its payload after the box header.
    entry: [u8; 4],
    entry_payload: Vec<u8>,
    /// Ticks per second of the media, and the typical sample duration in ticks (frame rate).
    timescale: u32,
    /// The mean duration of a sample in ticks (a frame rate that is not a whole number of ticks alternates between two).
    delta: f64,
    /// Width and height of the picture as shown, from the track header.
    display: (u32, u32),
    samples: Vec<Sample>,
}

fn be16(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2).map(|s| u16::from_be_bytes([s[0], s[1]]))
}
fn be32(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}
fn be64(b: &[u8], at: usize) -> Option<u64> {
    b.get(at..at + 8).map(|s| u64::from_be_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]))
}

/// The boxes in `data`: (type, payload). A box with a size of 0 reaches the end; one with a size of 1 has a 64-bit size.
fn boxes(data: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 8 <= data.len() {
        let size32 = be32(data, pos).unwrap_or(0) as u64;
        let kind = [data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]];
        let (header, size) = match size32 {
            0 => (8, (data.len() - pos) as u64),
            1 => (16, be64(data, pos + 8).unwrap_or(0)),
            n => (8, n),
        };
        if size < header as u64 || pos as u64 + size > data.len() as u64 {
            break;
        }
        out.push((kind, &data[pos + header..pos + size as usize]));
        pos += size as usize;
    }
    out
}

fn child<'a>(data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(data).into_iter().find(|(k, _)| k == kind).map(|(_, p)| p)
}

/// The language of an `mdhd` box: three letters packed in 5 bits each.
fn language_of(code: u16) -> Option<String> {
    let letters: String = [10u16, 5, 0].iter().map(|s| (((code >> s) & 0x1f) as u8 + 0x60) as char).collect();
    (letters.chars().all(|c| c.is_ascii_lowercase()) && letters != "und").then_some(letters)
}

/// Channels of an AC-3 or E-AC-3 stream from the audio coding mode and the low-frequency flag.
fn ac3_channels(acmod: u8, lfe: bool) -> u32 {
    [2u32, 1, 2, 3, 3, 4, 4, 5][(acmod & 7) as usize] + lfe as u32
}

/// The shape of the track's sample table, expanded to one entry per sample.
fn read_track(trak: &[u8], movie_timescale: u32) -> Option<Track> {
    let tkhd = child(trak, b"tkhd")?;
    let version = *tkhd.first()?;
    let (id, wh) = if version == 1 { (be32(tkhd, 20)?, 88) } else { (be32(tkhd, 12)?, 76) };
    let display = (be32(tkhd, wh).unwrap_or(0) >> 16, be32(tkhd, wh + 4).unwrap_or(0) >> 16);
    let mdia = child(trak, b"mdia")?;
    let mdhd = child(mdia, b"mdhd")?;
    let (timescale, lang_at) = if *mdhd.first()? == 1 { (be32(mdhd, 20)?, 32) } else { (be32(mdhd, 12)?, 20) };
    let language = be16(mdhd, lang_at).and_then(language_of);
    let hdlr = child(mdia, b"hdlr")?;
    let handler = [*hdlr.get(8)?, *hdlr.get(9)?, *hdlr.get(10)?, *hdlr.get(11)?];
    let stbl = child(child(mdia, b"minf")?, b"stbl")?;

    // the sample entry
    let stsd = child(stbl, b"stsd")?;
    let (entry, entry_payload) = boxes(stsd.get(8..)?).into_iter().next().map(|(k, p)| (k, p.to_vec()))?;

    // edit list: leading empty edits delay the track, the first real edit starts it inside the media
    let mut delay_ticks_movie = 0u64;
    let mut media_start = 0i64;
    if let Some(elst) = child(trak, b"edts").and_then(|e| child(e, b"elst")) {
        let v1 = *elst.first()? == 1;
        let count = be32(elst, 4)? as usize;
        let mut pos = 8;
        for _ in 0..count {
            let (duration, time) = if v1 { (be64(elst, pos)?, be64(elst, pos + 8)? as i64) } else { (be32(elst, pos)? as u64, be32(elst, pos + 4)? as i32 as i64) };
            pos += if v1 { 20 } else { 12 };
            if time == -1 {
                delay_ticks_movie += duration;
            } else {
                media_start = time;
                break;
            }
        }
    }
    let delay_us = if movie_timescale > 0 { delay_ticks_movie * 1_000_000 / movie_timescale as u64 } else { 0 };

    // decode times
    let stts = child(stbl, b"stts")?;
    let mut dts: Vec<u64> = Vec::new();
    let mut deltas: Vec<(u32, u32)> = Vec::new();
    let mut t = 0u64;
    for i in 0..be32(stts, 4)? as usize {
        let (n, d) = (be32(stts, 8 + i * 8)?, be32(stts, 12 + i * 8)?);
        deltas.push((n, d));
        for _ in 0..n {
            dts.push(t);
            t += d as u64;
        }
    }
    let total: u64 = deltas.iter().map(|(n, d)| *n as u64 * *d as u64).sum();
    let delta = if dts.is_empty() { 0.0 } else { total as f64 / dts.len() as f64 };
    // composition offsets
    let mut cts = vec![0i64; dts.len()];
    if let Some(ctts) = child(stbl, b"ctts") {
        let mut at = 0usize;
        for i in 0..be32(ctts, 4)? as usize {
            let (n, o) = (be32(ctts, 8 + i * 8)? as usize, be32(ctts, 12 + i * 8)? as i32 as i64);
            for _ in 0..n {
                if let Some(c) = cts.get_mut(at) {
                    *c = o;
                }
                at += 1;
            }
        }
    }
    // sizes
    let stsz = child(stbl, b"stsz")?;
    let (fixed, count) = (be32(stsz, 4)?, be32(stsz, 8)? as usize);
    let size_of = |i: usize| -> Option<u32> { if fixed != 0 { Some(fixed) } else { be32(stsz, 12 + i * 4) } };
    // chunk offsets
    let (offsets, wide): (&[u8], bool) = match child(stbl, b"stco") {
        Some(c) => (c, false),
        None => (child(stbl, b"co64")?, true),
    };
    let chunks = be32(offsets, 4)? as usize;
    let chunk_offset = |i: usize| -> Option<u64> { if wide { be64(offsets, 8 + i * 8) } else { be32(offsets, 8 + i * 4).map(u64::from) } };
    // samples per chunk
    let stsc = child(stbl, b"stsc")?;
    let runs = be32(stsc, 4)? as usize;
    let mut run: Vec<(u32, u32)> = Vec::new();
    for i in 0..runs {
        run.push((be32(stsc, 8 + i * 12)?, be32(stsc, 12 + i * 12)?));
    }
    // sync samples
    let sync: Option<std::collections::HashSet<u32>> = child(stbl, b"stss").map(|s| (0..be32(s, 4).unwrap_or(0) as usize).filter_map(|i| be32(s, 8 + i * 4)).collect());

    let mut samples = Vec::with_capacity(count.min(dts.len()));
    let mut index = 0usize;
    'chunks: for chunk in 0..chunks {
        let per_chunk = run.iter().rev().find(|(first, _)| *first as usize <= chunk + 1).map(|(_, n)| *n).unwrap_or(1) as usize;
        let mut offset = chunk_offset(chunk)?;
        for _ in 0..per_chunk {
            if index >= count || index >= dts.len() {
                break 'chunks;
            }
            let size = size_of(index)?;
            let ticks = dts[index] as i64 + cts[index] - media_start;
            let pts_us = (ticks.max(0) as u64) * 1_000_000 / timescale.max(1) as u64 + delay_us;
            samples.push(Sample { offset, size, pts_us, sync: sync.as_ref().map_or(true, |s| s.contains(&(index as u32 + 1))) });
            offset += size as u64;
            index += 1;
        }
    }
    Some(Track { id, handler, language, entry, entry_payload, timescale, delta, display, samples })
}

/// The audio codec as the Matroska names the player knows.
fn audio_codec(entry: &[u8; 4]) -> String {
    match entry {
        b"ac-3" => "A_AC3".to_string(),
        b"ec-3" => "A_EAC3".to_string(),
        b"dtsc" | b"dtsh" | b"dtsl" | b"dtse" => "A_DTS".to_string(),
        b"mlpa" => "A_TRUEHD".to_string(),
        b"mp4a" => "A_AAC".to_string(),
        b"fLaC" => "A_FLAC".to_string(),
        b"alac" => "A_ALAC".to_string(),
        other => format!("A_{}", String::from_utf8_lossy(other).trim().to_uppercase()),
    }
}

/// What the first bytes of a sample say about an AC-3 or E-AC-3 track: whether it is E-AC-3 (some files store E-AC-3 under the
/// `ac-3` entry) and, for E-AC-3, the channels. The bitstream id tells them apart: up to 10 is AC-3.
fn sniff_ac3(head: &[u8]) -> Option<(bool, Option<u32>)> {
    if head.len() < 6 || head[0] != 0x0b || head[1] != 0x77 {
        return None;
    }
    if head[5] >> 3 <= 10 {
        return Some((false, None));
    }
    Some((true, Some(ac3_channels((head[4] >> 1) & 7, head[4] & 1 == 1))))
}

/// Channels and sample rate of an audio sample entry; AC-3 and E-AC-3 channels from their configuration box.
fn audio_format(track: &Track) -> (u32, u32) {
    let p = &track.entry_payload;
    let mut channels = be16(p, 16).unwrap_or(0) as u32;
    let rate = be32(p, 24).map(|r| r >> 16).unwrap_or(0);
    let children = p.get(28..).unwrap_or(&[]);
    if let Some(dac3) = child(children, b"dac3") {
        // fscod 2, bsid 5, bsmod 3 | acmod 3, lfeon 1, bit rate 5
        if let Some(b) = dac3.get(1) {
            channels = ac3_channels((b >> 3) & 7, (b >> 2) & 1 == 1);
        }
    } else if let Some(dec3) = child(children, b"dec3") {
        // data_rate 13, num_ind_sub 3; then fscod 2, bsid 5, reserved 1, asvc 1, bsmod 3, acmod 3, lfeon 1
        if let Some(a) = dec3.get(3) {
            channels = ac3_channels((a >> 1) & 7, a & 1 == 1);
        }
    }
    (channels, rate)
}

/// Extracts codec-specific configuration bytes from an MP4 audio sample entry.
fn audio_extra_data(track: &Track) -> Vec<u8> {
    let children = track.entry_payload.get(28..).unwrap_or(&[]);
    match &track.entry {
        b"mp4a" => child(children, b"esds").and_then(parse_esds_dsi).unwrap_or_default(),
        b"fLaC" => child(children, b"dfLa").and_then(|d| d.get(4..)).map(|s| s.to_vec()).unwrap_or_default(),
        b"alac" => child(children, b"alac").and_then(|d| d.get(4..)).map(|s| s.to_vec()).unwrap_or_default(),
        _ => Vec::new(),
    }
}

pub struct Mp4Demuxer<R: Read + Seek> {
    reader: R,
    video: usize,
    tracks: Vec<Track>,
    codec: Codec,
    nal_length_size: usize,
    parameter_sets: Vec<u8>,
    dv: DvHandling,
    duration_us: u64,
    /// Next sample of each track, by position in `tracks`.
    cursor: Vec<usize>,
    audio_track: Option<usize>,
    audio_out: VecDeque<AudioPacket>,
    sub_track: Option<usize>,
    sub_out: VecDeque<SubtitleCue>,
    pending: VecDeque<AccessUnit>,
}

impl<R: Read + Seek> Mp4Demuxer<R> {
    pub fn open(mut reader: R, dv: DvHandling) -> Result<(Mp4Demuxer<R>, VideoInfo)> {
        // find the movie box among the top-level boxes
        let end = reader.seek(SeekFrom::End(0)).map_err(|e| format!("not an MP4 file: {e}"))?;
        let mut pos = 0u64;
        let mut moov: Option<Vec<u8>> = None;
        while pos + 8 <= end {
            reader.seek(SeekFrom::Start(pos)).map_err(|e| e.to_string())?;
            let mut head = [0u8; 16];
            let n = reader.read(&mut head).map_err(|e| e.to_string())?;
            if n < 8 {
                break;
            }
            let (size, header) = match u32::from_be_bytes([head[0], head[1], head[2], head[3]]) {
                0 => (end - pos, 8),
                1 if n >= 16 => (u64::from_be_bytes(head[8..16].try_into().unwrap()), 16),
                s => (s as u64, 8),
            };
            if size < header || pos + size > end + 1 {
                return Err("not an MP4 file: broken box".into());
            }
            if &head[4..8] == b"moov" {
                if size > 256 * 1024 * 1024 {
                    return Err("the MP4 index is too big".into());
                }
                reader.seek(SeekFrom::Start(pos + header)).map_err(|e| e.to_string())?;
                let mut data = vec![0u8; (size - header) as usize];
                reader.read_exact(&mut data).map_err(|e| format!("the MP4 index is cut short: {e}"))?;
                moov = Some(data);
                break;
            }
            pos += size;
        }
        let moov = moov.ok_or("the MP4 file has no index (moov)")?;
        if child(&moov, b"mvex").is_some() {
            return Err("fragmented MP4 files are not supported".into());
        }
        let mvhd = child(&moov, b"mvhd").ok_or("the MP4 file has no movie header")?;
        let (movie_timescale, movie_duration) = if mvhd.first() == Some(&1) { (be32(mvhd, 20).unwrap_or(1000), be64(mvhd, 24).unwrap_or(0)) } else { (be32(mvhd, 12).unwrap_or(1000), be32(mvhd, 16).unwrap_or(0) as u64) };
        let duration_us = movie_duration * 1_000_000 / movie_timescale.max(1) as u64;

        let mut tracks: Vec<Track> = boxes(&moov).into_iter().filter(|(k, _)| k == b"trak").filter_map(|(_, t)| read_track(t, movie_timescale)).collect();
        // the audio tracks of AC-3 and E-AC-3 are named by what their first sample holds
        let mut sniffed: Vec<Option<u32>> = vec![None; tracks.len()];
        for (i, t) in tracks.iter_mut().enumerate() {
            if &t.handler == b"soun" && matches!(&t.entry, b"ac-3" | b"ec-3") {
                if let Some(first) = t.samples.first().copied() {
                    let mut head = [0u8; 8];
                    if reader.seek(SeekFrom::Start(first.offset)).is_ok() && reader.read_exact(&mut head).is_ok() {
                        if let Some((eac3, channels)) = sniff_ac3(&head) {
                            t.entry = if eac3 { *b"ec-3" } else { *b"ac-3" };
                            sniffed[i] = channels;
                        }
                    }
                }
            }
        }
        let video = tracks
            .iter()
            .position(|t| &t.handler == b"vide" && mp4_video_codec(&t.entry).is_some())
            .ok_or("no video track in a format the decoder plays")?;
        let v = &tracks[video];
        let codec = mp4_video_codec(&v.entry).expect("filtered above");
        // the sample entry of a picture: 78 bytes of fixed fields, then the boxes
        let config = v.entry_payload.get(78..).unwrap_or(&[]);
        let (nal_length_size, parameter_sets, bit_depth, chroma) = match codec {
            Codec::Hevc => {
                let private = child(config, b"hvcC").ok_or("the video track has no decoder configuration")?;
                let (n, p) = parse_hvcc(private)?;
                (n, p, hvcc_bit_depth(private), hvcc_chroma(private))
            }
            Codec::H264 | Codec::H264Mvc => {
                let private = child(config, b"avcC").ok_or("the video track has no decoder configuration")?;
                let (n, p) = parse_avcc(private)?;
                let (d, c) = avcc_format(private);
                (n, p, d, c)
            }
            Codec::Av1 => {
                let (d, c) = child(config, b"av1C").map(crate::demux::av1_format).unwrap_or((8, "4:2:0"));
                (0, Vec::new(), d, c)
            }
            Codec::Vp9 => {
                let depth = child(config, b"vpcC").and_then(|b| b.get(6)).map(|&v| (v >> 4) as u32).filter(|&d| d == 8 || d == 10 || d == 12).unwrap_or(8);
                (0, Vec::new(), depth, "4:2:0")
            }
            Codec::Vc1 => {
                // dvc1 box: 7-byte header followed by VC-1 sequence header bytes
                let seq = child(config, b"dvc1").and_then(|b| b.get(7..)).unwrap_or(&[]).to_vec();
                (0, seq, 8, "4:2:0")
            }
            Codec::Mpeg4 | Codec::Mpeg12 => {
                // esds box may carry DecoderSpecificInfo (tag 0x05)
                let extra = child(config, b"esds").and_then(parse_esds_dsi).unwrap_or_default();
                (0, extra, 8, "4:2:0")
            }
            Codec::Wmv3 | Codec::Mjpeg => (0, Vec::new(), 8, "4:2:0"),
        };
        let (fps_num, fps_den) = if v.delta > 0.0 { snap_fps(1_000_000_000, (v.delta * 1e9 / v.timescale.max(1) as f64) as u64) } else { (24000, 1001) };
        // colour: `colr` of type nclx holds primaries and transfer characteristics
        let (mut transfer, mut primaries) = (Transfer::Sdr, None);
        if let Some(colr) = child(config, b"colr") {
            if colr.get(0..4) == Some(b"nclx") {
                match be16(colr, 6) {
                    Some(16) => transfer = Transfer::Pq,
                    Some(18) => transfer = Transfer::Hlg,
                    _ => {}
                }
                primaries = match be16(colr, 4) {
                    Some(9) => Some("Bt2020".to_string()),
                    Some(1) => Some("Bt709".to_string()),
                    _ => None,
                };
            }
        }
        let width = be16(&v.entry_payload, 24).unwrap_or(0) as u32;
        let height = be16(&v.entry_payload, 26).unwrap_or(0) as u32;
        let aspect = if v.display.0 > 0 && v.display.1 > 0 { v.display.0 as f64 / v.display.1 as f64 } else { width as f64 / height.max(1) as f64 };

        let mut audio = Vec::new();
        for (i, t) in tracks.iter().enumerate().filter(|(_, t)| &t.handler == b"soun") {
            let (mut channels, sample_rate) = audio_format(t);
            if let Some(c) = sniffed[i] {
                channels = c;
            }
            audio.push(AudioInfo { track: t.id as u64, codec: audio_codec(&t.entry), channels, sample_rate, language: t.language.clone().or(Some("und".to_string())), name: None, default: audio.is_empty(), dts_ext: Default::default(), codec_private: audio_extra_data(t) });
        }
        let mut subtitles = Vec::new();
        for t in tracks.iter().filter(|t| (&t.handler == b"sbtl" || &t.handler == b"text") && (&t.entry == b"tx3g" || &t.entry == b"text")) {
            subtitles.push(SubtitleInfo {
                track: t.id as u64,
                codec: "S_TEXT/UTF8".to_string(),
                language: t.language.clone(),
                name: None,
                default: subtitles.is_empty(),
                forced: false,
                hearing_impaired: false,
                encoded: false,
            });
        }
        let info = VideoInfo { codec, width, height, aspect, fps_num, fps_den, duration_us, transfer, bit_depth, chroma, primaries, audio, subtitles };
        let cursor = vec![0; tracks.len()];
        Ok((Mp4Demuxer { reader, video, tracks, codec, nal_length_size, parameter_sets, dv, duration_us, cursor, audio_track: None, audio_out: VecDeque::new(), sub_track: None, sub_out: VecDeque::new(), pending: VecDeque::new() }, info))
    }

    /// Chooses the audio track whose packets `take_audio` returns, `None` for no audio.
    pub fn select_audio(&mut self, track: Option<u64>) {
        self.audio_track = track.and_then(|id| self.tracks.iter().position(|t| t.id as u64 == id && &t.handler == b"soun"));
        self.audio_out.clear();
        if let Some(t) = self.audio_track {
            // a track chosen in the middle of the file joins at the time of the video
            let at = self.tracks[self.video].samples.get(self.cursor[self.video]).map(|s| s.pts_us).unwrap_or(0);
            self.cursor[t] = self.tracks[t].samples.partition_point(|s| s.pts_us + 100_000 < at);
        }
    }

    /// Chooses a `tx3g`/`text` timed text subtitle track.
    pub fn select_subtitle(&mut self, track: Option<u64>) {
        self.sub_track = track.and_then(|id| self.tracks.iter().position(|t| t.id as u64 == id && (&t.handler == b"sbtl" || &t.handler == b"text")));
        self.sub_out.clear();
        if let Some(t) = self.sub_track {
            let at = self.tracks[self.video].samples.get(self.cursor[self.video]).map(|s| s.pts_us).unwrap_or(0);
            self.cursor[t] = self.tracks[t].samples.partition_point(|s| s.pts_us + 100_000 < at);
        }
    }

    pub fn subtitle_track(&self) -> Option<u64> {
        self.sub_track.map(|i| self.tracks[i].id as u64)
    }

    pub fn take_subtitles(&mut self) -> Vec<SubtitleCue> {
        self.sub_out.drain(..).collect()
    }

    pub fn take_audio(&mut self) -> Vec<AudioPacket> {
        self.audio_out.drain(..).collect()
    }

    /// Positions the demuxer so that the next access unit is the last keyframe at or before `target_us`; the time of that
    /// keyframe, or `None` when the file ends before the target.
    pub fn seek(&mut self, target_us: u64) -> Result<Option<u64>> {
        self.pending.clear();
        self.audio_out.clear();
        let target_us = if self.duration_us > 0 { target_us.min(self.duration_us.saturating_sub(1_000_000)) } else { target_us };
        let samples = &self.tracks[self.video].samples;
        let start = samples.iter().enumerate().filter(|(_, s)| s.sync && s.pts_us <= target_us).map(|(i, _)| i).last().or_else(|| samples.iter().position(|s| s.sync));
        let Some(start) = start else { return Ok(None) };
        let start_pts = samples[start].pts_us;
        self.cursor[self.video] = start;
        if let Some(t) = self.audio_track {
            self.cursor[t] = self.tracks[t].samples.partition_point(|s| s.pts_us + 100_000 < start_pts);
        }
        if let Some(t) = self.sub_track {
            self.cursor[t] = self.tracks[t].samples.partition_point(|s| s.pts_us + 100_000 < start_pts);
        }
        self.sub_out.clear();
        Ok(Some(start_pts))
    }

    pub fn next_access_unit(&mut self) -> Result<Option<AccessUnit>> {
        if let Some(au) = self.pending.pop_front() {
            return Ok(Some(au));
        }
        loop {
            // the sample of the video, chosen audio, and chosen subtitle track that is first in the file
            let mut next: Option<(usize, u64)> = None;
            for t in [Some(self.video), self.audio_track, self.sub_track].into_iter().flatten() {
                if let Some(s) = self.tracks[t].samples.get(self.cursor[t]) {
                    if next.map_or(true, |(_, o)| s.offset < o) {
                        next = Some((t, s.offset));
                    }
                }
            }
            let Some((t, _)) = next else { return Ok(None) };
            let sample = self.tracks[t].samples[self.cursor[t]];
            self.cursor[t] += 1;
            self.reader.seek(SeekFrom::Start(sample.offset)).map_err(|e| format!("read error: {e}"))?;
            let mut data = vec![0u8; sample.size as usize];
            self.reader.read_exact(&mut data).map_err(|e| format!("read error: {e}"))?;
            if Some(t) == self.audio_track {
                self.audio_out.push_back(AudioPacket { pts_us: sample.pts_us, data });
                continue;
            }
            if Some(t) == self.sub_track {
                if data.len() >= 2 {
                    let text_len = u16::from_be_bytes([data[0], data[1]]) as usize;
                    let text = data
                        .get(2..2 + text_len)
                        .and_then(|b| std::str::from_utf8(b).ok())
                        .map(|s| s.trim().to_string())
                        .unwrap_or_default();
                    let next_pts = self.tracks[t].samples.get(self.cursor[t]).map(|s| s.pts_us);
                    let end_us = next_pts.filter(|&p| p > sample.pts_us).unwrap_or(sample.pts_us + 4_000_000);
                    if !text.is_empty() {
                        self.sub_out.push_back(SubtitleCue { start_us: sample.pts_us, end_us, text, image: None });
                    }
                }
                continue;
            }
            let (data, keyframe, dv_rpu, dv_el) = match self.codec {
                Codec::Hevc => to_annex_b(&data, self.nal_length_size, &self.parameter_sets, self.dv)?,
                Codec::H264 | Codec::H264Mvc => {
                    let keyframe = h264_keyframe(&data, self.nal_length_size);
                    (h264_annex_b(&data, self.nal_length_size, &self.parameter_sets)?, keyframe, false, false)
                }
                Codec::Vp9 => (crate::codec_frame::vp9_frame_aml(&data), sample.sync || crate::demux::vp9_keyframe(&data), false, false),
                Codec::Av1 => (crate::codec_frame::av1_frame_aml(&data), sample.sync, false, false),
                Codec::Vc1 => (crate::codec_frame::wvc1_frame_aml(&data, &self.parameter_sets, sample.sync), sample.sync, false, false),
                Codec::Mpeg4 => (crate::codec_frame::mpeg4_frame_aml(&data, &self.parameter_sets, sample.sync), sample.sync, false, false),
                Codec::Mpeg12 | Codec::Mjpeg | Codec::Wmv3 => (data, sample.sync, false, false),
            };
            return Ok(Some(AccessUnit { pts_us: sample.pts_us, keyframe, dv_rpu, dv_el, data }));
        }
    }
}

fn mp4_video_codec(entry: &[u8; 4]) -> Option<Codec> {
    match entry {
        b"hvc1" | b"hev1" | b"dvh1" | b"dvhe" => Some(Codec::Hevc),
        b"avc1" | b"avc3" => Some(Codec::H264),
        b"vp09" => Some(Codec::Vp9),
        b"av01" => Some(Codec::Av1),
        b"mp4v" => Some(Codec::Mpeg4),
        b"vc-1" => Some(Codec::Vc1),
        b"mp2v" | b"m2v1" => Some(Codec::Mpeg12),
        b"mjpa" | b"mjpb" | b"jpeg" => Some(Codec::Mjpeg),
        _ => None,
    }
}

/// Extracts the DecoderSpecificInfo (MPEG-4 descriptor tag 0x05) payload from an `esds` FullBox.
fn parse_esds_dsi(esds: &[u8]) -> Option<Vec<u8>> {
    // skip 4-byte version/flags; scan for tag 0x05 preceded by DecoderConfigDescriptor (0x04)
    let mut i = 4usize;
    while i + 2 < esds.len() {
        let tag = esds[i];
        i += 1;
        let mut len = 0usize;
        for _ in 0..4 {
            if i >= esds.len() {
                return None;
            }
            let b = esds[i];
            i += 1;
            len = (len << 7) | (b & 0x7f) as usize;
            if (b & 0x80) == 0 {
                break;
            }
        }
        match tag {
            0x03 => {
                // ES_Descriptor: skip 2-byte ES_ID + 1-byte flags (+ optional fields)
                if i + 3 > esds.len() {
                    return None;
                }
                let flags = esds[i + 2];
                i += 3;
                if (flags & 0x80) != 0 { i += 2; }
                if (flags & 0x40) != 0 { i += 1 + *esds.get(i)? as usize; }
                if (flags & 0x20) != 0 { i += 2; }
            }
            0x04 => {
                // DecoderConfigDescriptor: 13-byte fixed header, then child descriptors
                i += 13;
            }
            0x05 => {
                return esds.get(i..i + len).map(|s| s.to_vec());
            }
            _ => i += len,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn clip(name: &str) -> Vec<u8> {
        std::fs::read(format!("{}/tests/{name}", env!("CARGO_MANIFEST_DIR"))).expect("fixture")
    }

    #[test]
    fn the_language_code_is_three_letters_and_undetermined_is_none() {
        assert_eq!(language_of(0x15c7).as_deref(), Some("eng"));
        assert_eq!(language_of(0x55c4), None);
    }

    #[test]
    fn ac3_channels_follow_the_audio_coding_mode() {
        assert_eq!(ac3_channels(7, true), 6);
        assert_eq!(ac3_channels(2, false), 2);
        assert_eq!(ac3_channels(1, false), 1);
    }

    #[test]
    fn hevc_in_mp4_gives_annex_b_units_with_keyframes_and_the_audio_of_the_track() {
        let (mut d, info) = Mp4Demuxer::open(Cursor::new(clip("hdr10-audio.mp4")), DvHandling::Drop).unwrap();
        assert_eq!((info.codec, info.width, info.height), (Codec::Hevc, 640, 360));
        assert!(!info.audio.is_empty(), "the audio tracks are listed");
        d.select_audio(Some(info.audio[0].track));
        let first = d.next_access_unit().unwrap().unwrap();
        assert!(first.keyframe && first.data.starts_with(&[0, 0, 0, 1]));
        let mut units = 1;
        let mut audio = d.take_audio().len();
        let mut last = first.pts_us;
        while let Some(au) = d.next_access_unit().unwrap() {
            units += 1;
            audio += d.take_audio().len();
            assert!(au.pts_us + 1_000_000 > last, "times do not jump back");
            last = last.max(au.pts_us);
        }
        assert!(units > 20 && audio > 20, "{units} pictures, {audio} audio packets");
    }

    #[test]
    fn the_mp4_reads_the_same_pictures_as_the_matroska_file_it_was_made_from() {
        let (mut mkv, info_mkv) = crate::demux::VideoDemuxer::open(Cursor::new(clip("hdr10-audio.mkv")), DvHandling::Drop).unwrap();
        let (mut mp4, info_mp4) = Mp4Demuxer::open(Cursor::new(clip("hdr10-audio.mp4")), DvHandling::Drop).unwrap();
        assert_eq!((info_mkv.width, info_mkv.height, info_mkv.fps_num), (info_mp4.width, info_mp4.height, info_mp4.fps_num));
        let (mut a, mut b) = (0, 0);
        while mkv.next_access_unit().unwrap().is_some() {
            a += 1;
        }
        while mp4.next_access_unit().unwrap().is_some() {
            b += 1;
        }
        assert_eq!(a, b);
    }

    #[test]
    fn a_seek_lands_on_a_keyframe_at_or_before_the_target() {
        let (mut d, _) = Mp4Demuxer::open(Cursor::new(clip("h264.mp4")), DvHandling::Drop).unwrap();
        let start = d.seek(1_000_000).unwrap().unwrap();
        assert!(start <= 1_000_000);
        let au = d.next_access_unit().unwrap().unwrap();
        assert!(au.keyframe && au.pts_us == start);
    }

    #[test]
    fn h264_in_mp4_has_parameter_sets_in_front_of_keyframes() {
        let (mut d, info) = Mp4Demuxer::open(Cursor::new(clip("h264.mp4")), DvHandling::Drop).unwrap();
        assert_eq!((info.codec, info.width, info.height), (Codec::H264, 320, 240));
        let au = d.next_access_unit().unwrap().unwrap();
        assert!(au.keyframe && au.data[4] & 0x1f == 7);
    }

    #[test]
    fn a_file_that_is_not_mp4_is_refused_with_a_reason() {
        assert!(Mp4Demuxer::open(Cursor::new(clip("hdr10.mkv")), DvHandling::Drop).is_err());
    }

    #[test]
    fn e_ac3_stored_as_ac3_is_found_by_its_bitstream_id() {
        let eac3 = std::fs::read(format!("{}/tests/tone.eac3", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let ac3 = std::fs::read(format!("{}/tests/tone.ac3", env!("CARGO_MANIFEST_DIR"))).unwrap();
        assert_eq!(sniff_ac3(&eac3[..8]), Some((true, Some(6))));
        assert_eq!(sniff_ac3(&ac3[..8]), Some((false, None)));
        assert_eq!(sniff_ac3(&[0, 1, 2, 3, 4, 5]), None);
    }

    #[test]
    fn the_audio_tracks_of_the_mp4_are_named_by_codec() {
        let (_, info) = Mp4Demuxer::open(Cursor::new(clip("hdr10-audio.mp4")), DvHandling::Drop).unwrap();
        assert_eq!(info.audio.iter().map(|a| a.codec.as_str()).collect::<Vec<_>>(), ["A_AC3", "A_EAC3"]);
        assert!(info.audio.iter().all(|a| a.channels == 6 && a.sample_rate == 48000), "{:?}", info.audio);
    }

    /// A real file's index, for a look by hand: `LUMON_TEST_MP4=/path cargo test real_mp4 -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_mp4() {
        let Ok(path) = std::env::var("LUMON_TEST_MP4") else { return };
        let (mut d, info) = Mp4Demuxer::open(std::fs::File::open(path).unwrap(), DvHandling::Keep).unwrap();
        eprintln!("{:?} {}x{} {}/{} {} ms {:?}", info.codec, info.width, info.height, info.fps_num, info.fps_den, info.duration_us / 1000, info.audio);
        for t in d.tracks.iter().filter(|t| &t.handler == b"soun") {
            eprintln!("audio track {} {:?} samples {} first at {:?}", t.id, String::from_utf8_lossy(&t.entry), t.samples.len(), t.samples.first());
        }
        eprintln!("video samples {} audio tracks {}", d.tracks[d.video].samples.len(), info.audio.len());
        let seek = d.seek(1_800_000_000).unwrap();
        eprintln!("seek 30 min -> {seek:?}");
    }
}
