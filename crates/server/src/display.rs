//! What the connected display supports, from the HDMI transmitter's capability files, for the video settings
//! and the Display capabilities section.

use crate::App;
use axum::{extract::State, Json};
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub dolby_vision: bool,
    pub hdr10: bool,
    pub hdr10_plus: bool,
    pub hlg: bool,
    pub audio: AudioCapabilities,
    pub hdmi: HdmiCapabilities,
}

/// Detailed HDMI link, display mode, colour depth, Dolby Vision and speaker capabilities from `amhdmitx0`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HdmiCapabilities {
    pub product_name: Option<String>,
    pub manufacturer: Option<String>,
    pub sink_type: Option<String>,
    pub physical_size: Option<String>,
    pub current_mode: Option<String>,
    pub current_hdr: Option<String>,
    pub max_tmds_mhz: Option<u32>,
    pub max_frl_rate: u8,
    pub allm: bool,
    pub dv_version: Option<String>,
    pub dv_4k60: bool,
    pub dv_modes: Vec<String>,
    pub modes: Vec<String>,
    pub color_depths: Vec<String>,
    pub speakers: Vec<String>,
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

fn parse_edid_value<'a>(edid: &'a str, prefix: &str) -> Option<&'a str> {
    edid.lines().find_map(|l| {
        let rest = l.trim().strip_prefix(prefix)?.trim();
        (!rest.is_empty()).then_some(rest)
    })
}

fn parse_mhz(edid: &str, prefix: &str) -> Option<u32> {
    parse_edid_value(edid, prefix)?.split_whitespace().next()?.parse::<u32>().ok()
}

fn parse_dv_details(dv_cap: &str) -> (Option<String>, bool, Vec<String>) {
    let mut version = None;
    let mut dv_4k60 = false;
    let mut modes = Vec::new();
    for line in dv_cap.lines() {
        let trimmed = line.trim();
        if let Some(v) = trimmed.strip_prefix("VSVDB Version:") {
            let v = v.trim();
            if !v.is_empty() {
                version = Some(v.to_string());
            }
        } else if let Some(v) = trimmed.strip_prefix("2160p60hz:") {
            dv_4k60 = v.trim() == "1";
        } else if trimmed.starts_with("DV_") || trimmed.starts_with("LL_") {
            modes.push(trimmed.to_string());
        }
    }
    (version, dv_4k60, modes)
}

fn parse_speakers(aud_cap: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (flag, label) in [("center_speaker:1", "Center"), ("surround_speaker:1", "Surround"), ("height_speaker:1", "Height")] {
        if aud_cap.lines().any(|l| l.trim().starts_with(flag)) {
            out.push(label.to_string());
        }
    }
    out
}

/// Reads `hdr_cap`, `dv_cap` and `aud_cap` of /sys/class/amhdmitx/amhdmitx0.
pub fn parse(hdr_cap: &str, dv_cap: &str, aud_cap: &str) -> Capabilities {
    parse_full(hdr_cap, dv_cap, aud_cap, "", "", "", "", "", "")
}

/// Parses all HDMI capability sysfs files into `Capabilities`.
#[allow(clippy::too_many_arguments)]
pub fn parse_full(
    hdr_cap: &str,
    dv_cap: &str,
    aud_cap: &str,
    disp_cap: &str,
    dc_cap: &str,
    edid: &str,
    sink_type: &str,
    current_mode: &str,
    current_hdr: &str,
) -> Capabilities {
    let flag = |name: &str| hdr_cap.lines().any(|l| l.trim().strip_prefix(name).is_some_and(|rest| rest.trim_start_matches(':').trim() == "1"));
    let (dv_version, dv_4k60, dv_modes) = parse_dv_details(dv_cap);
    let max_tmds_mhz = [parse_mhz(edid, "MaxTMDSClock1"), parse_mhz(edid, "MaxTMDSClock2")].into_iter().flatten().max();
    let max_frl_rate = parse_edid_value(edid, "MaxFRLRate:").and_then(|v| v.parse::<u8>().ok()).unwrap_or(0);
    let allm = parse_edid_value(edid, "ALLM:").is_some_and(|v| v == "1");
    let sink_type = sink_type.trim();
    let current_mode = current_mode.trim();
    let current_hdr = current_hdr.trim();
    let mut modes = Vec::new();
    for line in disp_cap.lines() {
        let m = line.trim().trim_end_matches('*');
        if !m.is_empty() && !modes.iter().any(|existing: &String| existing == m) {
            modes.push(m.to_string());
        }
    }
    let color_depths = dc_cap.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();

    Capabilities {
        // a display without it answers "Rx don't support DolbyVision"; one with it lists its modes
        dolby_vision: dv_cap.contains("VSVDB Version") || dv_cap.contains("support list") && !dv_cap.to_lowercase().contains("don't support"),
        hdr10: flag("SMPTE ST 2084"),
        hdr10_plus: flag("HDR10Plus Supported"),
        hlg: flag("Hybrid Log-Gamma"),
        audio: parse_audio(aud_cap),
        hdmi: HdmiCapabilities {
            product_name: parse_edid_value(edid, "Rx Product Name:").map(String::from),
            manufacturer: parse_edid_value(edid, "Rx Manufacturer Name:").map(String::from),
            sink_type: (!sink_type.is_empty()).then(|| sink_type.to_string()),
            physical_size: parse_edid_value(edid, "Physical size(mm):").map(String::from),
            current_mode: (!current_mode.is_empty()).then(|| current_mode.to_string()),
            current_hdr: (!current_hdr.is_empty()).then(|| current_hdr.to_string()),
            max_tmds_mhz,
            max_frl_rate,
            allm,
            dv_version,
            dv_4k60,
            dv_modes,
            modes,
            color_depths,
            speakers: parse_speakers(aud_cap),
        },
    }
}

