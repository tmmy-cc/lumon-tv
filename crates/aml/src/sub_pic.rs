//! Bitmap subtitle decoders for Blu-ray PGS (`S_HDMV/PGS`), DVD VobSub (`S_VOBSUB`),
//! and DVB subtitles (`S_DVBSUB`, ETSI EN 300 743), plus minimal RGBA8 PNG encoding so the
//! web UI can composite them at exact coordinates over video.

use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

static NEXT_IMAGE_ID: AtomicU64 = AtomicU64::new(1);

/// One decoded bitmap subtitle ready for display over the video frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleImage {
    pub id: u64,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub canvas_w: u32,
    pub canvas_h: u32,
    pub png: Arc<Vec<u8>>,
}

/// Metadata sent over `/api/player` without the PNG bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleImageMeta {
    pub id: u64,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub canvas_w: u32,
    pub canvas_h: u32,
}

impl SubtitleImage {
    pub fn meta(&self) -> SubtitleImageMeta {
        SubtitleImageMeta {
            id: self.id,
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
            canvas_w: self.canvas_w,
            canvas_h: self.canvas_h,
        }
    }
}

/// Decompresses a zlib-compressed Matroska subtitle block (ContentCompAlgo = 0).
pub fn zlib_decompress(data: &[u8]) -> Option<Vec<u8>> {
    let mut decoder = ZlibDecoder::new(data);
    let mut out = Vec::new();
    decoder.read_to_end(&mut out).ok()?;
    Some(out)
}

/// Encodes an RGBA8 image (`width * height * 4` bytes) into a standard PNG byte stream.
pub fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let expected = width as usize * height as usize * 4;
    if width == 0 || height == 0 || rgba.len() < expected {
        return Vec::new();
    }
    let mut raw = Vec::with_capacity(height as usize * (1 + width as usize * 4));
    let stride = width as usize * 4;
    for row in 0..height as usize {
        raw.push(0); // filter type 0 (None)
        raw.extend_from_slice(&rgba[row * stride..(row + 1) * stride]);
    }
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
    let _ = enc.write_all(&raw);
    let compressed = enc.finish().unwrap_or_default();

    let mut out = Vec::with_capacity(64 + compressed.len());
    out.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    write_png_chunk(&mut out, b"IHDR", &ihdr);
    write_png_chunk(&mut out, b"IDAT", &compressed);
    write_png_chunk(&mut out, b"IEND", &[]);
    out
}

