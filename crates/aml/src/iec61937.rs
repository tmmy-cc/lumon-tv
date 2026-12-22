//! IEC 61937: compressed audio carried over an HDMI or S/PDIF link that is set up for 16-bit stereo PCM.
//!
//! The receiver finds the bursts by their preamble (two sync words, a type code and a length) and decodes
//! the payload itself. The bursts are returned as the bytes of 16-bit little-endian samples, ready to be
//! written to a sound device opened as `S16_LE`, so the payload bytes are swapped in pairs.
//!
//! - Dolby Digital (AC-3): one syncframe of 1536 samples per burst of 6144 bytes, at the sample rate of the stream.
//! - DTS core: one frame of 512, 1024 or 2048 samples per burst of 2048, 4096 or 8192 bytes, at the sample rate
//!   of the stream; a DTS-HD extension behind the core is left out.
//! - Dolby TrueHD (and Atmos in it): the access units are packed into MAT frames of 61424 bytes (with the
//!   timing codes of the format and padding that keeps the nominal spacing of the access units), and a MAT frame
//!   becomes one burst of 61440 bytes, sent as eight channels at 192 kHz.
//! - Dolby Digital Plus (E-AC-3, also Atmos): the access units of six blocks (1536 samples) per burst of
//!   24576 bytes, at four times the sample rate.

const SYNC_PA: u16 = 0xF872;
const SYNC_PB: u16 = 0x4E1F;

/// Size of the burst of one AC-3 frame, in bytes.
pub const AC3_BURST: usize = 6144;
/// Size of the burst of six E-AC-3 blocks, in bytes.
pub const EAC3_BURST: usize = 24576;

const TYPE_AC3: u16 = 1;
const TYPE_DTS1: u16 = 11;
const TYPE_DTS2: u16 = 12;
const TYPE_DTS3: u16 = 13;
/// IEC 61937-5 DTS-HD type 4 (subtype 4 << 8 | 17 = 0x0411, 32768-byte HBR burst).
const TYPE_DTSHD_4: u16 = (4 << 8) | 17;
const TYPE_EAC3: u16 = 21;
const TYPE_TRUEHD: u16 = 22;

/// Size of one DTS-HD MA / DTS:X HBR burst, in bytes (8 channels @ 192 kHz).
pub const DTSHD_BURST: usize = 32768;
/// 12-byte IEC 61937-5 DTS-HD header prefix (first 10 bytes fixed, bytes 10..12 = payload byte length BE).
const DTSHD_HDR: [u8; 10] = [0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFE, 0xFE];
/// DTS-HD extension substream sync word (`0x64582025`).
const DTSHD_SYNC: [u8; 4] = [0x64, 0x58, 0x20, 0x25];

/// Writes the preamble, the payload (byte-swapped in pairs) and zero padding up to `size` bytes.
fn burst(size: usize, type_code: u16, length_code: u16, payload: &[u8]) -> Option<Vec<u8>> {
    if payload.len() + 8 > size {
        return None;
    }
    let mut out = Vec::with_capacity(size);
    for word in [SYNC_PA, SYNC_PB, type_code, length_code] {
        out.extend(word.to_le_bytes());
    }
    for pair in payload.chunks(2) {
        // the first byte of the pair is the high byte of the 16-bit word
        out.push(*pair.get(1).unwrap_or(&0));
        out.push(pair[0]);
    }
    out.resize(size, 0);
    Some(out)
}

/// Properties of a DTS core frame (big-endian, 16-bit words): samples per frame and size in bytes.
pub fn dts_core(frame: &[u8]) -> Option<(u32, usize)> {
    if frame.len() < 9 || frame[..4] != [0x7F, 0xFE, 0x80, 0x01] {
        return None;
    }
    let blocks = ((u16::from_be_bytes([frame[4], frame[5]]) >> 2) & 0x7F) as u32 + 1;
    let size = ((u32::from_be_bytes([0, frame[5], frame[6], frame[7]]) >> 4) & 0x3FFF) as usize + 1;
    Some((blocks * 32, size))
}

