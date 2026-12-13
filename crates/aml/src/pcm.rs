//! Software audio decoding (AAC, FLAC, MP3/MP2/MP1, Vorbis, ALAC), PCM conversion,
//! ITU-R BS.775-1 stereo downmix, and Night Mode dynamic range compression.

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{
    CodecParameters, CodecType, Decoder, DecoderOptions, CODEC_TYPE_AAC, CODEC_TYPE_ALAC,
    CODEC_TYPE_FLAC, CODEC_TYPE_MP1, CODEC_TYPE_MP2, CODEC_TYPE_MP3, CODEC_TYPE_VORBIS,
};
use symphonia::core::formats::Packet;

/// Compressed audio formats decoded in software (Symphonia or runtime `libavcodec`) into linear PCM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwAudioCodec {
    Aac,
    Flac,
    Mp3,
    Mp2,
    Mp1,
    Vorbis,
    Alac,
    Opus,
    Wma,
    Ac3,
    Eac3,
    Dts,
    TrueHd,
}

impl SwAudioCodec {
    /// Recognises Matroska/container codec IDs always handled by the software audio decoder.
    pub fn from_codec(codec: &str) -> Option<Self> {
        match codec {
            c if c == "A_AAC" || c.starts_with("A_AAC/") => Some(SwAudioCodec::Aac),
            "A_FLAC" => Some(SwAudioCodec::Flac),
            "A_MPEG/L3" => Some(SwAudioCodec::Mp3),
            "A_MPEG/L2" => Some(SwAudioCodec::Mp2),
            "A_MPEG/L1" => Some(SwAudioCodec::Mp1),
            "A_VORBIS" => Some(SwAudioCodec::Vorbis),
            "A_ALAC" => Some(SwAudioCodec::Alac),
            "A_OPUS" if crate::lavc_audio::is_available() => Some(SwAudioCodec::Opus),
            "A_WMA" if crate::lavc_audio::is_available() => Some(SwAudioCodec::Wma),
            _ => None,
        }
    }

    /// Recognises passthrough codecs for software-decode fallback when passthrough is disabled
    /// (e.g. stereo downmix or Night Mode DRC on AC-3 / E-AC-3 / DTS / TrueHD).
    pub fn from_passthrough_fallback(codec: &str) -> Option<Self> {
        if !crate::lavc_audio::is_available() {
            return None;
        }
        match codec {
            "A_AC3" => Some(SwAudioCodec::Ac3),
            "A_EAC3" => Some(SwAudioCodec::Eac3),
            "A_DTS" => Some(SwAudioCodec::Dts),
            "A_TRUEHD" => Some(SwAudioCodec::TrueHd),
            _ => None,
        }
    }

    fn symphonia_type(self) -> Option<CodecType> {
        match self {
            SwAudioCodec::Aac => Some(CODEC_TYPE_AAC),
            SwAudioCodec::Flac => Some(CODEC_TYPE_FLAC),
            SwAudioCodec::Mp3 => Some(CODEC_TYPE_MP3),
            SwAudioCodec::Mp2 => Some(CODEC_TYPE_MP2),
            SwAudioCodec::Mp1 => Some(CODEC_TYPE_MP1),
            SwAudioCodec::Vorbis => Some(CODEC_TYPE_VORBIS),
            SwAudioCodec::Alac => Some(CODEC_TYPE_ALAC),
            _ => None,
        }
    }

    fn lavc_name(self) -> Option<&'static str> {
        match self {
            SwAudioCodec::Opus => Some("opus"),
            SwAudioCodec::Wma => Some("wmav2"),
            SwAudioCodec::Ac3 => Some("ac3"),
            SwAudioCodec::Eac3 => Some("eac3"),
            SwAudioCodec::Dts => Some("dca"),
            SwAudioCodec::TrueHd => Some("truehd"),
            _ => None,
        }
    }
}