fn write_png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32(kind, data);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn crc32(kind: &[u8; 4], data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in kind.iter().chain(data.iter()) {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if (crc & 1) != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// Converts PGS YCbCr + Alpha to RGBA8 (BT.709 for HD >= 720p, BT.601 for SD).
fn ycbcr_to_rgba(y: u8, cr: u8, cb: u8, a: u8, hd: bool) -> [u8; 4] {
    let yf = 1.164 * (y as f32 - 16.0);
    let cbf = cb as f32 - 128.0;
    let crf = cr as f32 - 128.0;
    let (r, g, b) = if hd {
        (yf + 1.793 * crf, yf - 0.213 * cbf - 0.533 * crf, yf + 2.112 * cbf)
    } else {
        (yf + 1.596 * crf, yf - 0.392 * cbf - 0.813 * crf, yf + 2.017 * cbf)
    };
    [r.round().clamp(0.0, 255.0) as u8, g.round().clamp(0.0, 255.0) as u8, b.round().clamp(0.0, 255.0) as u8, a]
}

// ---------------------------------------------------------------------------
// Blu-ray PGS (S_HDMV/PGS) decoder
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct PgsObject {
    width: u16,
    height: u16,
    rle: Vec<u8>,
}

#[derive(Clone)]
struct PgsCompObj {
    object_id: u16,
    x: u16,
    y: u16,
}

#[derive(Default)]
struct PgsPcs {
    video_w: u16,
    video_h: u16,
    palette_id: u8,
    objects: Vec<PgsCompObj>,
}

/// Stateful Blu-ray PGS decoder (persists palettes/objects across display sets within an epoch).
#[derive(Default)]
pub struct PgsDecoder {
    palettes: HashMap<u8, [[u8; 4]; 256]>,
    objects: HashMap<u16, PgsObject>,
    pcs: Option<PgsPcs>,
}

/// Result of feeding one PGS Matroska block: either a new bitmap to show or a clear signal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PgsEvent {
    Show(SubtitleImage),
    Clear,
}

impl PgsDecoder {
    pub fn reset(&mut self) {
        self.palettes.clear();
        self.objects.clear();
        self.pcs = None;
    }

    /// Feeds one Matroska PGS block (concatenated `[type: u8, len: u16 BE, payload]` segments).
    pub fn feed(&mut self, data: &[u8]) -> Vec<PgsEvent> {
        let mut events = Vec::new();
        let mut pos = 0;
        while pos + 3 <= data.len() {
            let seg_type = data[pos];
            let seg_len = u16::from_be_bytes([data[pos + 1], data[pos + 2]]) as usize;
            pos += 3;
            let Some(payload) = data.get(pos..pos + seg_len) else { break };
            pos += seg_len;
            match seg_type {
                0x14 => self.parse_pds(payload),
                0x15 => self.parse_ods(payload),
                0x16 => self.parse_pcs(payload),
                0x17 => {} // WDS
                0x80 => {
                    if let Some(ev) = self.commit_display_set() {
                        events.push(ev);
                    }
                }
                _ => {}
            }
        }
        events
    }

    fn parse_pcs(&mut self, p: &[u8]) {
        if p.len() < 11 {
            return;
        }
        let video_w = u16::from_be_bytes([p[0], p[1]]);
        let video_h = u16::from_be_bytes([p[2], p[3]]);
        let comp_state = p[7];
        // Epoch Start (0x80) resets palettes and objects.
        if comp_state == 0x80 {
            self.palettes.clear();
            self.objects.clear();
        }
        let palette_id = p[9];
        let count = p[10] as usize;
        let mut objects = Vec::with_capacity(count);
        let mut off = 11;
        for _ in 0..count {
            if off + 8 > p.len() {
                break;
            }
            let object_id = u16::from_be_bytes([p[off], p[off + 1]]);
            let cropped = p[off + 3];
            let x = u16::from_be_bytes([p[off + 4], p[off + 5]]);
            let y = u16::from_be_bytes([p[off + 6], p[off + 7]]);
            off += 8;
            if (cropped & 0x40) != 0 {
                off = off.saturating_add(8);
            }
            objects.push(PgsCompObj { object_id, x, y });
        }
        self.pcs = Some(PgsPcs { video_w, video_h, palette_id, objects });
    }

    fn parse_pds(&mut self, p: &[u8]) {
        if p.len() < 2 {
            return;
        }
        let palette_id = p[0];
        let hd = self.pcs.as_ref().is_none_or(|pcs| pcs.video_h >= 720);
        let entry = self.palettes.entry(palette_id).or_insert([[0, 0, 0, 0]; 256]);
        for chunk in p[2..].chunks_exact(5) {
            entry[chunk[0] as usize] = ycbcr_to_rgba(chunk[1], chunk[2], chunk[3], chunk[4], hd);
        }
    }

    fn parse_ods(&mut self, p: &[u8]) {
        if p.len() < 4 {
            return;
        }
        let object_id = u16::from_be_bytes([p[0], p[1]]);
        let seq = p[3];
        if (seq & 0x80) != 0 {
            if p.len() < 11 {
                return;
            }
            let width = u16::from_be_bytes([p[7], p[8]]);
            let height = u16::from_be_bytes([p[9], p[10]]);
            self.objects.insert(object_id, PgsObject { width, height, rle: p[11..].to_vec() });
        } else if let Some(obj) = self.objects.get_mut(&object_id) {
            obj.rle.extend_from_slice(&p[4..]);
        }
    }

    fn commit_display_set(&mut self) -> Option<PgsEvent> {
        let pcs = self.pcs.take()?;
        if pcs.objects.is_empty() {
            return Some(PgsEvent::Clear);
        }
        let palette = self.palettes.get(&pcs.palette_id)?;
        let canvas_w = pcs.video_w.max(1) as u32;
        let canvas_h = pcs.video_h.max(1) as u32;

        // Compute tight bounding box across all active composition objects.
        let mut min_x = u32::MAX;
        let mut min_y = u32::MAX;
        let mut max_x = 0u32;
        let mut max_y = 0u32;
        let mut valid = Vec::new();
        for co in &pcs.objects {
            if let Some(obj) = self.objects.get(&co.object_id) {
                if obj.width > 0 && obj.height > 0 {
                    let x0 = co.x as u32;
                    let y0 = co.y as u32;
                    let x1 = (x0 + obj.width as u32).min(canvas_w);
                    let y1 = (y0 + obj.height as u32).min(canvas_h);
                    if x1 > x0 && y1 > y0 {
                        min_x = min_x.min(x0);
                        min_y = min_y.min(y0);
                        max_x = max_x.max(x1);
                        max_y = max_y.max(y1);
                        valid.push((x0, y0, obj));
                    }
                }
            }
        }
        if valid.is_empty() || max_x <= min_x || max_y <= min_y {
            return Some(PgsEvent::Clear);
        }
        let out_w = max_x - min_x;
        let out_h = max_y - min_y;
        let mut rgba = vec![0u8; out_w as usize * out_h as usize * 4];
        for (ox, oy, obj) in valid {
            let indices = decode_pgs_rle(&obj.rle, obj.width as usize, obj.height as usize);
            let w = obj.width as usize;
            let h = obj.height as usize;
            for row in 0..h {
                let dy = (oy as usize + row).saturating_sub(min_y as usize);
                if dy >= out_h as usize {
                    break;
                }
                for col in 0..w {
                    let dx = (ox as usize + col).saturating_sub(min_x as usize);
                    if dx >= out_w as usize {
                        break;
                    }
                    let px = palette[indices[row * w + col] as usize];
                    if px[3] > 0 {
                        let dst = (dy * out_w as usize + dx) * 4;
                        rgba[dst..dst + 4].copy_from_slice(&px);
                    }
                }
            }
        }
        let png = encode_rgba_png(out_w, out_h, &rgba);
        if png.is_empty() {
            return None;
        }
        Some(PgsEvent::Show(SubtitleImage {
            id: NEXT_IMAGE_ID.fetch_add(1, Ordering::Relaxed),
            x: min_x,
            y: min_y,
            width: out_w,
            height: out_h,
            canvas_w,
            canvas_h,
            png: Arc::new(png),
        }))
    }
}

/// Decodes PGS RLE pixel indices into a `width * height` buffer.
pub fn decode_pgs_rle(rle: &[u8], width: usize, height: usize) -> Vec<u8> {
    let mut out = vec![0u8; width * height];
    let mut x = 0usize;
    let mut y = 0usize;
    let mut i = 0usize;
    while i < rle.len() && y < height {
        let b = rle[i];
        i += 1;
        if b != 0 {
            if x < width {
                out[y * width + x] = b;
            }
            x += 1;
        } else {
            let Some(&b2) = rle.get(i) else { break };
            i += 1;
            if b2 == 0 {
                // End of line
                x = 0;
                y += 1;
            } else {
                let flag_long = (b2 & 0x40) != 0;
                let flag_color = (b2 & 0x80) != 0;
                let count = if flag_long {
                    let Some(&b3) = rle.get(i) else { break };
                    i += 1;
                    (((b2 & 0x3F) as usize) << 8) | b3 as usize
                } else {
                    (b2 & 0x3F) as usize
                };
                let color = if flag_color {
                    let Some(&c) = rle.get(i) else { break };
                    i += 1;
                    c
                } else {
                    0
                };
                let end_x = (x + count).min(width);
                if color != 0 {
                    for px in &mut out[y * width + x..y * width + end_x] {
                        *px = color;
                    }
                }
                x += count;
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// DVD VobSub (S_VOBSUB) decoder
// ---------------------------------------------------------------------------

/// DVD VobSub (`S_VOBSUB`) decoder configured from Matroska `CodecPrivate` (`size:` + `palette:`).
#[derive(Debug, Clone)]
pub struct VobSubDecoder {
    canvas_w: u32,
    canvas_h: u32,
    palette: [[u8; 3]; 16],
}

impl Default for VobSubDecoder {
    fn default() -> Self {
        Self {
            canvas_w: 720,
            canvas_h: 576,
            palette: [[0, 0, 0], [255, 255, 255], [128, 128, 128], [240, 240, 240], [0, 0, 0], [255, 255, 255], [0, 0, 0], [255, 255, 255], [0, 0, 0], [255, 255, 255], [0, 0, 0], [255, 255, 255], [0, 0, 0], [255, 255, 255], [0, 0, 0], [255, 255, 255]],
        }
    }
}

impl VobSubDecoder {
    pub fn from_codec_private(private: &[u8]) -> Self {
        let mut dec = Self::default();
        let text = String::from_utf8_lossy(private);
        for line in text.lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("size:") {
                if let Some((w, h)) = rest.trim().split_once('x') {
                    if let (Ok(w), Ok(h)) = (w.trim().parse::<u32>(), h.trim().parse::<u32>()) {
                        if w > 0 && h > 0 {
                            dec.canvas_w = w;
                            dec.canvas_h = h;
                        }
                    }
                }
            } else if let Some(rest) = line.strip_prefix("palette:") {
                for (idx, hex) in rest.split(',').take(16).enumerate() {
                    let h = hex.trim();
                    if h.len() == 6 {
                        if let Ok(v) = u32::from_str_radix(h, 16) {
                            dec.palette[idx] = [((v >> 16) & 0xFF) as u8, ((v >> 8) & 0xFF) as u8, (v & 0xFF) as u8];
                        }
                    }
                }
            }
        }
        dec
    }

    /// Decodes a DVD SPU packet into `(SubtitleImage, duration_us)`.
    pub fn decode(&self, spu: &[u8]) -> Option<(SubtitleImage, u64)> {
        if spu.len() < 4 {
            return None;
        }
        let ctrl_off = u16::from_be_bytes([spu[2], spu[3]]) as usize;
        if ctrl_off >= spu.len() {
            return None;
        }
        let mut colors = [0usize; 4];
        let mut alphas = [0u8; 4];
        let mut rect = (0u32, 0u32, 0u32, 0u32); // x1, x2, y1, y2
        let mut field_off = (0usize, 0usize);
        let mut duration_us = 4_000_000u64;

        let mut seq = ctrl_off;
        for _ in 0..8 {
            if seq + 4 > spu.len() {
                break;
            }
            let delay = u16::from_be_bytes([spu[seq], spu[seq + 1]]) as u64;
            let next_seq = u16::from_be_bytes([spu[seq + 2], spu[seq + 3]]) as usize;
            let mut p = seq + 4;
            while p < spu.len() {
                let cmd = spu[p];
                p += 1;
                match cmd {
                    0x00 | 0x01 => {}
                    0x02 => {
                        if delay > 0 {
                            duration_us = delay * 1024 * 1_000_000 / 90_000;
                        }
                    }
                    0x03 if p + 2 <= spu.len() => {
                        colors = [(spu[p + 1] & 0x0F) as usize, (spu[p + 1] >> 4) as usize, (spu[p] & 0x0F) as usize, (spu[p] >> 4) as usize];
                        p += 2;
                    }
                    0x04 if p + 2 <= spu.len() => {
                        let scale = |n: u8| n.saturating_mul(17);
                        alphas = [scale(spu[p + 1] & 0x0F), scale(spu[p + 1] >> 4), scale(spu[p] & 0x0F), scale(spu[p] >> 4)];
                        p += 2;
                    }
                    0x05 if p + 6 <= spu.len() => {
                        let x1 = ((spu[p] as u32) << 4) | ((spu[p + 1] as u32) >> 4);
                        let x2 = (((spu[p + 1] & 0x0F) as u32) << 8) | (spu[p + 2] as u32);
                        let y1 = ((spu[p + 3] as u32) << 4) | ((spu[p + 4] as u32) >> 4);
                        let y2 = (((spu[p + 4] & 0x0F) as u32) << 8) | (spu[p + 5] as u32);
                        rect = (x1, x2, y1, y2);
                        p += 6;
                    }
                    0x06 if p + 4 <= spu.len() => {
                        field_off = (u16::from_be_bytes([spu[p], spu[p + 1]]) as usize, u16::from_be_bytes([spu[p + 2], spu[p + 3]]) as usize);
                        p += 4;
                    }
                    0xFF => break,
                    _ => break,
                }
            }
            if next_seq == seq || next_seq >= spu.len() {
                break;
            }
            seq = next_seq;
        }
        let (x1, x2, y1, y2) = rect;
        if x2 < x1 || y2 < y1 {
            return None;
        }
        let w = (x2 - x1 + 1) as usize;
        let h = (y2 - y1 + 1) as usize;
        if w == 0 || h == 0 || w > 4096 || h > 2160 {
            return None;
        }
        let mut rgba = vec![0u8; w * h * 4];
        let mut decode_field = |start_off: usize, start_row: usize| {
            let mut nib = NibbleReader { data: spu, pos: start_off * 2 };
            let mut row = start_row;
            while row < h && nib.pos / 2 < ctrl_off {
                let mut col = 0usize;
                while col < w && nib.pos / 2 < ctrl_off {
                    let Some((run, color_idx)) = decode_vobsub_rle(&mut nib) else { break };
                    let count = if run == 0 { w - col } else { run.min(w - col) };
                    let rgb = self.palette[colors[color_idx] & 0x0F];
                    let a = alphas[color_idx];
                    if a > 0 {
                        for dx in col..col + count {
                            let dst = (row * w + dx) * 4;
                            rgba[dst] = rgb[0];
                            rgba[dst + 1] = rgb[1];
                            rgba[dst + 2] = rgb[2];
                            rgba[dst + 3] = a;
                        }
                    }
                    col += count;
                }
                nib.align_byte();
                row += 2;
            }
        };
        if field_off.0 > 0 {
            decode_field(field_off.0, 0);
        }
        if field_off.1 > 0 {
            decode_field(field_off.1, 1);
        }
        let png = encode_rgba_png(w as u32, h as u32, &rgba);
        if png.is_empty() {
            return None;
        }
        Some((
            SubtitleImage {
                id: NEXT_IMAGE_ID.fetch_add(1, Ordering::Relaxed),
                x: x1,
                y: y1,
                width: w as u32,
                height: h as u32,
                canvas_w: self.canvas_w,
                canvas_h: self.canvas_h,
                png: Arc::new(png),
            },
            duration_us,
        ))
    }
}

struct NibbleReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl NibbleReader<'_> {
    fn next(&mut self) -> Option<u8> {
        let byte = *self.data.get(self.pos / 2)?;
        let v = if (self.pos & 1) == 0 { byte >> 4 } else { byte & 0x0F };
        self.pos += 1;
        Some(v)
    }

    fn align_byte(&mut self) {
        if (self.pos & 1) != 0 {
            self.pos += 1;
        }
    }
}

fn decode_vobsub_rle(r: &mut NibbleReader<'_>) -> Option<(usize, usize)> {
    let mut v = r.next()? as u16;
    if v < 4 {
        v = (v << 4) | r.next()? as u16;
        if v < 16 {
            v = (v << 4) | r.next()? as u16;
            if v < 64 {
                v = (v << 4) | r.next()? as u16;
            }
        }
    }
    Some(((v >> 2) as usize, (v & 3) as usize))
}

// ---------------------------------------------------------------------------------------------------------------
// DVB Subtitles (ETSI EN 300 743, S_DVBSUB)

struct DvbRegion {
    width: u16,
    height: u16,
    depth: u8, // 1=2bit, 2=4bit, 3=8bit
    clut_id: u8,
    pixels: Vec<u8>,
    objects: Vec<(u16, u16, u16)>, // (object_id, x, y)
}

/// Stateful decoder for ETSI EN 300 743 DVB bitmap subtitle streams (`S_DVBSUB`).
pub struct DvbSubDecoder {
    canvas_w: u32,
    canvas_h: u32,
    page_regions: Vec<(u8, u16, u16)>, // (region_id, x, y)
    regions: HashMap<u8, DvbRegion>,
    cluts: HashMap<u8, [[u8; 4]; 256]>,
}

impl Default for DvbSubDecoder {
    fn default() -> Self {
        Self {
            canvas_w: 720,
            canvas_h: 576,
            page_regions: Vec::new(),
            regions: HashMap::new(),
            cluts: HashMap::new(),
        }
    }
}

impl DvbSubDecoder {
    pub fn reset(&mut self) {
        self.page_regions.clear();
        self.regions.clear();
        self.cluts.clear();
    }

    /// Feeds a DVB subtitle packet (PES payload after optional 0x20 0x00 header or raw segments).
    pub fn feed(&mut self, mut data: &[u8]) -> Vec<PgsEvent> {
        // PES DVB subtitle packets start with data_identifier=0x20, subtitle_stream_id=0x00
        if data.len() >= 2 && data[0] == 0x20 && data[1] == 0x00 {
            data = &data[2..];
        }
        let mut events = Vec::new();
        let mut pos = 0usize;
        while pos + 6 <= data.len() {
            if data[pos] != 0x0F {
                pos += 1;
                continue;
            }
            let seg_type = data[pos + 1];
            let seg_len = u16::from_be_bytes([data[pos + 4], data[pos + 5]]) as usize;
            pos += 6;
            if pos + seg_len > data.len() {
                break;
            }
            let payload = &data[pos..pos + seg_len];
            pos += seg_len;
            match seg_type {
                0x14 => self.parse_dds(payload),
                0x10 => self.parse_pcs(payload),
                0x11 => self.parse_rcs(payload),
                0x12 => self.parse_cds(payload),
                0x13 => self.parse_ods(payload),
                0x80 => {
                    if let Some(ev) = self.compose() {
                        events.push(ev);
                    }
                }
                _ => {}
            }
        }
        events
    }

    fn parse_dds(&mut self, p: &[u8]) {
        if p.len() >= 5 {
            self.canvas_w = u16::from_be_bytes([p[1], p[2]]) as u32 + 1;
            self.canvas_h = u16::from_be_bytes([p[3], p[4]]) as u32 + 1;
        }
    }

    fn parse_pcs(&mut self, p: &[u8]) {
        if p.len() < 2 {
            return;
        }
        let state = (p[1] >> 2) & 0x03;
        if state == 1 || state == 2 {
            // Acquisition point or mode change resets regions
            self.regions.clear();
        }
        self.page_regions.clear();
        let mut off = 2usize;
        while off + 6 <= p.len() {
            let rid = p[off];
            let x = u16::from_be_bytes([p[off + 2], p[off + 3]]);
            let y = u16::from_be_bytes([p[off + 4], p[off + 5]]);
            self.page_regions.push((rid, x, y));
            off += 6;
        }
    }

    fn parse_rcs(&mut self, p: &[u8]) {
        if p.len() < 10 {
            return;
        }
        let rid = p[0];
        let fill_flag = (p[1] & 0x08) != 0;
        let width = u16::from_be_bytes([p[2], p[3]]);
        let height = u16::from_be_bytes([p[4], p[5]]);
        let depth = (p[6] >> 2) & 0x07;
        let clut_id = p[7];
        let fill_idx = match depth {
            1 => (p[9] >> 2) & 0x03,
            2 => (p[9] >> 4) & 0x0F,
            _ => p[8],
        };
        let total = width as usize * height as usize;
        let region = self.regions.entry(rid).or_insert_with(|| DvbRegion {
            width,
            height,
            depth,
            clut_id,
            pixels: vec![0; total],
            objects: Vec::new(),
        });
        region.width = width;
        region.height = height;
        region.depth = depth;
        region.clut_id = clut_id;
        if region.pixels.len() != total {
            region.pixels.resize(total, 0);
        }
        if fill_flag {
            region.pixels.fill(fill_idx);
        }
        region.objects.clear();
        let mut off = 10usize;
        while off + 6 <= p.len() {
            let obj_id = u16::from_be_bytes([p[off], p[off + 1]]);
            let obj_type = (p[off + 2] >> 6) & 0x03;
            let ox = u16::from_be_bytes([p[off + 2] & 0x0F, p[off + 3]]);
            let oy = u16::from_be_bytes([p[off + 4] & 0x0F, p[off + 5]]);
            off += 6;
            if obj_type == 1 || obj_type == 2 {
                off += 2; // character foreground/background pixel codes
            }
            region.objects.push((obj_id, ox, oy));
        }
    }

    fn parse_cds(&mut self, p: &[u8]) {
        if p.len() < 2 {
            return;
        }
        let clut_id = p[0];
        let clut = self.cluts.entry(clut_id).or_insert_with(default_dvb_clut);
        let mut off = 2usize;
        while off + 2 <= p.len() {
            let entry_id = p[off] as usize;
            let flags = p[off + 1];
            let full_range = (flags & 0x01) != 0;
            off += 2;
            let (y, cr, cb, t) = if full_range {
                if off + 4 > p.len() {
                    break;
                }
                let v = (p[off], p[off + 1], p[off + 2], p[off + 3]);
                off += 4;
                v
            } else {
                if off + 2 > p.len() {
                    break;
                }
                let a = p[off];
                let b = p[off + 1];
                off += 2;
                (
                    a & 0xFC,
                    ((a & 0x03) << 6) | ((b & 0xC0) >> 2),
                    (b & 0x3C) << 2,
                    (b & 0x03) * 85,
                )
            };
            let alpha = 255u8.saturating_sub(t);
            clut[entry_id] = ycbcr_to_rgba(y, cr, cb, alpha, self.canvas_w >= 1280);
        }
    }

    fn parse_ods(&mut self, p: &[u8]) {
        if p.len() < 7 {
            return;
        }
        let obj_id = u16::from_be_bytes([p[0], p[1]]);
        let coding = (p[2] >> 2) & 0x03;
        if coding != 0 {
            return; // only pixel-data bitmap objects
        }
        let top_len = u16::from_be_bytes([p[3], p[4]]) as usize;
        let bot_len = u16::from_be_bytes([p[5], p[6]]) as usize;
        let top_start = 7usize;
        let bot_start = top_start + top_len;
        if bot_start > p.len() {
            return;
        }
        let top = &p[top_start..bot_start];
        let bot = if bot_len > 0 && bot_start + bot_len <= p.len() {
            &p[bot_start..bot_start + bot_len]
        } else {
            top
        };
        for region in self.regions.values_mut() {
            let targets: Vec<(u16, u16)> = region
                .objects
                .iter()
                .filter(|(id, _, _)| *id == obj_id)
                .map(|(_, x, y)| (*x, *y))
                .collect();
            for (ox, oy) in targets {
                decode_dvb_field(top, region, ox as usize, oy as usize);
                decode_dvb_field(bot, region, ox as usize, oy as usize + 1);
            }
        }
    }

    fn compose(&self) -> Option<PgsEvent> {
        if self.page_regions.is_empty() {
            return Some(PgsEvent::Clear);
        }
        let mut min_x = u32::MAX;
        let mut min_y = u32::MAX;
        let mut max_x = 0u32;
        let mut max_y = 0u32;
        for &(rid, rx, ry) in &self.page_regions {
            if let Some(reg) = self.regions.get(&rid) {
                if reg.width == 0 || reg.height == 0 {
                    continue;
                }
                min_x = min_x.min(rx as u32);
                min_y = min_y.min(ry as u32);
                max_x = max_x.max(rx as u32 + reg.width as u32);
                max_y = max_y.max(ry as u32 + reg.height as u32);
            }
        }
        if min_x >= max_x || min_y >= max_y {
            return Some(PgsEvent::Clear);
        }
        let out_w = (max_x - min_x).min(3840);
        let out_h = (max_y - min_y).min(2160);
        let mut rgba = vec![0u8; out_w as usize * out_h as usize * 4];
        let default_clut = default_dvb_clut();
        for &(rid, rx, ry) in &self.page_regions {
            let Some(reg) = self.regions.get(&rid) else { continue };
            let clut = self.cluts.get(&reg.clut_id).unwrap_or(&default_clut);
            for y in 0..reg.height as usize {
                let dy = (ry as u32 + y as u32).saturating_sub(min_y) as usize;
                if dy >= out_h as usize {
                    break;
                }
                for x in 0..reg.width as usize {
                    let dx = (rx as u32 + x as u32).saturating_sub(min_x) as usize;
                    if dx >= out_w as usize {
                        break;
                    }
                    let c = clut[reg.pixels[y * reg.width as usize + x] as usize];
                    if c[3] > 0 {
                        let dst = (dy * out_w as usize + dx) * 4;
                        rgba[dst..dst + 4].copy_from_slice(&c);
                    }
                }
            }
        }
        let png = encode_rgba_png(out_w, out_h, &rgba);
        if png.is_empty() {
            return None;
        }
        Some(PgsEvent::Show(SubtitleImage {
            id: NEXT_IMAGE_ID.fetch_add(1, Ordering::Relaxed),
            x: min_x,
            y: min_y,
            width: out_w,
            height: out_h,
            canvas_w: self.canvas_w,
            canvas_h: self.canvas_h,
            png: Arc::new(png),
        }))
    }
}

fn default_dvb_clut() -> [[u8; 4]; 256] {
    let mut clut = [[0u8; 4]; 256];
    clut[0] = [0, 0, 0, 0];
    clut[1] = [255, 255, 255, 255];
    clut[2] = [0, 0, 0, 255];
    clut[3] = [128, 128, 128, 255];
    clut
}

struct BitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, bit_pos: 0 }
    }

    fn read_bits(&mut self, n: usize) -> Option<u32> {
        let mut v = 0u32;
        for _ in 0..n {
            let byte = *self.data.get(self.bit_pos >> 3)?;
            let shift = 7 - (self.bit_pos & 7);
            v = (v << 1) | ((byte >> shift) & 1) as u32;
            self.bit_pos += 1;
        }
        Some(v)
    }

    fn align_byte(&mut self) {
        let rem = self.bit_pos & 7;
        if rem != 0 {
            self.bit_pos += 8 - rem;
        }
    }

    fn byte_pos(&self) -> usize {
        self.bit_pos >> 3
    }
}