/// The burst of the core of a DTS access unit (a Matroska packet of `A_DTS`). `None` for anything but a core
/// of 512, 1024 or 2048 samples.
pub fn pack_dts(frame: &[u8]) -> Option<Vec<u8>> {
    let (samples, size) = dts_core(frame)?;
    let type_code = match samples {
        512 => TYPE_DTS1,
        1024 => TYPE_DTS2,
        2048 => TYPE_DTS3,
        _ => return None,
    };
    if size > frame.len() {
        return None;
    }
    let core = &frame[..size];
    let burst_size = samples as usize * 4;
    if size == burst_size {
        // the core fills the burst exactly: no room for a preamble, so it goes without
        let mut out = Vec::with_capacity(burst_size);
        for pair in core.chunks(2) {
            out.push(pair[1]);
            out.push(pair[0]);
        }
        return Some(out);
    }
    burst(burst_size, type_code, (size * 8) as u16, core)
}

/// True when a DTS packet contains a DTS-HD extension substream (`0x64582025`, used by DTS-HD MA and DTS:X).
pub fn has_dtshd_extension(frame: &[u8]) -> bool {
    frame.windows(4).any(|w| w == DTSHD_SYNC)
}

/// DTS-HD extension substream of the lossless part (XLL, `0x41A29547`): present in DTS-HD Master Audio and DTS:X, absent in
/// DTS-HD High Resolution, whose extension substream carries the XBR/X96/XXCH parts instead.
const DTSHD_XLL_SYNC: [u8; 4] = [0x41, 0xA2, 0x95, 0x47];

/// What a DTS packet carries beyond the core. Measured on the demo clips of the Kodi wiki and on a film: every packet of
/// a DTS-HD MA or DTS:X track has the extension substream and the lossless part, every packet of a High Resolution
/// track the extension substream only.
pub fn dts_extension(frame: &[u8]) -> crate::DtsExtension {
    if !has_dtshd_extension(frame) {
        crate::DtsExtension::None
    } else if frame.windows(4).any(|w| w == DTSHD_XLL_SYNC) {
        crate::DtsExtension::Lossless
    } else {
        crate::DtsExtension::HighRes
    }
}

/// Packs a DTS-HD MA / DTS:X access unit into a 32768-byte IEC 61937-5 HBR burst (type 0x0411).
pub fn pack_dtshd(frame: &[u8]) -> Option<Vec<u8>> {
    let payload_len = DTSHD_HDR.len() + 2 + frame.len();
    if frame.is_empty() || payload_len + 8 > DTSHD_BURST || frame.len() > u16::MAX as usize {
        return None;
    }
    let mut payload = Vec::with_capacity(payload_len);
    payload.extend_from_slice(&DTSHD_HDR);
    payload.extend_from_slice(&(frame.len() as u16).to_be_bytes());
    payload.extend_from_slice(frame);
    burst(DTSHD_BURST, TYPE_DTSHD_4, dtshd_length_code(payload.len())?, &payload)
}

/// Pd of a DTS-HD burst, in BYTES (unlike AC-3 and the DTS core, which count bits): the payload, padded so that the
/// preamble and the payload together are a multiple of 16 bytes. FFmpeg's spdif muxer, which receivers are tested
/// with, writes exactly this: a 2080-byte access unit gives 2104, not 2092. The padding itself is the zero fill.
fn dtshd_length_code(payload_len: usize) -> Option<u16> {
    let length = (payload_len + 8).next_multiple_of(16) - 8;
    (length + 8 <= DTSHD_BURST).then_some(length as u16)
}

/// Size of one burst of a MAT frame, in bytes.
pub const TRUEHD_BURST: usize = 61440;
const MAT_FRAME_SIZE: usize = 61424;
/// Nominal space of an access unit in the MAT frame, in bytes.
const TRUEHD_NOMINAL_AU_SPACING: i32 = 2560;

