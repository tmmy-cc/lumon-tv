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
}

/// Reads `hdr_cap` and `dv_cap` of /sys/class/amhdmitx/amhdmitx0.
pub fn parse(hdr_cap: &str, dv_cap: &str) -> Capabilities {
    let flag = |name: &str| hdr_cap.lines().any(|l| l.trim().strip_prefix(name).is_some_and(|rest| rest.trim_start_matches(':').trim() == "1"));
    Capabilities {
        // a display without it answers "Rx don't support DolbyVision"; one with it lists its modes
        dolby_vision: dv_cap.contains("VSVDB Version") || dv_cap.contains("support list") && !dv_cap.to_lowercase().contains("don't support"),
        hdr10: flag("SMPTE ST 2084"),
        hdr10_plus: flag("HDR10Plus Supported"),
        hlg: flag("Hybrid Log-Gamma"),
    }
}

pub async fn get(State(_): State<App>) -> Json<Capabilities> {
    let read = |name: &str| std::fs::read_to_string(format!("/sys/class/amhdmitx/amhdmitx0/{name}")).unwrap_or_default();
    Json(parse(&read("hdr_cap"), &read("dv_cap")))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HDR_CAP: &str = "HDR10Plus Supported: 0\nHDR Static Metadata:\n    Supported EOTF:\n        Traditional SDR: 1\n        Traditional HDR: 1\n        SMPTE ST 2084: 1\n        Hybrid Log-Gamma: 1\n    Supported SMD type1: 1\n";
    const DV_CAP: &str = "DolbyVision RX support list:\nVSVDB Version: V2\n2160p60hz: 1\nParity: 0\n";

    #[test]
    fn a_projector_with_dolby_vision_hdr10_and_hlg() {
        let c = parse(HDR_CAP, DV_CAP);
        assert_eq!(c, Capabilities { dolby_vision: true, hdr10: true, hdr10_plus: false, hlg: true });
    }

    #[test]
    fn a_receiver_that_passes_nothing_on_has_no_hdr() {
        let hdr = "HDR10Plus Supported: 0\nHDR Static Metadata:\n    Supported EOTF:\n        Traditional SDR: 1\n        Traditional HDR: 0\n        SMPTE ST 2084: 0\n        Hybrid Log-Gamma: 0\n";
        let c = parse(hdr, "Rx don't support DolbyVision");
        assert_eq!(c, Capabilities::default());
    }

    #[test]
    fn hdr10_plus_is_read_from_its_own_line() {
        assert!(parse("HDR10Plus Supported: 1\n", "").hdr10_plus);
    }
}
