//! Pure-Rust Blu-ray (`BDMV/PLAYLIST/*.mpls`), DVD (`VIDEO_TS/VTS_XX_Y.VOB`),
//! and ISO 9660 / UDF `.iso` disc image readers.
//!
//! Exposes a seamless `Read + Seek + Send` stream over multi-segment Blu-ray playlists,
//! multi-VOB DVD title sets, and `.iso` disc images (both local files and HTTP range streams).

use crate::source::MediaRead;
use crate::Result;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const SECTOR: u64 = 2048;

/// Concatenates multiple local files into one contiguous `Read + Seek + Send` stream.
pub struct ConcatFileReader {
    segments: Vec<(PathBuf, u64, u64)>, // (path, logical_start, len)
    total_len: u64,
    pos: u64,
    cur_idx: Option<usize>,
    cur_file: Option<File>,
}

impl ConcatFileReader {
    pub fn open(paths: Vec<PathBuf>) -> Result<Self> {
        if paths.is_empty() {
            return Err("no segments to open".to_string());
        }
        let mut segments = Vec::with_capacity(paths.len());
        let mut offset = 0u64;
        for path in paths {
            let len = std::fs::metadata(&path)
                .map_err(|e| format!("{}: {e}", path.display()))?
                .len();
            if len > 0 {
                segments.push((path, offset, len));
                offset += len;
            }
        }
        if segments.is_empty() {
            return Err("all disc segments are empty".to_string());
        }
        Ok(Self {
            segments,
            total_len: offset,
            pos: 0,
            cur_idx: None,
            cur_file: None,
        })
    }

    fn locate(&self, pos: u64) -> Option<(usize, u64)> {
        let idx = self.segments.partition_point(|(_, start, len)| start + len <= pos);
        let (_, start, _) = self.segments.get(idx)?;
        Some((idx, pos - start))
    }
}

impl Read for ConcatFileReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.pos >= self.total_len || out.is_empty() {
            return Ok(0);
        }
        let Some((idx, local_off)) = self.locate(self.pos) else {
            return Ok(0);
        };
        if self.cur_idx != Some(idx) {
            let f = File::open(&self.segments[idx].0)?;
            self.cur_file = Some(f);
            self.cur_idx = Some(idx);
        }
        let file = self.cur_file.as_mut().unwrap();
        file.seek(SeekFrom::Start(local_off))?;
        let avail = (self.segments[idx].2 - local_off) as usize;
        let want = out.len().min(avail);
        let n = file.read(&mut out[..want])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for ConcatFileReader {
    fn seek(&mut self, from: SeekFrom) -> std::io::Result<u64> {
        let next = match from {
            SeekFrom::Start(p) => p as i64,
            SeekFrom::Current(d) => self.pos as i64 + d,
            SeekFrom::End(d) => self.total_len as i64 + d,
        };
        if next < 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "seek before start"));
        }
        self.pos = next as u64;
        Ok(self.pos)
    }
}

/// Concatenates byte-range slices of an underlying `MediaRead` (e.g. an `.iso` image) into one stream.
pub struct SliceConcatReader {
    inner: Box<dyn MediaRead>,
    /// (logical_start, backing_offset, len)
    extents: Vec<(u64, u64, u64)>,
    total_len: u64,
    pos: u64,
}

impl SliceConcatReader {
    pub fn new(inner: Box<dyn MediaRead>, backing_extents: Vec<(u64, u64)>) -> Result<Self> {
        let mut extents = Vec::with_capacity(backing_extents.len());
        let mut offset = 0u64;
        for (backing_off, len) in backing_extents {
            if len > 0 {
                extents.push((offset, backing_off, len));
                offset += len;
            }
        }
        if extents.is_empty() {
            return Err("ISO title has no readable extents".to_string());
        }
        Ok(Self {
            inner,
            extents,
            total_len: offset,
            pos: 0,
        })
    }
}