/// Normalises container `CodecPrivate` bytes into the layout expected by Symphonia's codec decoders.
pub fn normalize_extra_data(codec: SwAudioCodec, raw: &[u8]) -> Vec<u8> {
    match codec {
        SwAudioCodec::Flac => {
            if raw.starts_with(b"fLaC") && raw.len() >= 42 {
                // Matroska A_FLAC: 4-byte "fLaC" + 4-byte metadata block header + 34-byte STREAMINFO.
                raw[8..42].to_vec()
            } else if raw.len() >= 38 && (raw[0] & 0x7f) == 0 {
                // MP4 dfLa payload: 4-byte STREAMINFO block header + 34-byte STREAMINFO.
                raw[4..38].to_vec()
            } else {
                raw.to_vec()
            }
        }
        SwAudioCodec::Alac => {
            if raw.len() >= 36 && &raw[4..8] == b"alac" {
                raw[12..36].to_vec()
            } else {
                raw.to_vec()
            }
        }
        SwAudioCodec::Vorbis => {
            // Matroska A_VORBIS stores Xiph-laced [2, len1, len2, ident, comment, setup];
            // Symphonia expects [ident, setup] concatenated.
            if raw.first() == Some(&2) {
                let mut pos = 1usize;
                let mut read_xiph = || -> Option<usize> {
                    let mut total = 0usize;
                    loop {
                        let b = *raw.get(pos)?;
                        pos += 1;
                        total += b as usize;
                        if b < 255 {
                            return Some(total);
                        }
                    }
                };
                if let (Some(len1), Some(len2)) = (read_xiph(), read_xiph()) {
                    if let (Some(ident), Some(setup)) = (raw.get(pos..pos + len1), raw.get(pos + len1 + len2..)) {
                        let mut out = Vec::with_capacity(ident.len() + setup.len());
                        out.extend_from_slice(ident);
                        out.extend_from_slice(setup);
                        return out;
                    }
                }
            }
            raw.to_vec()
        }
        _ => raw.to_vec(),
    }
}

enum SwBackend {
    Symphonia {
        decoder: Box<dyn Decoder>,
        sample_buf: Option<SampleBuffer<f32>>,
    },
    Lavc(crate::lavc_audio::LavcAudioDecoder),
}

/// Software audio packet decoder producing interleaved `[-1.0, 1.0]` `f32` samples.
pub struct SwAudioDecoder {
    backend: SwBackend,
    channels: usize,
}

impl SwAudioDecoder {
    pub fn new(codec: SwAudioCodec, sample_rate: u32, channels: u32, extra_data: &[u8]) -> Result<Self, String> {
        if let Some(sym_type) = codec.symphonia_type() {
            let mut params = CodecParameters::new();
            params.for_codec(sym_type);
            if sample_rate > 0 {
                params.with_sample_rate(sample_rate);
            }
            let norm = normalize_extra_data(codec, extra_data);
            if !norm.is_empty() {
                params.with_extra_data(norm.into_boxed_slice());
            }
            let decoder = symphonia::default::get_codecs()
                .make(&params, &DecoderOptions::default())
                .map_err(|e| format!("software audio decoder init ({codec:?}): {e}"))?;
            return Ok(Self {
                backend: SwBackend::Symphonia { decoder, sample_buf: None },
                channels: channels.max(1) as usize,
            });
        }
        if let Some(name) = codec.lavc_name() {
            let dec = crate::lavc_audio::LavcAudioDecoder::new(name, sample_rate, channels)?;
            return Ok(Self {
                backend: SwBackend::Lavc(dec),
                channels: channels.max(1) as usize,
            });
        }
        Err(format!("unsupported software audio codec: {codec:?}"))
    }

    /// Resets internal decoder state after a seek.
    pub fn reset(&mut self) {
        match &mut self.backend {
            SwBackend::Symphonia { decoder, .. } => decoder.reset(),
            SwBackend::Lavc(dec) => dec.reset(),
        }
    }

    /// Decodes a single container packet into interleaved `f32` samples and the decoded channel count.
    pub fn decode_packet(&mut self, data: &[u8]) -> (Vec<f32>, usize) {
        if data.is_empty() {
            return (Vec::new(), self.channels);
        }
        match &mut self.backend {
            SwBackend::Symphonia { decoder, sample_buf } => {
                let pkt = Packet::new_from_slice(0, 0, 0, data);
                let Ok(audio_buf) = decoder.decode(&pkt) else {
                    return (Vec::new(), self.channels);
                };
                let frames = audio_buf.frames();
                if frames == 0 {
                    return (Vec::new(), self.channels);
                }
                let spec = *audio_buf.spec();
                let ch = spec.channels.count().max(1);
                self.channels = ch;
                let needed = frames as u64;
                let buf = sample_buf.get_or_insert_with(|| SampleBuffer::<f32>::new(needed, spec));
                if buf.capacity() < frames * ch {
                    *buf = SampleBuffer::<f32>::new(needed, spec);
                }
                buf.copy_interleaved_ref(audio_buf);
                (buf.samples().to_vec(), ch)
            }
            SwBackend::Lavc(dec) => dec.decode_packet(data),
        }
    }
}

/// Raw PCM sample layout carried in container audio tracks (`A_PCM/*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PcmFormat {
    S16Le,
    S16Be,
    S24Le,
    S24Be,
    S32Le,
    F32Le,
}

