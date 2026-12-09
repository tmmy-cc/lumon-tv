//! IEC 61937: compressed audio carried over an HDMI or S/PDIF link that is set up for 16-bit stereo PCM.
//!
//! The receiver finds the bursts by their preamble (two sync words, a type code and a length) and decodes
//! the payload itself. The bursts are returned as the bytes of 16-bit little-endian samples, ready to be
//! written to a sound device opened as `S16_LE`, so the payload bytes are swapped in pairs.
//!
//! - Dolby Digital (AC-3): one syncframe of 1536 samples per burst of 6144 bytes, at the sample rate of the stream.
//! - Dolby Digital Plus (E-AC-3, also Atmos): the access units of six blocks (1536 samples) per burst of
//!   24576 bytes, at four times the sample rate.

const SYNC_PA: u16 = 0xF872;
const SYNC_PB: u16 = 0x4E1F;

/// Size of the burst of one AC-3 frame, in bytes.
pub const AC3_BURST: usize = 6144;
/// Size of the burst of six E-AC-3 blocks, in bytes.
pub const EAC3_BURST: usize = 24576;

const TYPE_AC3: u16 = 1;
const TYPE_EAC3: u16 = 21;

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
}