impl Read for SliceConcatReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.pos >= self.total_len || out.is_empty() {
            return Ok(0);
        }
        let idx = self.extents.partition_point(|(start, _, len)| start + len <= self.pos);
        let Some(&(start, backing, len)) = self.extents.get(idx) else {
            return Ok(0);
        };
        let local = self.pos - start;
        let want = out.len().min((len - local) as usize);
        self.inner.seek(SeekFrom::Start(backing + local))?;
        let n = self.inner.read(&mut out[..want])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for SliceConcatReader {
    fn seek(&mut self, from: SeekFrom) -> std::io::Result<u64> {
        let next = match from {
            SeekFrom::Start(p) => p as i64,
            SeekFrom::Current(d) => self.pos as i64 + d,
            SeekFrom::End(d) => self.total_len as i64 + d,
        };
        if next < 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "seek before start"));
        }
        self.pos = next as u64;
        Ok(self.pos)
    }
}

/// Parsed Blu-ray MPLS playlist: clip names (e.g. `"00001"`) and total duration in 45 kHz ticks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MplsPlaylist {
    pub clips: Vec<String>,
    pub duration_ticks: u64,
}

/// Parses a Blu-ray `BDMV/PLAYLIST/*.mpls` file into its ordered clip list and duration.
pub fn parse_mpls(data: &[u8]) -> Option<MplsPlaylist> {
    if data.len() < 16 || !data.starts_with(b"MPLS") {
        return None;
    }
    let pl_start = u32::from_be_bytes([data[8], data[9], data[10], data[11]]) as usize;
    if pl_start + 10 > data.len() {
        return None;
    }
    let item_count = u16::from_be_bytes([data[pl_start + 6], data[pl_start + 7]]) as usize;
    let mut off = pl_start + 10;
    let mut clips = Vec::with_capacity(item_count);
    let mut duration_ticks = 0u64;
    for _ in 0..item_count {
        if off + 2 > data.len() {
            break;
        }
        let item_len = u16::from_be_bytes([data[off], data[off + 1]]) as usize;
        off += 2;
        if off + item_len > data.len() || item_len < 22 {
            break;
        }
        let item = &data[off..off + item_len];
        let name = std::str::from_utf8(&item[0..5]).ok()?.trim().to_string();
        let in_time = u32::from_be_bytes([item[14], item[15], item[16], item[17]]) as u64;
        let out_time = u32::from_be_bytes([item[18], item[19], item[20], item[21]]) as u64;
        if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric()) {
            clips.push(name);
            duration_ticks += out_time.saturating_sub(in_time);
        }
        off += item_len;
    }
    if clips.is_empty() {
        None
    } else {
        Some(MplsPlaylist { clips, duration_ticks })
    }
}

