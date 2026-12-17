//! Amlogic hardware bitstream framing for VP9, AV1, VC-1 (WVC1/WMV3) and MPEG-4 part 2.
//!
//! Follows the vendor decoder's frame headers (`vp9_update_frame_header`, `av1_write_obu_with_header`,
//! `wvc1`/`wmv3` headers) so the hardware decoder receives the exact packet wrappers the
//! firmware expects.

const AMLV_MAGIC: [u8; 8] = [0, 0, 0, 1, b'A', b'M', b'L', b'V'];

/// Wraps a VP9 frame or superframe in Amlogic's 16-byte `AMLV` frame headers.
///
/// Superframes (trailing marker byte `(m & 0xe0) == 0xc0` with matching leading marker) are
/// split into individual subframes, each prefixed with its own 16-byte header.
pub fn vp9_frame_aml(packet: &[u8]) -> Vec<u8> {
    if packet.is_empty() {
        return Vec::new();
    }
    let frames = vp9_subframes(packet);
    let total_payload: usize = frames.iter().map(|f| f.len()).sum();
    let mut out = Vec::with_capacity(total_payload + frames.len() * 16);
    for frame in frames {
        let sz = (frame.len() as u32).wrapping_add(4);
        out.extend_from_slice(&sz.to_be_bytes());
        out.extend_from_slice(&(!sz).to_be_bytes());
        out.extend_from_slice(&AMLV_MAGIC);
        out.extend_from_slice(frame);
    }
    out
}

fn vp9_subframes(packet: &[u8]) -> Vec<&[u8]> {
    let dsize = packet.len();
    let marker = packet[dsize - 1];
    if (marker & 0xe0) == 0xc0 {
        let frame_count = ((marker & 0x07) + 1) as usize;
        let mag = (((marker >> 3) & 0x03) + 1) as usize;
        let index_sz = 2 + mag * frame_count;
        if dsize >= index_sz && packet[dsize - index_sz] == marker {
            let mut sizes = Vec::with_capacity(frame_count);
            let mut ptr = dsize - index_sz + 1;
            let mut total = 0usize;
            for _ in 0..frame_count {
                let mut sz = 0usize;
                for b in 0..mag {
                    sz |= (packet[ptr + b] as usize) << (b * 8);
                }
                ptr += mag;
                total += sz;
                sizes.push(sz);
            }
            if total <= dsize - index_sz {
                let mut out = Vec::with_capacity(frame_count);
                let mut off = 0usize;
                for sz in sizes {
                    out.push(&packet[off..off + sz]);
                    off += sz;
                }
                return out;
            }
        }
    }
    vec![packet]
}

/// Wraps an AV1 temporal unit (sequence of OBUs in low-overhead bitstream format) in
/// Amlogic's 20-byte `AMLV` + 4-byte fixed ULEB128 OBU headers.
pub fn av1_frame_aml(packet: &[u8]) -> Vec<u8> {
    if packet.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(packet.len() + 64);
    let mut pos = 0usize;
    while pos < packet.len() {
        let start = pos;
        let hdr = packet[pos];
        pos += 1;
        let has_ext = (hdr & 0x04) != 0;
        let has_size = (hdr & 0x02) != 0;
        if has_ext {
            if pos >= packet.len() {
                break;
            }
            pos += 1;
        }
        let payload_len = if has_size {
            let Some((val, used)) = read_uleb128(&packet[pos..]) else { break };
            pos += used;
            val as usize
        } else {
            packet.len() - pos
        };
        let end = (pos + payload_len).min(packet.len());
        let obu = &packet[start..end];
        pos = end;

        let obu_size = (obu.len() as u32).wrapping_add(4);
        let total = obu_size.wrapping_add(4);
        out.extend_from_slice(&total.to_be_bytes());
        out.extend_from_slice(&(!total).to_be_bytes());
        out.extend_from_slice(&AMLV_MAGIC);
        // 4-byte fixed-size ULEB128 encoding of obu_size (aom_uleb_encode_fixed_size)
        out.push(((obu_size & 0x7f) as u8) | 0x80);
        out.push((((obu_size >> 7) & 0x7f) as u8) | 0x80);
        out.push((((obu_size >> 14) & 0x7f) as u8) | 0x80);
        out.push(((obu_size >> 21) & 0x7f) as u8);
        out.extend_from_slice(obu);
    }
    out
}