const MAT_START: [u8; 20] = [0x07, 0x9E, 0x00, 0x03, 0x84, 0x01, 0x01, 0x01, 0x80, 0x00, 0x56, 0xA5, 0x3B, 0xF4, 0x81, 0x83, 0x49, 0x80, 0x77, 0xE0];
const MAT_MIDDLE: [u8; 12] = [0xC3, 0xC1, 0x42, 0x49, 0x3B, 0xFA, 0x82, 0x83, 0x49, 0x80, 0x77, 0xE0];
const MAT_END: [u8; 16] = [0xC3, 0xC2, 0xC0, 0xC4, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x97, 0x11];

/// Where each code sits in a MAT frame.
fn mat_codes() -> [(usize, &'static [u8]); 3] {
    [(0, &MAT_START), (30708, &MAT_MIDDLE), (MAT_FRAME_SIZE - MAT_END.len(), &MAT_END)]
}

/// What the packer needs from the header of a TrueHD access unit.
#[derive(Default)]
struct TruehdUnit {
    input_timing: u16,
    output_timing: Option<u16>,
    samples_per_frame: Option<i32>,
}

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Bits<'_> {
    fn left(&self) -> usize {
        self.data.len() * 8 - self.pos
    }
    fn get(&mut self, n: usize) -> u32 {
        let mut v = 0;
        for _ in 0..n {
            v = v << 1 | ((self.data[self.pos / 8] >> (7 - self.pos % 8)) & 1) as u32;
            self.pos += 1;
        }
        v
    }
}

fn parse_truehd_unit(au: &[u8]) -> Option<TruehdUnit> {
    if au.len() < 4 {
        return None;
    }
    let mut unit = TruehdUnit { input_timing: u16::from_be_bytes([au[2], au[3]]), ..Default::default() };
    let data = &au[4..];
    if data.len() < 6 || data[..3] != [0xF8, 0x72, 0x6F] {
        return Some(unit);
    }
    // the major sync: the sample rate
    let ratebits = match data[3] {
        0xBA => data[4] >> 4,
        0xBB => data[5] >> 4,
        _ => return None,
    };
    unit.samples_per_frame = Some(40 << (ratebits & 3));
    if data.len() < 27 {
        return Some(unit);
    }
    let mut major = 28;
    if data[3] == 0xBA && data[25] & 1 == 1 {
        major += 2 + (data[26] >> 4) as usize * 2;
    }
    if major > data.len() {
        return Some(unit);
    }
    let mut bits = Bits { data: &data[major..], pos: 0 };
    let substreams = data[16] >> 4;
    if substreams == 0 {
        return Some(unit);
    }
    for _ in 0..substreams {
        if bits.left() < 16 {
            return Some(unit);
        }
        let extra = bits.get(1) == 1;
        bits.pos += 15;
        if extra {
            if bits.left() < 16 {
                return Some(unit);
            }
            bits.pos += 16;
        }
    }
    // the output timing sits in the restart header of the first substream, when there is one
    if bits.left() < 2 || bits.get(1) == 0 || bits.get(1) == 0 || bits.left() < 13 + 1 + 16 {
        return Some(unit);
    }
    if bits.get(13) != 0x31EA >> 1 {
        return Some(unit);
    }
    bits.pos += 1;
    unit.output_timing = Some(bits.get(16) as u16);
    Some(unit)
}

/// Packs TrueHD access units into MAT frames and bursts, as FFmpeg's spdif muxer does.
#[derive(Default)]
pub struct TruehdPacker {
    /// The MAT frame being filled.
    buffer: Vec<u8>,
    /// Timestamp of the first access unit that put data into the frame being filled.
    buffer_pts: Option<u64>,
    prev_time: u16,
    prev_size: i32,
    samples_per_frame: i32,
    output_timing: u16,
    output_timing_valid: bool,
    oi_delta: i32,
}

impl TruehdPacker {
    pub fn reset(&mut self) {
        *self = TruehdPacker::default();
    }