/// Resolves an unpacked Blu-ray (`BDMV`) or DVD (`VIDEO_TS`) directory into a seamless `MediaRead`.
///
/// - For Blu-ray: picks the longest MPLS playlist in `BDMV/PLAYLIST` and concatenates its `.m2ts` clips;
///   falls back to the largest `.m2ts` in `BDMV/STREAM`.
/// - For DVD: picks the largest title set (`VTS_XX_1.VOB`..`VTS_XX_9.VOB`, skipping menu `_0.VOB`)
///   and concatenates its VOBs in numeric order.
pub fn open_disc_folder(dir: &Path) -> Result<Box<dyn MediaRead>> {
    // 1. Blu-ray MPLS playlist
    let bdmv = if dir.join("BDMV").is_dir() { dir.join("BDMV") } else { dir.to_path_buf() };
    let playlist_dir = bdmv.join("PLAYLIST");
    let stream_dir = bdmv.join("STREAM");
    if playlist_dir.is_dir() && stream_dir.is_dir() {
        if let Ok(entries) = std::fs::read_dir(&playlist_dir) {
            let mut best: Option<(u64, Vec<PathBuf>)> = None;
            for entry in entries.flatten() {
                let p = entry.path();
                if !p.extension().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("mpls")) {
                    continue;
                }
                let Ok(bytes) = std::fs::read(&p) else { continue };
                let Some(pl) = parse_mpls(&bytes) else { continue };
                let mut paths = Vec::with_capacity(pl.clips.len());
                let mut valid = true;
                for clip in &pl.clips {
                    let upper = stream_dir.join(format!("{clip}.M2TS"));
                    let lower = stream_dir.join(format!("{clip}.m2ts"));
                    if lower.is_file() {
                        paths.push(lower);
                    } else if upper.is_file() {
                        paths.push(upper);
                    } else {
                        valid = false;
                        break;
                    }
                }
                if valid && !paths.is_empty() && best.as_ref().map_or(true, |(d, _)| pl.duration_ticks > *d) {
                    best = Some((pl.duration_ticks, paths));
                }
            }
            if let Some((_, paths)) = best {
                return Ok(Box::new(ConcatFileReader::open(paths)?));
            }
        }
    }

    // 2. DVD VIDEO_TS multi-VOB title stitching
    let video_ts = if dir.join("VIDEO_TS").is_dir() { dir.join("VIDEO_TS") } else { dir.to_path_buf() };
    if let Some(vobs) = best_dvd_vob_set(&video_ts) {
        return Ok(Box::new(ConcatFileReader::open(vobs)?));
    }

    // 3. Fallback: largest single .m2ts or .vob
    for (folder, ext) in [
        (dir.join("BDMV/STREAM"), "m2ts"),
        (dir.join("STREAM"), "m2ts"),
        (dir.join("VIDEO_TS"), "vob"),
        (dir.to_path_buf(), "m2ts"),
        (dir.to_path_buf(), "vob"),
    ] {
        if let Ok(entries) = std::fs::read_dir(&folder) {
            let best = entries
                .flatten()
                .filter(|e| e.path().extension().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case(ext)))
                .max_by_key(|e| e.metadata().map(|m| m.len()).unwrap_or(0));
            if let Some(entry) = best {
                let p = entry.path();
                return Ok(Box::new(File::open(&p).map_err(|e| format!("{}: {e}", p.display()))?));
            }
        }
    }
    Err(format!("{}: no Blu-ray .m2ts or DVD .vob stream found", dir.display()))
}

fn best_dvd_vob_set(dir: &Path) -> Option<Vec<PathBuf>> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut sets: BTreeMap<u32, Vec<(u32, u64, PathBuf)>> = BTreeMap::new();
    for entry in entries.flatten() {
        let p = entry.path();
        let Some(name) = p.file_name().and_then(|s| s.to_str()) else { continue };
        let upper = name.to_ascii_uppercase();
        if let Some((title, part)) = parse_vts_vob_name(&upper) {
            if part == 0 {
                continue; // VTS_XX_0.VOB is the menu
            }
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            sets.entry(title).or_default().push((part, size, p));
        }
    }
    let (_, mut best) = sets
        .into_iter()
        .max_by_key(|(_, parts)| parts.iter().map(|(_, sz, _)| *sz).sum::<u64>())?;
    best.sort_by_key(|(part, _, _)| *part);
    Some(best.into_iter().map(|(_, _, p)| p).collect())
}

fn parse_vts_vob_name(upper: &str) -> Option<(u32, u32)> {
    // Pattern: VTS_XX_Y.VOB
    let rest = upper.strip_prefix("VTS_")?.strip_suffix(".VOB")?;
    let (title_s, part_s) = rest.split_once('_')?;
    Some((title_s.parse().ok()?, part_s.parse().ok()?))
}

/// A file located inside an ISO 9660 or UDF disc image.
#[derive(Debug, Clone)]
struct IsoFile {
    path: String, // uppercase normalized path, e.g. "VIDEO_TS/VTS_01_1.VOB"
    extents: Vec<(u64, u64)>, // (byte_offset, byte_len)
    size: u64,
}

/// Returns true if `probe` (at least 36 KiB) looks like an ISO 9660 or UDF disc image.
pub fn is_iso_image(reader: &mut dyn MediaRead) -> bool {
    let mut buf = [0u8; 6];
    // ISO 9660 Primary Volume Descriptor at sector 16 (offset 0x8000): byte 1..6 == "CD001"
    if reader.seek(SeekFrom::Start(16 * SECTOR)).is_ok() && reader.read_exact(&mut buf).is_ok() {
        if &buf[1..6] == b"CD001" || &buf[1..6] == b"BEA01" {
            let _ = reader.seek(SeekFrom::Start(0));
            return true;
        }
    }
    // UDF Anchor Volume Descriptor Pointer at sector 256 (tag identifier 2)
    let mut tag = [0u8; 2];
    if reader.seek(SeekFrom::Start(256 * SECTOR)).is_ok() && reader.read_exact(&mut tag).is_ok() {
        if u16::from_le_bytes(tag) == 2 {
            let _ = reader.seek(SeekFrom::Start(0));
            return true;
        }
    }
    let _ = reader.seek(SeekFrom::Start(0));
    false
}