fn read_uleb128(data: &[u8]) -> Option<(u64, usize)> {
    let mut val = 0u64;
    for (i, &b) in data.iter().take(8).enumerate() {
        val |= ((b & 0x7f) as u64) << (i * 7);
        if (b & 0x80) == 0 {
            return Some((val, i + 1));
        }
    }
    None
}

/// Frames a VC-1 Advanced Profile (`WVC1`) access unit for Amlogic `VFORMAT_VC1`.
pub fn wvc1_frame_aml(packet: &[u8], extradata: &[u8], keyframe: bool) -> Vec<u8> {
    let has_start = packet.len() >= 4
        && packet[0] == 0
        && packet[1] == 0
        && packet[2] == 1
        && (packet[3] == 0x0d || packet[3] == 0x0f);
    let seq = if keyframe { strip_vc1_binding_byte(extradata) } else { &[] };
    let mut out = Vec::with_capacity(seq.len() + 4 + packet.len());
    out.extend_from_slice(seq);
    if !has_start {
        out.extend_from_slice(&[0, 0, 1, 0x0d]);
    }
    out.extend_from_slice(packet);
    out
}

/// ASF/MKV VC-1 extradata often starts with a 1-byte binding length before `00 00 01 0F`.
fn strip_vc1_binding_byte(extradata: &[u8]) -> &[u8] {
    if extradata.len() >= 5 && extradata[1..5] == [0, 0, 1, 0x0f] {
        &extradata[1..]
    } else {
        extradata
    }
}

/// Frames a WMV3 (VC-1 Simple/Main Profile) access unit with Amlogic's sequence + frame headers.
pub fn wmv3_frame_aml(packet: &[u8], extradata: &[u8], width: u32, height: u32, keyframe: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(extradata.len() + 48 + packet.len());
    if keyframe {
        let mut hdr = [0u8; 26];
        hdr[0..4].copy_from_slice(&[0, 0, 1, 0x10]);
        let data_len = extradata.len() + 4;
        hdr[4] = 0;
        hdr[5] = ((data_len >> 16) & 0xff) as u8;
        hdr[6] = 0x88;
        hdr[7] = ((data_len >> 8) & 0xff) as u8;
        hdr[8] = (data_len & 0xff) as u8;
        hdr[9] = 0x88;
        hdr[10..16].copy_from_slice(&[0xff, 0xff, 0x88, 0xff, 0xff, 0x88]);
        let sum: u32 = hdr[4..16].iter().map(|&b| b as u32).sum();
        hdr[16] = ((sum >> 8) & 0xff) as u8;
        hdr[17] = (sum & 0xff) as u8;
        hdr[18] = 0x88;
        hdr[19] = ((sum >> 8) & 0xff) as u8;
        hdr[20] = (sum & 0xff) as u8;
        hdr[21] = 0x88;
        hdr[22] = ((width >> 8) & 0xff) as u8;
        hdr[23] = (width & 0xff) as u8;
        hdr[24] = ((height >> 8) & 0xff) as u8;
        hdr[25] = (height & 0xff) as u8;
        out.extend_from_slice(&hdr);
        out.extend_from_slice(extradata);
    }
    let mut fhdr = [0u8; 22];
    fhdr[0..4].copy_from_slice(&[0, 0, 1, 0x0d]);
    let sz = packet.len();
    fhdr[4] = 0;
    fhdr[5] = ((sz >> 16) & 0xff) as u8;
    fhdr[6] = 0x88;
    fhdr[7] = ((sz >> 8) & 0xff) as u8;
    fhdr[8] = (sz & 0xff) as u8;
    fhdr[9] = 0x88;
    fhdr[10..16].copy_from_slice(&[0xff, 0xff, 0x88, 0xff, 0xff, 0x88]);
    let sum: u32 = fhdr[4..16].iter().map(|&b| b as u32).sum();
    fhdr[16] = ((sum >> 8) & 0xff) as u8;
    fhdr[17] = (sum & 0xff) as u8;
    fhdr[18] = 0x88;
    fhdr[19] = ((sum >> 8) & 0xff) as u8;
    fhdr[20] = (sum & 0xff) as u8;
    fhdr[21] = 0x88;
    out.extend_from_slice(&fhdr);
    out.extend_from_slice(packet);
    out
}

