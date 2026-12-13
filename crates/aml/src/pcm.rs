//! Software PCM conversion, ITU-R BS.775-1 stereo downmix, and Night Mode dynamic range compression.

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
}