fn decode_dvb_field(data: &[u8], region: &mut DvbRegion, start_x: usize, start_y: usize) {
    let mut x = start_x;
    let mut y = start_y;
    let mut pos = 0usize;
    let w = region.width as usize;
    let h = region.height as usize;
    let put = |reg: &mut DvbRegion, px: &mut usize, py: usize, count: usize, color: u8| {
        if py >= h {
            return;
        }
        for _ in 0..count {
            if *px < w {
                reg.pixels[py * w + *px] = color;
                *px += 1;
            }
        }
    };
    while pos < data.len() {
        let code = data[pos];
        pos += 1;
        match code {
            0x10 => {
                // 2-bit pixel string
                let mut br = BitReader::new(&data[pos..]);
                loop {
                    let Some(bits) = br.read_bits(2) else { break };
                    if bits != 0 {
                        put(region, &mut x, y, 1, bits as u8);
                    } else {
                        let Some(sw) = br.read_bits(1) else { break };
                        if sw == 1 {
                            let Some(run) = br.read_bits(3) else { break };
                            let Some(col) = br.read_bits(2) else { break };
                            put(region, &mut x, y, run as usize + 3, col as u8);
                        } else {
                            let Some(sw2) = br.read_bits(1) else { break };
                            if sw2 == 1 {
                                put(region, &mut x, y, 1, 0);
                            } else {
                                let Some(sw3) = br.read_bits(2) else { break };
                                match sw3 {
                                    0 => break,
                                    1 => put(region, &mut x, y, 2, 0),
                                    2 => {
                                        let Some(run) = br.read_bits(4) else { break };
                                        let Some(col) = br.read_bits(2) else { break };
                                        put(region, &mut x, y, run as usize + 12, col as u8);
                                    }
                                    _ => {
                                        let Some(run) = br.read_bits(8) else { break };
                                        let Some(col) = br.read_bits(2) else { break };
                                        put(region, &mut x, y, run as usize + 29, col as u8);
                                    }
                                }
                            }
                        }
                    }
                }
                br.align_byte();
                pos += br.byte_pos();
            }
            0x11 => {
                // 4-bit pixel string
                let mut br = BitReader::new(&data[pos..]);
                loop {
                    let Some(bits) = br.read_bits(4) else { break };
                    if bits != 0 {
                        put(region, &mut x, y, 1, bits as u8);
                    } else {
                        let Some(sw) = br.read_bits(1) else { break };
                        if sw == 0 {
                            let Some(run) = br.read_bits(3) else { break };
                            if run == 0 {
                                break;
                            }
                            put(region, &mut x, y, run as usize + 2, 0);
                        } else {
                            let Some(sw2) = br.read_bits(1) else { break };
                            if sw2 == 0 {
                                let Some(run) = br.read_bits(2) else { break };
                                let Some(col) = br.read_bits(4) else { break };
                                put(region, &mut x, y, run as usize + 4, col as u8);
                            } else {
                                let Some(sw3) = br.read_bits(2) else { break };
                                match sw3 {
                                    0 => put(region, &mut x, y, 1, 0),
                                    1 => put(region, &mut x, y, 2, 0),
                                    2 => {
                                        let Some(run) = br.read_bits(4) else { break };
                                        let Some(col) = br.read_bits(4) else { break };
                                        put(region, &mut x, y, run as usize + 9, col as u8);
                                    }
                                    _ => {
                                        let Some(run) = br.read_bits(8) else { break };
                                        let Some(col) = br.read_bits(4) else { break };
                                        put(region, &mut x, y, run as usize + 25, col as u8);
                                    }
                                }
                            }
                        }
                    }
                }
                br.align_byte();
                pos += br.byte_pos();
            }
            0x12 => {
                // 8-bit pixel string
                while pos < data.len() {
                    let b = data[pos];
                    pos += 1;
                    if b != 0 {
                        put(region, &mut x, y, 1, b);
                    } else if pos < data.len() {
                        let next = data[pos];
                        pos += 1;
                        if (next & 0x80) == 0 {
                            let run = (next & 0x7F) as usize;
                            if run == 0 {
                                break;
                            }
                            put(region, &mut x, y, run, 0);
                        } else if pos < data.len() {
                            let run = (next & 0x7F) as usize;
                            let col = data[pos];
                            pos += 1;
                            put(region, &mut x, y, run, col);
                        }
                    }
                }
            }
            0x20 => pos += 2, // 2-to-4 map
            0x21 => pos += 4, // 2-to-8 map
            0x22 => pos += 16, // 4-to-8 map
            0xF0 => {
                x = start_x;
                y += 2;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pgs_decodes_display_set_to_png_and_clear_event() {
        let mut dec = PgsDecoder::default();
        let mut block = Vec::new();
        // PCS: 1920x1080, epoch start (0x80), palette 0, 1 object (id 0 at x=100, y=900)
        let pcs = [
            0x07, 0x80, 0x04, 0x38, 0x10, 0x00, 0x01, 0x80, 0x00, 0x00, 0x01,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x64, 0x03, 0x84,
        ];
        block.push(0x16);
        block.extend_from_slice(&(pcs.len() as u16).to_be_bytes());
        block.extend_from_slice(&pcs);
        // PDS: palette 0, version 0, entry 1 = bright white opaque (Y=235, Cr=128, Cb=128, A=255)
        let pds = [0x00, 0x00, 0x01, 235, 128, 128, 255];
        block.push(0x14);
        block.extend_from_slice(&(pds.len() as u16).to_be_bytes());
        block.extend_from_slice(&pds);
        // ODS: object 0, first+last (0xC0), 4x2 pixels of color 1
        let rle = [0x00, 0x84, 0x01, 0x00, 0x00, 0x00, 0x84, 0x01, 0x00, 0x00];
        let mut ods = vec![0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, (4 + rle.len()) as u8, 0x00, 0x04, 0x00, 0x02];
        ods.extend_from_slice(&rle);
        block.push(0x15);
        block.extend_from_slice(&(ods.len() as u16).to_be_bytes());
        block.extend_from_slice(&ods);
        // END
        block.extend_from_slice(&[0x80, 0x00, 0x00]);

        let events = dec.feed(&block);
        assert_eq!(events.len(), 1);
        match &events[0] {
            PgsEvent::Show(img) => {
                assert_eq!((img.x, img.y, img.width, img.height, img.canvas_w, img.canvas_h), (100, 900, 4, 2, 1920, 1080));
                assert_eq!(&img.png[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
            }
            other => panic!("expected Show, got {other:?}"),
        }

        // Clear display set (0 objects)
        let clear_pcs = [0x07, 0x80, 0x04, 0x38, 0x10, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00];
        let mut clear_block = vec![0x16, 0x00, clear_pcs.len() as u8];
        clear_block.extend_from_slice(&clear_pcs);
        clear_block.extend_from_slice(&[0x80, 0x00, 0x00]);
        assert_eq!(dec.feed(&clear_block), vec![PgsEvent::Clear]);
    }

    #[test]
    fn vobsub_parses_codec_private_and_decodes_spu_packet() {
        let dec = VobSubDecoder::from_codec_private(b"size: 720x480\npalette: 000000, ffffff, 808080, ff0000\n");
        assert_eq!((dec.canvas_w, dec.canvas_h), (720, 480));
        assert_eq!(dec.palette[1], [255, 255, 255]);
        assert_eq!(dec.palette[3], [255, 0, 0]);

        // Minimal 2x2 SPU packet: 2 rows (even at offset 4, odd at offset 5), ctrl table at offset 6
        let spu: Vec<u8> = vec![
            0x00, 0x1C, // total size = 28
            0x00, 0x06, // ctrl offset = 6
            0x90, // even row: nibble 9 = run 2 of color 1
            0x90, // odd row: nibble 9 = run 2 of color 1
            // control sequence at offset 6:
            0x00, 0x00, // delay 0
            0x00, 0x06, // next = self (end)
            0x03, 0x32, 0x10, // colors: [0, 1, 2, 3]
            0x04, 0xFF, 0xF0, // alphas: [0, 255, 255, 255]
            0x05, 0x00, 0xA0, 0x0B, 0x14, 0x11, 0x42, // x1=10, x2=11, y1=321, y2=322 -> 2x2
            0x06, 0x00, 0x04, 0x00, 0x05, // even=4, odd=5
            0xFF,
        ];
        let (img, _dur) = dec.decode(&spu).expect("valid VobSub SPU");
        assert_eq!((img.x, img.y, img.width, img.height, img.canvas_w, img.canvas_h), (10, 321, 2, 2, 720, 480));
        assert_eq!(&img.png[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
    }

    #[test]
    fn dvbsub_decodes_page_region_clut_and_8bit_object_to_png() {
        let mut dec = DvbSubDecoder::default();
        let mut pkt = vec![0x20, 0x00]; // PES DVB subtitle header
        let push_seg = |dst: &mut Vec<u8>, seg_type: u8, payload: &[u8]| {
            dst.push(0x0F);
            dst.push(seg_type);
            dst.extend_from_slice(&0x0001u16.to_be_bytes()); // page_id
            dst.extend_from_slice(&(payload.len() as u16).to_be_bytes());
            dst.extend_from_slice(payload);
        };
        // DDS: 1280x720
        push_seg(&mut pkt, 0x14, &[0x00, 0x04, 0xFF, 0x02, 0xCF]);
        // PCS: state=2 (mode change), region 0 at (40, 600)
        push_seg(&mut pkt, 0x10, &[0x05, 0x08, 0x00, 0x00, 0x00, 0x28, 0x02, 0x58]);
        // RCS: region 0, 4x2, 8-bit, clut 0, object 1 at (0, 0)
        push_seg(&mut pkt, 0x11, &[0x00, 0x08, 0x00, 0x04, 0x00, 0x02, 0x0C, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00]);
        // CDS: clut 0, entry 1 full-range opaque white (Y=235, Cr=128, Cb=128, T=0)
        push_seg(&mut pkt, 0x12, &[0x00, 0x00, 0x01, 0xE1, 235, 128, 128, 0]);
        // ODS: object 1, 8-bit pixel string: 4 pixels of color 1, end of string (0x00 0x00)
        let field = [0x12, 0x00, 0x84, 0x01, 0x00, 0x00];
        let mut ods = vec![0x00, 0x01, 0x00, 0x00, field.len() as u8, 0x00, 0x00];
        ods.extend_from_slice(&field);
        push_seg(&mut pkt, 0x13, &ods);
        // END
        push_seg(&mut pkt, 0x80, &[]);

        let events = dec.feed(&pkt);
        assert_eq!(events.len(), 1);
        match &events[0] {
            PgsEvent::Show(img) => {
                assert_eq!((img.x, img.y, img.width, img.height, img.canvas_w, img.canvas_h), (40, 600, 4, 2, 1280, 720));
                assert_eq!(&img.png[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
            }
            other => panic!("expected Show, got {other:?}"),
        }
    }
}
