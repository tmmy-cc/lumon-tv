//! Plays an Annex-B HEVC elementary stream on the hardware video layer and prints the decoder state.
//!
//! Usage: aml-play <file.hevc> <width> <height> <fps-num> <fps-den> [seconds]
//! The stream needs access unit delimiters (ffmpeg: -bsf:v hevc_metadata=aud=insert).
//!
//! One thread writes access units into the decoder; the main thread takes each decoded frame from
//! the video queue and shows it at its presentation time.

use aml::{split_access_units, write_sysfs, HevcDecoder, VideoOutput};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 6 {
        eprintln!("usage: aml-play <file.hevc> <width> <height> <fps-num> <fps-den> [seconds]");
        std::process::exit(2);
    }
    let stream = std::fs::read(&args[1]).expect("read stream");
    let number = |i: usize| args[i].parse::<u32>().expect("number");
    let (width, height, fps_num, fps_den) = (number(2), number(3), number(4), number(5));
    let seconds: u64 = args.get(6).map(|s| s.parse().expect("seconds")).unwrap_or(15);

    let units = split_access_units(&stream);
    println!("{} bytes, {} access units, {}x{} at {}/{} fps", stream.len(), units.len(), width, height, fps_num, fps_den);

    // show the video layer full screen, as Kodi does
    write_sysfs("/sys/class/video/disable_video", "0");
    write_sysfs("/sys/class/video/screen_mode", "1");
    write_sysfs("/sys/class/video/axis", "0 0 1919 1079");

    let output = VideoOutput::open().expect("open /dev/video10");
    let mut decoder = HevcDecoder::open(width, height, fps_num, fps_den).expect("open decoder");
    let frame_us = 1_000_000u64 * fps_den as u64 / fps_num as u64;
    let stop = AtomicBool::new(false);
    let start = Instant::now();

    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut report = Instant::now();
            for (index, unit) in units.iter().enumerate() {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                decoder.write(unit, index as u64 * frame_us).expect("write access unit");
                if index + 1 == 12 {
                    decoder.resume();
                }
                if report.elapsed() >= Duration::from_secs(1) {
                    report = Instant::now();
                    println!(
                        "t={:>5.1}s written={:>4} decoder={:?} buffer={:?}",
                        start.elapsed().as_secs_f32(),
                        index,
                        decoder.decoder_status().map(|s| (s.width, s.height, s.fps, s.error_count)),
                        decoder.buffer_status().map(|b| (b.data_len, b.free_len)),
                    );
                }
            }
        });

        // display loop: a frame is shown when its presentation time has come
        let mut origin: Option<Instant> = None;
        let mut shown = 0u32;
        let mut late_ms: Vec<f64> = Vec::new();
        let mut last_report = Instant::now();
        while start.elapsed() < Duration::from_secs(seconds) {
            match output.dequeue().expect("dequeue") {
                None => std::thread::sleep(Duration::from_millis(2)),
                Some(frame) => {
                    // the clock starts at the first frame; later frames follow their timestamps
                    let first = *origin.get_or_insert_with(Instant::now);
                    let due = first + Duration::from_micros(frame.pts_us);
                    if let Some(wait) = due.checked_duration_since(Instant::now()) {
                        std::thread::sleep(wait);
                    }
                    late_ms.push(Instant::now().saturating_duration_since(due).as_secs_f64() * 1000.0);
                    output.queue(frame.index, false).expect("queue");
                    shown += 1;
                    if last_report.elapsed() >= Duration::from_secs(1) {
                        last_report = Instant::now();
                        println!("t={:>5.1}s shown={:>4} last pts={:>6.2}s", start.elapsed().as_secs_f32(), shown, frame.pts_us as f64 / 1e6);
                    }
                }
            }
        }
        stop.store(true, Ordering::Relaxed);
        late_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let pick = |p: f64| late_ms.get(((late_ms.len() as f64 * p) as usize).min(late_ms.len().saturating_sub(1))).copied().unwrap_or(0.0);
        println!(
            "frames shown: {} in {:.1}s ({:.2} fps); release lateness p50 {:.1} ms, p95 {:.1} ms, max {:.1} ms",
            shown,
            start.elapsed().as_secs_f32(),
            shown as f32 / start.elapsed().as_secs_f32(),
            pick(0.5),
            pick(0.95),
            late_ms.last().copied().unwrap_or(0.0)
        );
    });
}