/// Prepends MPEG-4 Part 2 VOL extradata on keyframes when not already present.
pub fn mpeg4_frame_aml(packet: &[u8], extradata: &[u8], keyframe: bool) -> Vec<u8> {
    if keyframe && !extradata.is_empty() && !packet.starts_with(&[0, 0, 1, 0xb0]) {
        let mut out = Vec::with_capacity(extradata.len() + packet.len());
        out.extend_from_slice(extradata);
        out.extend_from_slice(packet);
        out
    } else {
        packet.to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vp9_single_frame_gets_amlv_header() {
        let pkt = [0x82u8, 0x49, 0x83, 0x42, 0x00];
        let framed = vp9_frame_aml(&pkt);
        assert_eq!(framed.len(), 16 + pkt.len());
        assert_eq!(&framed[0..4], &9u32.to_be_bytes());
        assert_eq!(&framed[4..8], &(!9u32).to_be_bytes());
        assert_eq!(&framed[8..16], &AMLV_MAGIC);
        assert_eq!(&framed[16..], &pkt);
    }

    #[test]
    fn vp9_superframe_splits_into_two_amlv_headers() {
        // Two frames of length 3 and 2, mag=1 (1-byte sizes), marker = 0xc0 | (0<<3) | 1 = 0xc1
        let pkt = [1u8, 2, 3, 4, 5, 0xc1, 3, 2, 0xc1];
        let framed = vp9_frame_aml(&pkt);
        assert_eq!(framed.len(), 16 + 3 + 16 + 2);
        assert_eq!(&framed[0..4], &7u32.to_be_bytes());
        assert_eq!(&framed[16..19], &[1, 2, 3]);
        assert_eq!(&framed[19..23], &6u32.to_be_bytes());
        assert_eq!(&framed[35..37], &[4, 5]);
    }

    #[test]
    fn av1_temporal_unit_wraps_each_obu_with_20_byte_header() {
        // Two minimal OBUs with has_size=1: [hdr=0x12, size=2, 0xAA, 0xBB] and [hdr=0x32, size=1, 0xCC]
        let pkt = [0x12u8, 2, 0xAA, 0xBB, 0x32, 1, 0xCC];
        let framed = av1_frame_aml(&pkt);
        assert_eq!(framed.len(), 20 + 4 + 20 + 3);
        // First OBU: len=4 -> obu_size=8, total=12
        assert_eq!(&framed[0..4], &12u32.to_be_bytes());
        assert_eq!(&framed[4..8], &(!12u32).to_be_bytes());
        assert_eq!(&framed[8..16], &AMLV_MAGIC);
        assert_eq!(&framed[16..20], &[0x88, 0x80, 0x80, 0x00]);
        assert_eq!(&framed[20..24], &[0x12, 2, 0xAA, 0xBB]);
    }

    #[test]
    fn wvc1_prepends_sequence_header_and_frame_start_code() {
        let extra = [0x01u8, 0, 0, 1, 0x0f, 0xaa];
        let framed = wvc1_frame_aml(&[0xde, 0xad], &extra, true);
        assert_eq!(framed, [0, 0, 1, 0x0f, 0xaa, 0, 0, 1, 0x0d, 0xde, 0xad]);
        let already = wvc1_frame_aml(&[0, 0, 1, 0x0d, 0xbe], &extra, false);
        assert_eq!(already, [0, 0, 1, 0x0d, 0xbe]);
    }

    #[test]
    fn wmv3_emits_sequence_and_frame_headers_on_keyframe() {
        let framed = wmv3_frame_aml(&[1, 2, 3], &[0x11, 0x22, 0x33, 0x44], 1280, 720, true);
        assert_eq!(&framed[0..4], &[0, 0, 1, 0x10]);
        assert_eq!(&framed[22..26], &[0x05, 0x00, 0x02, 0xd0]);
        assert_eq!(&framed[26..30], &[0x11, 0x22, 0x33, 0x44]);
        assert_eq!(&framed[30..34], &[0, 0, 1, 0x0d]);
        assert_eq!(&framed[52..], &[1, 2, 3]);
    }
}