/// Opens the main Blu-ray or DVD title inside an ISO 9660 or UDF `.iso` image as a seamless `MediaRead`.
pub fn open_iso(mut reader: Box<dyn MediaRead>) -> Result<Box<dyn MediaRead>> {
    let mut files = scan_udf(&mut *reader).unwrap_or_default();
    if files.is_empty() {
        files = scan_iso9660(&mut *reader).unwrap_or_default();
    }
    if files.is_empty() {
        return Err("ISO image contains no readable UDF or ISO 9660 filesystem".to_string());
    }

    // 1. Blu-ray MPLS playlists inside ISO
    let mpls_files: Vec<&IsoFile> = files
        .iter()
        .filter(|f| f.path.starts_with("BDMV/PLAYLIST/") && f.path.ends_with(".MPLS"))
        .collect();
    if !mpls_files.is_empty() {
        let mut best: Option<(u64, Vec<(u64, u64)>)> = None;
        for mpls in mpls_files {
            if let Ok(bytes) = read_iso_file(&mut *reader, mpls) {
                if let Some(pl) = parse_mpls(&bytes) {
                    let mut extents = Vec::new();
                    let mut ok = true;
                    for clip in &pl.clips {
                        let wanted = format!("BDMV/STREAM/{}.M2TS", clip.to_ascii_uppercase());
                        if let Some(f) = files.iter().find(|f| f.path == wanted) {
                            extents.extend_from_slice(&f.extents);
                        } else {
                            ok = false;
                            break;
                        }
                    }
                    if ok && !extents.is_empty() && best.as_ref().map_or(true, |(d, _)| pl.duration_ticks > *d) {
                        best = Some((pl.duration_ticks, extents));
                    }
                }
            }
        }
        if let Some((_, extents)) = best {
            return Ok(Box::new(SliceConcatReader::new(reader, extents)?));
        }
    }

    // 2. DVD VIDEO_TS multi-VOB title stitching inside ISO
    let mut vob_sets: BTreeMap<u32, Vec<(u32, &IsoFile)>> = BTreeMap::new();
    for f in &files {
        if let Some(name) = f.path.strip_prefix("VIDEO_TS/") {
            if let Some((title, part)) = parse_vts_vob_name(name) {
                if part > 0 {
                    vob_sets.entry(title).or_default().push((part, f));
                }
            }
        }
    }
    if let Some((_, mut parts)) = vob_sets
        .into_iter()
        .max_by_key(|(_, parts)| parts.iter().map(|(_, f)| f.size).sum::<u64>())
    {
        parts.sort_by_key(|(part, _)| *part);
        let extents: Vec<(u64, u64)> = parts.into_iter().flat_map(|(_, f)| f.extents.clone()).collect();
        if !extents.is_empty() {
            return Ok(Box::new(SliceConcatReader::new(reader, extents)?));
        }
    }

    // 3. Fallback: largest .M2TS or .VOB in ISO
    if let Some(best) = files
        .iter()
        .filter(|f| f.path.ends_with(".M2TS") || f.path.ends_with(".VOB"))
        .max_by_key(|f| f.size)
    {
        let extents = best.extents.clone();
        return Ok(Box::new(SliceConcatReader::new(reader, extents)?));
    }

    Err("ISO image contains no Blu-ray or DVD video streams".to_string())
}