    /// Adds an access unit; returns the bursts of the MAT frames it completed, each with the timestamp of the
    /// first access unit in it.
    pub fn push(&mut self, pts_us: u64, au: &[u8]) -> Vec<(u64, Vec<u8>)> {
        let mut done = Vec::new();
        if au.len() < 10 {
            return done;
        }
        let Some(unit) = parse_truehd_unit(au) else { return done };
        if let Some(spf) = unit.samples_per_frame {
            self.samples_per_frame = spf;
        }
        if self.samples_per_frame == 0 {
            return done;
        }
        let spf = self.samples_per_frame;
        let max_padding = (MAT_FRAME_SIZE * 2) as i32;
        let mut padding = 0i32;
        let mut discontinuity = false;
        self.output_timing = self.output_timing.wrapping_add(spf as u16);
        if let Some(output_timing) = unit.output_timing {
            if self.output_timing_valid && output_timing != self.output_timing {
                // the output timing jumped: pad so that the input timing catches up
                let bytes_per_sample = TRUEHD_NOMINAL_AU_SPACING / spf;
                let current = output_timing.wrapping_sub(spf as u16).wrapping_sub(unit.input_timing) as i16 as i32;
                let discontinuity_padding = (self.oi_delta - current) * bytes_per_sample;
                let prev_padding = if self.prev_size != 0 { TRUEHD_NOMINAL_AU_SPACING - self.prev_size } else { 0 };
                discontinuity = true;
                padding = prev_padding + discontinuity_padding;
                if padding < 0 || padding > max_padding {
                    padding = 0;
                }
            }
            self.output_timing = output_timing;
            self.output_timing_valid = true;
        }
        if self.prev_size != 0 && !discontinuity {
            let delta_samples = unit.input_timing.wrapping_sub(self.prev_time) as i32;
            let delta_bytes = delta_samples * TRUEHD_NOMINAL_AU_SPACING / spf;
            padding = delta_bytes - self.prev_size;
            if padding < 0 || padding > max_padding {
                padding = 0;
            }
        }
        if self.output_timing_valid {
            self.oi_delta = self.output_timing.wrapping_sub(spf as u16).wrapping_sub(unit.input_timing) as i16 as i32;
        }

        let codes = mat_codes();
        let mut next = codes.iter().position(|c| self.buffer.len() <= c.0).unwrap_or(0);
        let mut total_size = au.len() as i32;
        let mut data = au;
        while padding > 0 || !data.is_empty() || codes[next].0 == self.buffer.len() {
            if codes[next].0 == self.buffer.len() {
                let code = codes[next].1;
                let mut code_left = code.len() as i32;
                self.buffer.extend_from_slice(code);
                next += 1;
                if next == codes.len() {
                    next = 0;
                    // the frame is complete: it becomes a burst and the next one starts
                    let frame = std::mem::take(&mut self.buffer);
                    let first = self.buffer_pts.take().unwrap_or(pts_us);
                    if let Some(burst) = burst(TRUEHD_BURST, TYPE_TRUEHD, MAT_FRAME_SIZE as u16, &frame) {
                        done.push((first, burst));
                    }
                    // the gap between two frames counts as well
                    code_left += (TRUEHD_BURST - MAT_FRAME_SIZE) as i32;
                }
                if padding > 0 {
                    // the code counts as padding
                    let counted = padding.min(code_left);
                    padding -= counted;
                    code_left -= counted;
                }
                total_size += code_left;
            }
            if padding > 0 {
                let insert = (codes[next].0 - self.buffer.len()).min(padding as usize);
                self.buffer.resize(self.buffer.len() + insert, 0);
                padding -= insert as i32;
                if padding > 0 {
                    continue;
                }
            }
            if !data.is_empty() {
                let insert = (codes[next].0 - self.buffer.len()).min(data.len());
                if insert > 0 && self.buffer_pts.is_none() {
                    self.buffer_pts = Some(pts_us);
                }
                self.buffer.extend_from_slice(&data[..insert]);
                data = &data[insert..];
            }
        }
        self.prev_size = total_size;
        self.prev_time = unit.input_timing;
        done
    }
}

/// Whether the data starts with an AC-3 syncframe.
pub fn is_ac3(frame: &[u8]) -> bool {
    frame.len() > 5 && frame[0] == 0x0B && frame[1] == 0x77 && (frame[5] >> 3) <= 8
}

