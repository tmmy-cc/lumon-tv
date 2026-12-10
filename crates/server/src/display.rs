//! What the connected display supports, from the HDMI transmitter's capability files, for the video settings.

use crate::App;
use axum::{extract::State, Json};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub dolby_vision: bool,
    pub hdr10: bool,
    pub hdr10_plus: bool,
    pub hlg: bool,
    pub audio: AudioCapabilities,
}

/// What the receiver or display accepts on HDMI, from its audio descriptors (`aud_cap`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioCapabilities {
    /// The most channels of linear PCM.
    pub pcm_channels: u8,
    pub ac3: bool,
    /// Dolby Digital Plus, which carries Atmos in its extension.
    pub eac3: bool,
    pub dts: bool,
    pub dts_hd: bool,
    /// Dolby TrueHD (and Atmos in it), sent as MAT.
    pub truehd: bool,
}

/// Reads the `CodingType, MaxChannels, ...` lines of `aud_cap`.
pub fn parse_audio(aud_cap: &str) -> AudioCapabilities {
    let mut caps = AudioCapabilities::default();
    for line in aud_cap.lines() {
        let mut fields = line.split(',').map(str::trim);
        let (Some(coding), Some(channels)) = (fields.next(), fields.next()) else { continue };
        let channels = channels.split_whitespace().next().and_then(|n| n.parse::<u8>().ok()).unwrap_or(0);
        match coding {
            "PCM" => caps.pcm_channels = caps.pcm_channels.max(channels),
            "AC-3" => caps.ac3 = true,
            "DTS" => caps.dts = true,
            "DTS-HD" => caps.dts_hd = true,
            "MAT" => caps.truehd = true,
            c if c.starts_with("Dolby_Digital+") => caps.eac3 = true,
            _ => {}
        }
    }
    caps
}

/// Reads `hdr_cap` and `dv_cap` of /sys/class/amhdmitx/amhdmitx0.
pub fn parse(hdr_cap: &str, dv_cap: &str, aud_cap: &str) -> Capabilities {
    let flag = |name: &str| hdr_cap.lines().any(|l| l.trim().strip_prefix(name).is_some_and(|rest| rest.trim_start_matches(':').trim() == "1"));
    Capabilities {
        // a display without it answers "Rx don't support DolbyVision"; one with it lists its modes
        dolby_vision: dv_cap.contains("VSVDB Version") || dv_cap.contains("support list") && !dv_cap.to_lowercase().contains("don't support"),
        hdr10: flag("SMPTE ST 2084"),
        hdr10_plus: flag("HDR10Plus Supported"),
        hlg: flag("Hybrid Log-Gamma"),
        audio: parse_audio(aud_cap),
    }
}

/// What the connected display and receiver support right now (nothing where the files do not exist).
pub fn read() -> Capabilities {
    let read = |name: &str| std::fs::read_to_string(format!("/sys/class/amhdmitx/amhdmitx0/{name}")).unwrap_or_default();
    parse(&read("hdr_cap"), &read("dv_cap"), &read("aud_cap"))
}

pub async fn get(State(_): State<App>) -> Json<Capabilities> {
    Json(read())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HDR_CAP: &str = "HDR10Plus Supported: 0\nHDR Static Metadata:\n    Supported EOTF:\n        Traditional SDR: 1\n        Traditional HDR: 1\n        SMPTE ST 2084: 1\n        Hybrid Log-Gamma: 1\n    Supported SMD type1: 1\n";
    const DV_CAP: &str = "DolbyVision RX support list:\nVSVDB Version: V2\n2160p60hz: 1\nParity: 0\n";

    const AUD_CAP: &str = "CodingType MaxChannels SamplingFreq SampleSize\nPCM, 8 ch, 32/44.1/48/88.2/96/176.4/192 kHz, 16/20/24 bit\nDTS, 6 ch, 44.1/48/88.2/96 kHz, MaxBitRate 1536kHz\nAC-3, 6 ch, 32/44.1/48 kHz, MaxBitRate 640kHz\nDTS-HD, 8 ch, 44.1/48/88.2/96/176.4/192 kHz, DepValue 0x3\nDolby_Digital+/ATMOS, 8 ch, 44.1/48 kHz, DepValue 0x3\nMAT, 8 ch, 44.1/48/88.2/96/176.4/192 kHz, DepValue 0x3\nOneBitAudio, 6 ch, 44.1 kHz, MaxBitRate 0kHz\nDolby Vendor Specific:\n  Ver:1.0,\n";

    #[test]
    fn a_projector_with_dolby_vision_hdr10_and_hlg() {
        let c = parse(HDR_CAP, DV_CAP, "");
        assert_eq!((c.dolby_vision, c.hdr10, c.hdr10_plus, c.hlg), (true, true, false, true));
    }

    #[test]
    fn a_receiver_with_atmos_and_truehd() {
        let a = parse_audio(AUD_CAP);
        assert_eq!(a, AudioCapabilities { pcm_channels: 8, ac3: true, eac3: true, dts: true, dts_hd: true, truehd: true });
        assert_eq!(parse_audio("PCM, 2 ch, 32/44.1/48 kHz, 16 bit\nAC-3, 6 ch, 48 kHz\n"), AudioCapabilities { pcm_channels: 2, ac3: true, ..Default::default() });
        assert_eq!(parse_audio(""), AudioCapabilities::default());
    }

    #[test]
    fn a_receiver_that_passes_nothing_on_has_no_hdr() {
        let hdr = "HDR10Plus Supported: 0\nHDR Static Metadata:\n    Supported EOTF:\n        Traditional SDR: 1\n        Traditional HDR: 0\n        SMPTE ST 2084: 0\n        Hybrid Log-Gamma: 0\n";
        let c = parse(hdr, "Rx don't support DolbyVision", "");
        assert_eq!(c, Capabilities::default());
    }

    #[test]
    fn hdr10_plus_is_read_from_its_own_line() {
        assert!(parse("HDR10Plus Supported: 1\n", "", "").hdr10_plus);
    }
}