fn read_drm_modes() -> String {
    if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().contains("HDMI") {
                let _ = std::fs::write(entry.path().join("status"), "detect");
                if let Ok(s) = std::fs::read_to_string(entry.path().join("modes")) {
                    if !s.trim().is_empty() {
                        return s;
                    }
                }
            }
        }
    }
    String::new()
}

/// What the connected display and receiver support right now (nothing where the files do not exist).
pub fn read() -> Capabilities {
    let read_hdmi = |name: &str| std::fs::read_to_string(format!("/sys/class/amhdmitx/amhdmitx0/{name}")).unwrap_or_default();
    let read_hdmi_or = |primary: &str, fallback: &str| {
        let s = read_hdmi(primary);
        if s.is_empty() { read_hdmi(fallback) } else { s }
    };
    let disp_cap = {
        let s = read_hdmi("disp_cap");
        if s.trim().is_empty() { read_drm_modes() } else { s }
    };
    let current_mode = std::fs::read_to_string("/sys/class/display/mode").unwrap_or_default();
    parse_full(
        &read_hdmi_or("hdr_cap", "hdr_cap_rx"),
        &read_hdmi_or("dv_cap", "dv_cap_rx"),
        &read_hdmi("aud_cap"),
        &disp_cap,
        &read_hdmi("dc_cap"),
        &read_hdmi("edid"),
        &read_hdmi("sink_type"),
        &current_mode,
        &read_hdmi("hdmi_hdr_status"),
    )
}

pub async fn get(State(_): State<App>) -> Json<Capabilities> {
    Json(read())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HDR_CAP: &str = "HDR10Plus Supported: 0\nHDR Static Metadata:\n    Supported EOTF:\n        Traditional SDR: 1\n        Traditional HDR: 1\n        SMPTE ST 2084: 1\n        Hybrid Log-Gamma: 1\n    Supported SMD type1: 1\n";
    const DV_CAP: &str = "DolbyVision RX support list:\nVSVDB Version: V2\n2160p60hz: 1\nParity: 0\nSupport mode:\n  DV_RGB_444_8BIT\n  DV_YCbCr_422_12BIT\n  LL_YCbCr_422_12BIT\n";

    const AUD_CAP: &str = "CodingType MaxChannels SamplingFreq SampleSize\nPCM, 8 ch, 32/44.1/48/88.2/96/176.4/192 kHz, 16/20/24 bit\nDTS, 6 ch, 44.1/48/88.2/96 kHz, MaxBitRate 1536kHz\nAC-3, 6 ch, 32/44.1/48 kHz, MaxBitRate 640kHz\nDTS-HD, 8 ch, 44.1/48/88.2/96/176.4/192 kHz, DepValue 0x3\nDolby_Digital+/ATMOS, 8 ch, 44.1/48 kHz, DepValue 0x3\nMAT, 8 ch, 44.1/48/88.2/96/176.4/192 kHz, DepValue 0x3\nOneBitAudio, 6 ch, 44.1 kHz, MaxBitRate 0kHz\nDolby Vendor Specific:\n  Ver:1.0,\n  center_speaker:1,\n  surround_speaker:1,\n  height_speaker:1,\n";

    const EDID: &str = "Rx Manufacturer Name: DON\nRx Product Name: DENON-AVRHD\nPhysical size(mm): 1150 x 650\nMaxTMDSClock1 300 MHz\nMaxTMDSClock2 600 MHz\nMaxFRLRate: 0\nALLM: 1\n";

    #[test]
    fn a_projector_with_dolby_vision_hdr10_and_hlg() {
        let c = parse(HDR_CAP, DV_CAP, "");
        assert_eq!((c.dolby_vision, c.hdr10, c.hdr10_plus, c.hlg), (true, true, false, true));
        assert_eq!(c.hdmi.dv_version.as_deref(), Some("V2"));
        assert!(c.hdmi.dv_4k60);
        assert_eq!(c.hdmi.dv_modes, vec!["DV_RGB_444_8BIT", "DV_YCbCr_422_12BIT", "LL_YCbCr_422_12BIT"]);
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

    #[test]
    fn full_hdmi_capabilities_parse_edid_modes_and_depths() {
        let c = parse_full(HDR_CAP, DV_CAP, AUD_CAP, "1080p60hz*\n2160p24hz\n2160p60hz\n", "444,10bit\n420,12bit\nrgb,8bit\n", EDID, "repeater\n", "1080p60hz\n", "SDR\n");
        assert_eq!(c.hdmi.product_name.as_deref(), Some("DENON-AVRHD"));
        assert_eq!(c.hdmi.manufacturer.as_deref(), Some("DON"));
        assert_eq!(c.hdmi.sink_type.as_deref(), Some("repeater"));
        assert_eq!(c.hdmi.physical_size.as_deref(), Some("1150 x 650"));
        assert_eq!(c.hdmi.current_mode.as_deref(), Some("1080p60hz"));
        assert_eq!(c.hdmi.current_hdr.as_deref(), Some("SDR"));
        assert_eq!(c.hdmi.max_tmds_mhz, Some(600));
        assert_eq!(c.hdmi.max_frl_rate, 0);
        assert!(c.hdmi.allm);
        assert_eq!(c.hdmi.modes, vec!["1080p60hz", "2160p24hz", "2160p60hz"]);
        assert_eq!(c.hdmi.color_depths, vec!["444,10bit", "420,12bit", "rgb,8bit"]);
        assert_eq!(c.hdmi.speakers, vec!["Center", "Surround", "Height"]);
    }
}