/// The burst of one AC-3 syncframe (a Matroska packet of `A_AC3`).
pub fn pack_ac3(frame: &[u8]) -> Option<Vec<u8>> {
    if !is_ac3(frame) {
        return None;
    }
    let bsmod = (frame[5] & 7) as u16;
    // the length is in bits
    burst(AC3_BURST, TYPE_AC3 | (bsmod << 8), (frame.len() * 8) as u16, frame)
}

/// Number of audio blocks of the first (independent) E-AC-3 frame of an access unit, `None` when it is not E-AC-3.
pub fn eac3_blocks(access_unit: &[u8]) -> Option<u32> {
    if access_unit.len() < 6 || access_unit[0] != 0x0B || access_unit[1] != 0x77 || (access_unit[5] >> 3) <= 10 {
        return None;
    }
    let fscod = access_unit[4] >> 6;
    // with fscod 3 the next two bits are the sample rate code and the block count is six
    Some(if fscod == 3 { 6 } else { [1, 2, 3, 6][((access_unit[4] >> 4) & 3) as usize] })
}

/// Collects E-AC-3 access units until they make six blocks and wraps them into one burst.
#[derive(Default)]
pub struct Eac3Packer {
    pending: Vec<u8>,
    blocks: u32,
}

impl Eac3Packer {
    /// Adds an access unit; returns a burst when six blocks are complete. `None` also when the data is not E-AC-3.
    pub fn push(&mut self, access_unit: &[u8]) -> Option<Vec<u8>> {
        let blocks = eac3_blocks(access_unit)?;
        self.pending.extend_from_slice(access_unit);
        self.blocks += blocks;
        if self.blocks < 6 {
            return None;
        }
        let out = burst(EAC3_BURST, TYPE_EAC3, self.pending.len() as u16, &self.pending);
        self.reset();
        out
    }

    /// Forgets the collected data (after a seek).
    pub fn reset(&mut self) {
        self.pending.clear();
        self.blocks = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AC3: &[u8] = include_bytes!("../tests/tone.ac3");
    const AC3_SPDIF: &[u8] = include_bytes!("../tests/tone.ac3.spdif");
    const EAC3: &[u8] = include_bytes!("../tests/tone.eac3");
    const EAC3_SPDIF: &[u8] = include_bytes!("../tests/tone.eac3.spdif");

    /// The frames of a raw 5.1 AC-3 stream at 448 kbit/s and 48 kHz: 1792 bytes each.
    fn ac3_frames() -> Vec<&'static [u8]> {
        AC3.chunks(1792).collect()
    }