impl PcmFormat {
    /// Recognises Matroska/container PCM codec IDs.
    pub fn from_codec(codec: &str, bit_depth: u32) -> Option<Self> {
        match codec {
            "A_PCM/INT/LIT" => match bit_depth {
                24 => Some(PcmFormat::S24Le),
                32 => Some(PcmFormat::S32Le),
                _ => Some(PcmFormat::S16Le),
            },
            "A_PCM/INT/BIG" => match bit_depth {
                24 => Some(PcmFormat::S24Be),
                _ => Some(PcmFormat::S16Be),
            },
            "A_PCM/FLOAT/IEEE" => Some(PcmFormat::F32Le),
            _ => None,
        }
    }

    pub fn bytes_per_sample(self) -> usize {
        match self {
            PcmFormat::S16Le | PcmFormat::S16Be => 2,
            PcmFormat::S24Le | PcmFormat::S24Be => 3,
            PcmFormat::S32Le | PcmFormat::F32Le => 4,
        }
    }
}

/// Decodes raw PCM bytes into normalized `[-1.0, 1.0]` interleaved `f32` samples.
pub fn decode_pcm_to_f32(data: &[u8], format: PcmFormat) -> Vec<f32> {
    let bps = format.bytes_per_sample();
    let count = data.len() / bps;
    let mut out = Vec::with_capacity(count);
    for chunk in data.chunks_exact(bps) {
        let sample = match format {
            PcmFormat::S16Le => i16::from_le_bytes([chunk[0], chunk[1]]) as f32 / 32768.0,
            PcmFormat::S16Be => i16::from_be_bytes([chunk[0], chunk[1]]) as f32 / 32768.0,
            PcmFormat::S24Le => {
                let raw = ((chunk[2] as i8 as i32) << 16) | ((chunk[1] as i32) << 8) | (chunk[0] as i32);
                raw as f32 / 8_388_608.0
            }
            PcmFormat::S24Be => {
                let raw = ((chunk[0] as i8 as i32) << 16) | ((chunk[1] as i32) << 8) | (chunk[2] as i32);
                raw as f32 / 8_388_608.0
            }
            PcmFormat::S32Le => i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) as f32 / 2_147_483_648.0,
            PcmFormat::F32Le => f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]).clamp(-1.0, 1.0),
        };
        out.push(sample);
    }
    out
}

/// ITU-R BS.775-1 multichannel-to-stereo downmix (handles 1, 2, 3, 4, 5, 6 and 8 channels).
pub fn downmix_to_stereo(samples: &[f32], channels: usize) -> Vec<f32> {
    if channels == 0 {
        return Vec::new();
    }
    if channels == 2 {
        return samples.to_vec();
    }
    let frames = samples.len() / channels;
    let mut out = Vec::with_capacity(frames * 2);
    const SQRT_HALF: f32 = std::f32::consts::FRAC_1_SQRT_2;
    for frame in samples.chunks_exact(channels) {
        let (l, r) = match channels {
            1 => (frame[0], frame[0]),
            // 3.0 (L, R, C)
            3 => {
                let norm = 1.0 / (1.0 + SQRT_HALF);
                ((frame[0] + SQRT_HALF * frame[2]) * norm, (frame[1] + SQRT_HALF * frame[2]) * norm)
            }
            // 4.0 (L, R, Ls, Rs)
            4 => {
                let norm = 1.0 / (1.0 + SQRT_HALF);
                ((frame[0] + SQRT_HALF * frame[2]) * norm, (frame[1] + SQRT_HALF * frame[3]) * norm)
            }
            // 5.0 (L, R, C, Ls, Rs)
            5 => {
                let norm = 1.0 / (1.0 + 2.0 * SQRT_HALF);
                ((frame[0] + SQRT_HALF * frame[2] + SQRT_HALF * frame[3]) * norm, (frame[1] + SQRT_HALF * frame[2] + SQRT_HALF * frame[4]) * norm)
            }
            // 5.1 (L, R, C, LFE, Ls, Rs)
            6 => {
                let norm = 1.0 / (1.0 + 2.0 * SQRT_HALF);
                ((frame[0] + SQRT_HALF * frame[2] + SQRT_HALF * frame[4]) * norm, (frame[1] + SQRT_HALF * frame[2] + SQRT_HALF * frame[5]) * norm)
            }
            // 7.1 (L, R, C, LFE, Lb, Rb, Ls, Rs)
            _ => {
                let norm = 1.0 / (1.0 + 3.0 * SQRT_HALF);
                (
                    (frame[0] + SQRT_HALF * frame[2] + SQRT_HALF * frame[4] + SQRT_HALF * frame[6]) * norm,
                    (frame[1] + SQRT_HALF * frame[2] + SQRT_HALF * frame[5] + SQRT_HALF * frame[7]) * norm,
                )
            }
        };
        out.push(l.clamp(-1.0, 1.0));
        out.push(r.clamp(-1.0, 1.0));
    }
    out
}