fn read_iso_file(reader: &mut dyn MediaRead, file: &IsoFile) -> Result<Vec<u8>> {
    if file.size > 16 * 1024 * 1024 {
        return Err("metadata file too large".to_string());
    }
    let mut out = Vec::with_capacity(file.size as usize);
    for &(off, len) in &file.extents {
        reader.seek(SeekFrom::Start(off)).map_err(|e| e.to_string())?;
        let mut chunk = vec![0u8; len as usize];
        reader.read_exact(&mut chunk).map_err(|e| e.to_string())?;
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Scans an ISO 9660 directory tree starting from the Primary Volume Descriptor (sector 16).
fn scan_iso9660(reader: &mut dyn MediaRead) -> Option<Vec<IsoFile>> {
    let mut pvd = [0u8; 2048];
    for sec in 16..32u64 {
        reader.seek(SeekFrom::Start(sec * SECTOR)).ok()?;
        reader.read_exact(&mut pvd).ok()?;
        if &pvd[1..6] != b"CD001" {
            return None;
        }
        if pvd[0] == 1 {
            // Primary Volume Descriptor; root directory record is at offset 156 (34 bytes).
            let root_lba = u32::from_le_bytes([pvd[156 + 2], pvd[156 + 3], pvd[156 + 4], pvd[156 + 5]]) as u64;
            let root_len = u32::from_le_bytes([pvd[156 + 10], pvd[156 + 11], pvd[156 + 12], pvd[156 + 13]]) as u64;
            let mut out = Vec::new();
            walk_iso9660_dir(reader, root_lba, root_len, "", &mut out, 0);
            return Some(out);
        }
        if pvd[0] == 255 {
            break;
        }
    }
    None
}

fn walk_iso9660_dir(reader: &mut dyn MediaRead, lba: u64, len: u64, prefix: &str, out: &mut Vec<IsoFile>, depth: u32) {
    if depth > 6 || len == 0 || len > 4 * 1024 * 1024 {
        return;
    }
    let mut data = vec![0u8; len as usize];
    if reader.seek(SeekFrom::Start(lba * SECTOR)).is_err() || reader.read_exact(&mut data).is_err() {
        return;
    }
    let mut pos = 0usize;
    while pos < data.len() {
        let rec_len = data[pos] as usize;
        if rec_len == 0 {
            // Zero padding to next 2048-byte sector boundary.
            pos = ((pos / 2048) + 1) * 2048;
            continue;
        }
        if pos + rec_len > data.len() || rec_len < 34 {
            break;
        }
        let rec = &data[pos..pos + rec_len];
        let ext_lba = u32::from_le_bytes([rec[2], rec[3], rec[4], rec[5]]) as u64;
        let ext_len = u32::from_le_bytes([rec[10], rec[11], rec[12], rec[13]]) as u64;
        let flags = rec[25];
        let name_len = rec[32] as usize;
        if 33 + name_len <= rec.len() && name_len > 0 {
            let raw_name = &rec[33..33 + name_len];
            // Skip "." (0x00) and ".." (0x01)
            if !(name_len == 1 && (raw_name[0] == 0 || raw_name[0] == 1)) {
                let clean = String::from_utf8_lossy(raw_name);
                let clean = clean.split(';').next().unwrap_or(&clean).trim_end_matches('.').to_ascii_uppercase();
                let full = if prefix.is_empty() { clean } else { format!("{prefix}/{clean}") };
                if (flags & 0x02) != 0 {
                    walk_iso9660_dir(reader, ext_lba, ext_len, &full, out, depth + 1);
                } else if ext_len > 0 {
                    out.push(IsoFile {
                        path: full,
                        extents: vec![(ext_lba * SECTOR, ext_len)],
                        size: ext_len,
                    });
                }
            }
        }
        pos += rec_len;
    }
}

/// Minimal UDF (ECMA-167) reader for Blu-ray (UDF 2.50) and DVD (UDF 1.02) ISO images.
fn scan_udf(reader: &mut dyn MediaRead) -> Option<Vec<IsoFile>> {
    // 1. Anchor Volume Descriptor Pointer at sector 256
    let mut avdp = [0u8; 2048];
    reader.seek(SeekFrom::Start(256 * SECTOR)).ok()?;
    reader.read_exact(&mut avdp).ok()?;
    if u16::from_le_bytes([avdp[0], avdp[1]]) != 2 {
        return None;
    }
    let vds_len = u32::from_le_bytes([avdp[16], avdp[17], avdp[18], avdp[19]]) as u64;
    let vds_loc = u32::from_le_bytes([avdp[20], avdp[21], avdp[22], avdp[23]]) as u64;

    // 2. Scan Main Volume Descriptor Sequence for Partition Descriptor (tag 5) and Logical Volume Descriptor (tag 6)
    let mut part_start = None;
    let mut fsd_loc = None;
    let sectors = (vds_len / SECTOR).clamp(1, 64);
    let mut sec_buf = [0u8; 2048];
    for i in 0..sectors {
        reader.seek(SeekFrom::Start((vds_loc + i) * SECTOR)).ok()?;
        reader.read_exact(&mut sec_buf).ok()?;
        let tag = u16::from_le_bytes([sec_buf[0], sec_buf[1]]);
        match tag {
            5 => {
                // Partition Descriptor: Partition Starting Location at offset 188
                part_start = Some(u32::from_le_bytes([sec_buf[188], sec_buf[189], sec_buf[190], sec_buf[191]]) as u64);
            }
            6 => {
                // Logical Volume Descriptor: Logical Volume Contents Use (long_ad) at offset 248
                let fsd_lba = u32::from_le_bytes([sec_buf[248 + 4], sec_buf[248 + 5], sec_buf[248 + 6], sec_buf[248 + 7]]) as u64;
                fsd_loc = Some(fsd_lba);
            }
            8 => break, // Terminating Descriptor
            _ => {}
        }
    }
    let (part_start, fsd_loc) = (part_start?, fsd_loc?);

    // 3. File Set Descriptor (tag 256) at part_start + fsd_loc -> Root Directory ICB at offset 400 (long_ad)
    reader.seek(SeekFrom::Start((part_start + fsd_loc) * SECTOR)).ok()?;
    reader.read_exact(&mut sec_buf).ok()?;
    if u16::from_le_bytes([sec_buf[0], sec_buf[1]]) != 256 {
        return None;
    }
    let root_icb_lba = u32::from_le_bytes([sec_buf[400 + 4], sec_buf[400 + 5], sec_buf[400 + 6], sec_buf[400 + 7]]) as u64;

    let mut out = Vec::new();
    walk_udf_dir(reader, part_start, root_icb_lba, "", &mut out, 0);
    Some(out)
}

fn parse_udf_fe_extents(fe: &[u8], part_start: u64) -> Option<(u64, Vec<(u64, u64)>)> {
    let tag = u16::from_le_bytes([fe[0], fe[1]]);
    let (info_len, l_ea, l_ad, ad_base, ad_type) = match tag {
        261 => {
            // File Entry
            let flags = u16::from_le_bytes([fe[34], fe[35]]);
            let info_len = u64::from_le_bytes(fe[56..64].try_into().ok()?);
            let l_ea = u32::from_le_bytes(fe[168..172].try_into().ok()?) as usize;
            let l_ad = u32::from_le_bytes(fe[172..176].try_into().ok()?) as usize;
            (info_len, l_ea, l_ad, 176usize, flags & 0x07)
        }
        266 => {
            // Extended File Entry
            let flags = u16::from_le_bytes([fe[34], fe[35]]);
            let info_len = u64::from_le_bytes(fe[56..64].try_into().ok()?);
            let l_ea = u32::from_le_bytes(fe[208..212].try_into().ok()?) as usize;
            let l_ad = u32::from_le_bytes(fe[212..216].try_into().ok()?) as usize;
            (info_len, l_ea, l_ad, 216usize, flags & 0x07)
        }
        _ => return None,
    };
    let start = ad_base + l_ea;
    let end = (start + l_ad).min(fe.len());
    let ad = fe.get(start..end)?;
    let mut extents = Vec::new();
    match ad_type {
        0 => {
            // Short Allocation Descriptors (8 bytes each: len u32, pos u32)
            for c in ad.chunks_exact(8) {
                let len = (u32::from_le_bytes([c[0], c[1], c[2], c[3]]) & 0x3fff_ffff) as u64;
                let pos = u32::from_le_bytes([c[4], c[5], c[6], c[7]]) as u64;
                if len > 0 {
                    extents.push(((part_start + pos) * SECTOR, len));
                }
            }
        }
        1 => {
            // Long Allocation Descriptors (16 bytes each: len u32, loc u32, part u16, impl 6)
            for c in ad.chunks_exact(16) {
                let len = (u32::from_le_bytes([c[0], c[1], c[2], c[3]]) & 0x3fff_ffff) as u64;
                let pos = u32::from_le_bytes([c[4], c[5], c[6], c[7]]) as u64;
                if len > 0 {
                    extents.push(((part_start + pos) * SECTOR, len));
                }
            }
        }
        _ => {}
    }
    Some((info_len, extents))
}

fn walk_udf_dir(reader: &mut dyn MediaRead, part_start: u64, icb_lba: u64, prefix: &str, out: &mut Vec<IsoFile>, depth: u32) {
    if depth > 6 {
        return;
    }
    let mut fe = [0u8; 2048];
    if reader.seek(SeekFrom::Start((part_start + icb_lba) * SECTOR)).is_err() || reader.read_exact(&mut fe).is_err() {
        return;
    }
    let Some((dir_len, extents)) = parse_udf_fe_extents(&fe, part_start) else { return };
    if dir_len == 0 || dir_len > 4 * 1024 * 1024 {
        return;
    }
    let mut dir_bytes = Vec::with_capacity(dir_len as usize);
    for (off, len) in extents {
        if reader.seek(SeekFrom::Start(off)).is_err() {
            return;
        }
        let mut chunk = vec![0u8; len as usize];
        if reader.read_exact(&mut chunk).is_err() {
            return;
        }
        dir_bytes.extend_from_slice(&chunk);
    }
    dir_bytes.truncate(dir_len as usize);

    let mut pos = 0usize;
    while pos + 38 <= dir_bytes.len() {
        let tag = u16::from_le_bytes([dir_bytes[pos], dir_bytes[pos + 1]]);
        if tag != 257 {
            break; // File Identifier Descriptor
        }
        let chars = dir_bytes[pos + 18];
        let l_fi = dir_bytes[pos + 19] as usize;
        let child_lba = u32::from_le_bytes([dir_bytes[pos + 24], dir_bytes[pos + 25], dir_bytes[pos + 26], dir_bytes[pos + 27]]) as u64;
        let l_iu = u16::from_le_bytes([dir_bytes[pos + 36], dir_bytes[pos + 37]]) as usize;
        let name_off = pos + 38 + l_iu;
        let entry_len = ((38 + l_iu + l_fi + 3) / 4) * 4;
        if name_off + l_fi > dir_bytes.len() || entry_len == 0 {
            break;
        }
        // Skip deleted (0x04) and parent (0x08) entries
        if (chars & 0x0C) == 0 && l_fi > 0 {
            let name = decode_udf_dstring(&dir_bytes[name_off..name_off + l_fi]).to_ascii_uppercase();
            if !name.is_empty() {
                let full = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
                if (chars & 0x02) != 0 {
                    walk_udf_dir(reader, part_start, child_lba, &full, out, depth + 1);
                } else {
                    let mut child_fe = [0u8; 2048];
                    if reader.seek(SeekFrom::Start((part_start + child_lba) * SECTOR)).is_ok()
                        && reader.read_exact(&mut child_fe).is_ok()
                    {
                        if let Some((size, exts)) = parse_udf_fe_extents(&child_fe, part_start) {
                            if size > 0 && !exts.is_empty() {
                                out.push(IsoFile { path: full, extents: exts, size });
                            }
                        }
                    }
                }
            }
        }
        pos += entry_len;
    }
}

fn decode_udf_dstring(raw: &[u8]) -> String {
    match raw.first() {
        Some(&8) => String::from_utf8_lossy(&raw[1..]).into_owned(),
        Some(&16) => {
            let units: Vec<u16> = raw[1..].chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
            String::from_utf16_lossy(&units)
        }
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn parses_bluray_mpls_playlist_clips_and_duration() {
        let mut mpls = vec![0u8; 128];
        mpls[0..8].copy_from_slice(b"MPLS0200");
        let pl_start = 40u32;
        mpls[8..12].copy_from_slice(&pl_start.to_be_bytes());
        // PlayList header at 40: 4-byte length, 2-byte reserved, 2-byte item_count=2, 2-byte subpaths=0
        mpls[46..48].copy_from_slice(&2u16.to_be_bytes());
        let mut off = 50usize;
        for (clip, in_t, out_t) in [(b"00001", 45_000u32, 90_000u32), (b"00002", 45_000u32, 135_000u32)] {
            mpls[off..off + 2].copy_from_slice(&22u16.to_be_bytes());
            off += 2;
            mpls[off..off + 5].copy_from_slice(clip);
            mpls[off + 5..off + 9].copy_from_slice(b"M2TS");
            mpls[off + 14..off + 18].copy_from_slice(&in_t.to_be_bytes());
            mpls[off + 18..off + 22].copy_from_slice(&out_t.to_be_bytes());
            off += 22;
        }
        let pl = parse_mpls(&mpls).expect("valid MPLS");
        assert_eq!(pl.clips, vec!["00001", "00002"]);
        assert_eq!(pl.duration_ticks, 135_000);
    }

    #[test]
    fn stitches_dvd_vts_vob_set_in_order_skipping_menu() {
        let dir = std::env::temp_dir().join(format!("lumon-dvd-test-{}", std::process::id()));
        let vts = dir.join("VIDEO_TS");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&vts).unwrap();
        std::fs::write(vts.join("VTS_01_0.VOB"), b"MENU_SKIP").unwrap();
        std::fs::write(vts.join("VTS_01_1.VOB"), b"PART1_").unwrap();
        std::fs::write(vts.join("VTS_01_2.VOB"), b"PART2").unwrap();
        let mut reader = open_disc_folder(&dir).expect("open dvd");
        let mut buf = Vec::new();
        reader.read_to_end(&mut buf).unwrap();
        assert_eq!(buf, b"PART1_PART2");
        reader.seek(SeekFrom::Start(6)).unwrap();
        let mut tail = [0u8; 5];
        reader.read_exact(&mut tail).unwrap();
        assert_eq!(&tail, b"PART2");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_and_stitches_dvd_iso9660_image() {
        // Minimal 24-sector ISO 9660 image: sector 16=PVD, 17=terminator, 18=root dir, 19=VIDEO_TS dir, 20=VTS_01_1.VOB, 21=VTS_01_2.VOB
        let mut iso = vec![0u8; 24 * 2048];
        let pvd = &mut iso[16 * 2048..17 * 2048];
        pvd[0] = 1;
        pvd[1..6].copy_from_slice(b"CD001");
        pvd[156] = 34;
        pvd[156 + 2..156 + 6].copy_from_slice(&18u32.to_le_bytes());
        pvd[156 + 10..156 + 14].copy_from_slice(&2048u32.to_le_bytes());
        pvd[156 + 25] = 0x02;
        iso[17 * 2048] = 255;
        iso[17 * 2048 + 1..17 * 2048 + 6].copy_from_slice(b"CD001");

        let write_rec = |dst: &mut [u8], lba: u32, len: u32, is_dir: bool, name: &[u8]| -> usize {
            let rec_len = 33 + name.len() + (name.len() % 2 == 0) as usize;
            dst[0] = rec_len as u8;
            dst[2..6].copy_from_slice(&lba.to_le_bytes());
            dst[10..14].copy_from_slice(&len.to_le_bytes());
            dst[25] = if is_dir { 0x02 } else { 0x00 };
            dst[32] = name.len() as u8;
            dst[33..33 + name.len()].copy_from_slice(name);
            rec_len
        };
        write_rec(&mut iso[18 * 2048..], 19, 2048, true, b"VIDEO_TS");
        let n1 = write_rec(&mut iso[19 * 2048..], 20, 6, false, b"VTS_01_1.VOB;1");
        write_rec(&mut iso[19 * 2048 + n1..], 21, 5, false, b"VTS_01_2.VOB;1");
        iso[20 * 2048..20 * 2048 + 6].copy_from_slice(b"HELLO_");
        iso[21 * 2048..21 * 2048 + 5].copy_from_slice(b"WORLD");

        let mut cursor = Cursor::new(iso);
        assert!(is_iso_image(&mut cursor));
        let mut stream = open_iso(Box::new(cursor)).expect("open iso");
        let mut out = Vec::new();
        stream.read_to_end(&mut out).unwrap();
        assert_eq!(out, b"HELLO_WORLD");
    }
}