    /// The access units of a raw E-AC-3 stream, by the frame size field of each frame.
    fn eac3_units() -> Vec<&'static [u8]> {
        let mut units = Vec::new();
        let mut pos = 0;
        while pos + 4 <= EAC3.len() {
            let size = (((EAC3[pos + 2] as usize & 7) << 8 | EAC3[pos + 3] as usize) + 1) * 2;
            units.push(&EAC3[pos..pos + size]);
            pos += size;
        }
        units
    }

    const THD: &[u8] = include_bytes!("../tests/tone.thd");
    const THD_SPDIF: &[u8] = include_bytes!("../tests/tone.thd.spdif");
    const DTS: &[u8] = include_bytes!("../tests/tone.dts");
    const DTS_SPDIF: &[u8] = include_bytes!("../tests/tone.dts.spdif");

    /// The access units of a raw TrueHD stream: the first 12 bits of a unit are its length in 16-bit words.
    fn thd_units() -> Vec<&'static [u8]> {
        let mut units = Vec::new();
        let mut pos = 0;
        while pos + 4 <= THD.len() {
            let size = ((((THD[pos] & 0x0F) as usize) << 8) | THD[pos + 1] as usize) * 2;
            if size == 0 || pos + size > THD.len() {
                break;
            }
            units.push(&THD[pos..pos + size]);
            pos += size;
        }
        units
    }

    #[test]
    fn truehd_mat_bursts_match_ffmpegs_spdif_muxer_byte_for_byte() {
        let mut packer = TruehdPacker::default();
        let mut out = Vec::new();
        let mut firsts = Vec::new();
        for (i, unit) in thd_units().into_iter().enumerate() {
            for (pts, burst) in packer.push(i as u64 * 833, unit) {
                firsts.push(pts);
                out.extend(burst);
            }
        }
        assert_eq!(out.len(), THD_SPDIF.len(), "{} bursts", out.len() / TRUEHD_BURST);
        assert!(out == THD_SPDIF, "the bursts differ from FFmpeg's");
        assert_eq!(firsts[0], 0, "the first burst starts with the first access unit");
        assert!(firsts.windows(2).all(|w| w[1] > w[0]), "{firsts:?}");
    }

    #[test]
    fn dts_bursts_match_ffmpegs_spdif_muxer_byte_for_byte() {
        let frames: Vec<&[u8]> = DTS.chunks(1024).collect();
        assert_eq!(frames.len(), 24);
        assert_eq!(dts_core(frames[0]), Some((512, 1024)));
        let mut out = Vec::new();
        for frame in frames {
            out.extend(pack_dts(frame).unwrap());
        }
        assert_eq!(out.len(), DTS_SPDIF.len());
        assert!(out == DTS_SPDIF, "the bursts differ from FFmpeg's");
    }

    #[test]
    fn a_dts_extension_behind_the_core_is_left_out_and_other_data_is_refused() {
        let mut with_extension = DTS[..1024].to_vec();
        with_extension.extend([0x64, 0x58, 0x20, 0x25, 1, 2, 3, 4]);
        assert_eq!(pack_dts(&with_extension), pack_dts(&DTS[..1024]));
        assert!(pack_dts(&AC3[..1792]).is_none());
        assert!(pack_dts(&DTS[..100]).is_none(), "a truncated core");
    }

    #[test]
    fn dolby_digital_bursts_match_ffmpegs_spdif_muxer_byte_for_byte() {
        let frames = ac3_frames();
        assert_eq!(frames.len(), 8);
        let mut out = Vec::new();
        for frame in frames {
            out.extend(pack_ac3(frame).expect("a syncframe"));
        }
        assert_eq!(out.len(), AC3_SPDIF.len());
        assert_eq!(out, AC3_SPDIF);
    }

    #[test]
    fn dolby_digital_plus_bursts_match_ffmpegs_spdif_muxer_byte_for_byte() {
        let mut packer = Eac3Packer::default();
        let mut out = Vec::new();
        for unit in eac3_units() {
            assert_eq!(eac3_blocks(unit), Some(6));
            out.extend(packer.push(unit).expect("six blocks make a burst"));
        }
        assert_eq!(out.len(), EAC3_SPDIF.len());
        assert_eq!(out, EAC3_SPDIF);
    }

    #[test]
    fn the_preamble_has_the_sync_words_the_type_and_the_length() {
        let b = pack_ac3(ac3_frames()[0]).unwrap();
        let words: Vec<u16> = b[..8].chunks(2).map(|w| u16::from_le_bytes([w[0], w[1]])).collect();
        assert_eq!(words, [0xF872, 0x4E1F, 1, 1792 * 8]);
    }

    #[test]
    fn data_that_is_not_a_frame_is_refused() {
        assert!(pack_ac3(&[1, 2, 3, 4, 5, 6, 7]).is_none());
        assert!(pack_ac3(&[]).is_none());
        assert!(Eac3Packer::default().push(&[0; 16]).is_none());
        // an AC-3 frame is not E-AC-3 (bsid 8 or less) and the other way round
        assert!(eac3_blocks(ac3_frames()[0]).is_none());
        assert!(!is_ac3(eac3_units()[0]));
    }

    #[test]
    fn a_frame_that_does_not_fit_a_burst_is_refused() {
        let mut big = ac3_frames()[0].to_vec();
        big.resize(AC3_BURST, 0);
        assert!(pack_ac3(&big).is_none());
    }

    #[test]
    fn units_of_fewer_blocks_are_collected_until_six() {
        // three-block units (numblkscod 2) need two of them
        let mut unit = eac3_units()[0].to_vec();
        unit[4] = (unit[4] & 0xCF) | (2 << 4);
        let mut packer = Eac3Packer::default();
        assert_eq!(eac3_blocks(&unit), Some(3));
        assert!(packer.push(&unit).is_none());
        let burst = packer.push(&unit).expect("the second unit completes six blocks");
        assert_eq!(burst.len(), EAC3_BURST);
        let length = u16::from_le_bytes([burst[6], burst[7]]) as usize;
        assert_eq!(length, unit.len() * 2);
        // and a reset starts over
        packer.push(&unit);
        packer.reset();
        assert!(packer.push(&unit).is_none());
    }

    #[test]
    fn the_extension_of_a_dts_packet_tells_lossless_from_high_resolution() {
        use crate::DtsExtension::*;
        let core = [0x7F, 0xFE, 0x80, 0x01, 0, 0, 0, 0];
        assert_eq!(dts_extension(&core), None);
        let mut high_res = core.to_vec();
        high_res.extend_from_slice(&[0x64, 0x58, 0x20, 0x25, 0x1D, 0x95, 0xF2, 0x62]); // extension substream, X96
        assert_eq!(dts_extension(&high_res), HighRes);
        let mut lossless = core.to_vec();
        lossless.extend_from_slice(&[0x64, 0x58, 0x20, 0x25, 0xAA, 0x41, 0xA2, 0x95, 0x47]); // extension substream, XLL
        assert_eq!(dts_extension(&lossless), Lossless);
        // the lossless marker outside an extension substream is not taken for one
        let mut stray = core.to_vec();
        stray.extend_from_slice(&[0x41, 0xA2, 0x95, 0x47]);
        assert_eq!(dts_extension(&stray), None);
    }

    #[test]
    fn dtshd_packs_into_32k_hbr_burst_with_byte_length() {
        let mut frame = vec![0x7F, 0xFE, 0x80, 0x01, 0x00, 0x00, 0x00, 0x00];
        frame.extend_from_slice(&[0x64, 0x58, 0x20, 0x25, 0xAA, 0xBB]);
        assert!(has_dtshd_extension(&frame));
        assert!(!has_dtshd_extension(&frame[..8]));
        let burst = pack_dtshd(&frame).expect("valid DTS-HD HBR burst");
        assert_eq!(burst.len(), DTSHD_BURST);
        let words: Vec<u16> = burst[..8].chunks(2).map(|w| u16::from_le_bytes([w[0], w[1]])).collect();
        // 12 bytes of header and the 14-byte unit make 26; with the 8-byte preamble 34, padded to 48: Pd = 40
        assert_eq!(words, [SYNC_PA, SYNC_PB, TYPE_DTSHD_4, 40]);
    }

    /// Lengths measured on the German track of a DTS-HD MA 5.1 film with `ffmpeg -c copy -dtshd_rate 768000 -f spdif`:
    /// the access unit size and the Pd that FFmpeg wrote for it. They were the only bytes in which 400 bursts of this
    /// packer differed from FFmpeg's.
    #[test]
    fn dtshd_length_code_is_what_ffmpeg_writes() {
        for (unit, pd) in [(2080, 2104), (2740, 2760), (2744, 2760), (2752, 2776), (2756, 2776), (2760, 2776), (2768, 2792), (2776, 2792), (2784, 2808), (2792, 2808)] {
            let frame = vec![0x7F; unit];
            let burst = pack_dtshd(&frame).expect("valid DTS-HD HBR burst");
            assert_eq!(u16::from_le_bytes([burst[6], burst[7]]), pd, "unit of {unit} bytes");
            assert_eq!((pd as usize + 8) % 16, 0);
        }
        // the largest unit that still fits a burst, and one that does not
        assert!(pack_dtshd(&vec![0x7F; DTSHD_BURST - 8 - 12 - 8]).is_some());
        assert!(pack_dtshd(&vec![0x7F; DTSHD_BURST - 8 - 12 + 1]).is_none());
    }
}