/// Smooth dynamic-range compressor for quiet-listening Night Mode.
/// Lifts quiet dialogue while attenuating loud transients using an envelope follower + soft limiter.
pub struct NightModeDrc {
    envelope: f32,
    attack_coeff: f32,
    release_coeff: f32,
}

impl NightModeDrc {
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(8000) as f32;
        Self {
            envelope: 0.0,
            attack_coeff: (-1.0 / (0.010 * sr)).exp(),
            release_coeff: (-1.0 / (0.250 * sr)).exp(),
        }
    }

    pub fn process_in_place(&mut self, samples: &mut [f32], channels: usize) {
        if channels == 0 {
            return;
        }
        const THRESHOLD: f32 = 0.063; // ~ -24 dBFS
        const RATIO: f32 = 4.0;
        const MAKEUP: f32 = 2.0; // +6 dB
        for frame in samples.chunks_exact_mut(channels) {
            let peak = frame.iter().fold(0.0f32, |acc, &s| acc.max(s.abs()));
            let coeff = if peak > self.envelope { self.attack_coeff } else { self.release_coeff };
            self.envelope = coeff * self.envelope + (1.0 - coeff) * peak;
            let gain = if self.envelope > THRESHOLD {
                let over = self.envelope / THRESHOLD;
                over.powf(1.0 / RATIO - 1.0) * MAKEUP
            } else {
                MAKEUP
            };
            for s in frame.iter_mut() {
                // Soft limiter keeps peaks smooth without harsh clipping.
                let y = *s * gain;
                *s = y.tanh();
            }
        }
    }
}

