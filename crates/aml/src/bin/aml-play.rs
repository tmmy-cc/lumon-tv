//! Plays a Matroska file (local path or http URL) with an HEVC video track on the hardware video layer.
//!
//! Usage: aml-play <file.mkv | http://...> [seconds]

use aml::{Player, Source, State};
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let Some(target) = args.get(1) else {
        eprintln!("usage: aml-play <file.mkv | http://...> [seconds]");
        std::process::exit(2);
    };
    let seconds: u64 = args.get(2).map(|s| s.parse().expect("seconds")).unwrap_or(30);
    let source = if target.starts_with("http://") || target.starts_with("https://") { Source::Http(target.clone()) } else { Source::File(target.into()) };

    let mut player = Player::start(source, None, aml::PlayOptions { dolby_vision: true, convert_dv_to_81: false, hdr10_plus: true, start_us: 0, audio: aml::AudioOptions { ac3: true, eac3: true, dts: true, dts_hd: true, truehd: true, downmix_stereo: false, night_mode: false, delay_ac3_ms: 250, delay_eac3_ms: 250, delay_dts_ms: -50, delay_truehd_ms: 100 } });
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(seconds) && !player.is_finished() {
        std::thread::sleep(Duration::from_secs(1));
        let s = player.status();
        println!(
            "t={:>5.1}s {:<8} pos={:>7.2}s / {:>7.2}s  {}x{} {:.3} fps  frames={:<5} transfer={:?} hdmi_hdr={:?}",
            start.elapsed().as_secs_f32(),
            s.state.name(),
            s.position_us as f64 / 1e6,
            s.duration_us as f64 / 1e6,
            s.width,
            s.height,
            s.fps,
            s.frames_shown,
            s.transfer,
            s.hdmi_hdr
        );
        if let Some(h) = &s.hdr10 {
            if s.frames_shown < 30 {
                println!("      HDR10 SEI: max_cll={:?} max_fall={:?} luminance={:?}..{:?} primaries={:?}", h.max_cll, h.max_fall, h.min_luminance, h.max_luminance, h.primaries);
            }
        }
        if s.state == State::Error {
            eprintln!("error: {}", s.message.unwrap_or_default());
            break;
        }
    }
    player.stop();
    let s = player.status();
    println!("finished: {} frames shown, last position {:.2}s", s.frames_shown, s.position_us as f64 / 1e6);
}