/// Converts normalized `f32` samples to packed `S16_LE` bytes for ALSA.
pub fn f32_to_s16_le(samples: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_16_24_and_float_pcm_to_s16_le() {
        let s16 = decode_pcm_to_f32(&[0x00, 0x40, 0x00, 0xC0], PcmFormat::S16Le);
        assert!((s16[0] - 0.5).abs() < 1e-3 && (s16[1] + 0.5).abs() < 1e-3);

        let s24 = decode_pcm_to_f32(&[0x00, 0x00, 0x40], PcmFormat::S24Le);
        assert!((s24[0] - 0.5).abs() < 1e-4);

        let f32_bytes = 0.25f32.to_le_bytes();
        let f = decode_pcm_to_f32(&f32_bytes, PcmFormat::F32Le);
        assert!((f[0] - 0.25).abs() < 1e-6);

        let back = f32_to_s16_le(&s16);
        assert_eq!(back.len(), 4);
    }

    #[test]
    fn downmixes_51_to_stereo_preserving_center_equally() {
        // 5.1: L=0, R=0, C=1.0, LFE=0, Ls=0, Rs=0
        let stereo = downmix_to_stereo(&[0.0, 0.0, 1.0, 0.0, 0.0, 0.0], 6);
        assert_eq!(stereo.len(), 2);
        assert!((stereo[0] - stereo[1]).abs() < 1e-6);
        assert!(stereo[0] > 0.25 && stereo[0] < 0.35);
    }

    #[test]
    fn night_mode_boosts_quiet_dialogue_and_tames_loud_peaks() {
        let mut drc = NightModeDrc::new(48000);
        let mut quiet = vec![0.02f32; 200];
        drc.process_in_place(&mut quiet, 2);
        assert!(quiet[198] > 0.035, "quiet signal should be boosted: {}", quiet[198]);

        let mut loud = vec![0.95f32; 2000];
        drc.process_in_place(&mut loud, 2);
        assert!(loud[1998] < 0.85, "loud sustained peak should be compressed: {}", loud[1998]);
    }

    #[test]
    fn recognizes_software_audio_codecs() {
        assert_eq!(SwAudioCodec::from_codec("A_AAC"), Some(SwAudioCodec::Aac));
        assert_eq!(SwAudioCodec::from_codec("A_AAC/MPEG4/LC"), Some(SwAudioCodec::Aac));
        assert_eq!(SwAudioCodec::from_codec("A_FLAC"), Some(SwAudioCodec::Flac));
        assert_eq!(SwAudioCodec::from_codec("A_MPEG/L3"), Some(SwAudioCodec::Mp3));
        assert_eq!(SwAudioCodec::from_codec("A_MPEG/L2"), Some(SwAudioCodec::Mp2));
        assert_eq!(SwAudioCodec::from_codec("A_VORBIS"), Some(SwAudioCodec::Vorbis));
        assert_eq!(SwAudioCodec::from_codec("A_ALAC"), Some(SwAudioCodec::Alac));
        assert_eq!(SwAudioCodec::from_codec("A_AC3"), None);
    }

    #[test]
    fn normalizes_flac_alac_and_vorbis_extra_data() {
        let streaminfo = vec![0x11u8; 34];
        let mut mkv_flac = b"fLaC".to_vec();
        mkv_flac.extend_from_slice(&[0x80, 0x00, 0x00, 0x22]);
        mkv_flac.extend_from_slice(&streaminfo);
        assert_eq!(normalize_extra_data(SwAudioCodec::Flac, &mkv_flac), streaminfo);

        let mut mp4_dfla = vec![0x00, 0x00, 0x00, 0x22];
        mp4_dfla.extend_from_slice(&streaminfo);
        assert_eq!(normalize_extra_data(SwAudioCodec::Flac, &mp4_dfla), streaminfo);

        let mut alac_box = vec![0, 0, 0, 36];
        alac_box.extend_from_slice(b"alac");
        alac_box.extend_from_slice(&[0, 0, 0, 0]);
        alac_box.extend_from_slice(&[0x22u8; 24]);
        assert_eq!(normalize_extra_data(SwAudioCodec::Alac, &alac_box), vec![0x22u8; 24]);

        // Matroska Xiph-laced Vorbis: [2, len(ident)=4, len(comment)=3, ident, comment, setup]
        let mkv_vorbis = vec![2, 4, 3, 1, 2, 3, 4, 9, 9, 9, 5, 6];
        assert_eq!(normalize_extra_data(SwAudioCodec::Vorbis, &mkv_vorbis), vec![1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn decodes_a_flac_constant_frame_via_symphonia() {
        // Minimal 34-byte FLAC STREAMINFO: blocksize=16..16, 48000 Hz, 1 ch, 16-bit.
        let mut si = [0u8; 34];
        si[0..2].copy_from_slice(&16u16.to_be_bytes());
        si[2..4].copy_from_slice(&16u16.to_be_bytes());
        // 20-bit sample_rate (48000 = 0x0BB80) | 3-bit (ch-1=0) | 5-bit (bps-1=15=0x0F) | 36-bit total_samples (16)
        let packed: u64 = (48_000u64 << 44) | (0u64 << 41) | (15u64 << 36) | 16u64;
        si[10..18].copy_from_slice(&packed.to_be_bytes());

        // Build a valid FLAC frame with 16 constant samples = 16384 (~0.5).
        let mut frame = vec![
            0xFF, 0xF8, // sync + fixed blocksize
            0x6A, // blocksize=6 (read 8-bit bs-1), sample_rate=10 (48 kHz)
            0x08, // mono, 16-bit
            0x00, // UTF-8 frame number 0
            15,   // blocksize - 1 = 15 (16 samples)
        ];
        // CRC-8 (poly 0x07) over header
        let mut crc8 = 0u8;
        for &b in &frame {
            crc8 ^= b;
            for _ in 0..8 {
                crc8 = if (crc8 & 0x80) != 0 { (crc8 << 1) ^ 0x07 } else { crc8 << 1 };
            }
        }
        frame.push(crc8);
        // Subframe: 1-bit pad (0) + 6-bit type CONSTANT (0) + 1-bit wasted (0) = 0x00, then 16-bit big-endian sample 16384
        frame.push(0x00);
        frame.extend_from_slice(&16384i16.to_be_bytes());
        // CRC-16 (poly 0x8005) over frame
        let mut crc16 = 0u16;
        for &b in &frame {
            crc16 ^= (b as u16) << 8;
            for _ in 0..8 {
                crc16 = if (crc16 & 0x8000) != 0 { (crc16 << 1) ^ 0x8005 } else { crc16 << 1 };
            }
        }
        frame.extend_from_slice(&crc16.to_be_bytes());

        let mut dec = SwAudioDecoder::new(SwAudioCodec::Flac, 48000, 1, &si).expect("flac init");
        let (samples, ch) = dec.decode_packet(&frame);
        assert_eq!(ch, 1);
        assert_eq!(samples.len(), 16);
        assert!((samples[0] - 0.5).abs() < 1e-3, "got {}", samples[0]);
        dec.reset();
    }
}
