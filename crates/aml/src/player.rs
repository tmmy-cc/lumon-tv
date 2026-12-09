//! A playback session: demux a file, decode on the hardware and show each frame at its time.
//!
//! One thread demuxes and writes access units into the decoder; the session thread takes the
//! decoded frames from the video queue and releases each at its presentation time. Pausing
//! holds the pending frame and moves the clock forward by the paused time. The status is
//! readable at any time from other threads.

use crate::{parse_hdr10_sei, write_sysfs, DvHandling, DvMode, Hdr10, HevcDecoder, HevcDemuxer, Result, Source, Transfer, VideoOutput};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Access units written before the decoder starts to output.
const PREFILL: usize = 12;
/// How long after the last frame, with the file read to its end, the session counts as finished.
const END_GRACE: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Loading,
    /// The file needs another display mode; the owner of the display was asked to switch.
    Switching,
    Playing,
    Paused,
    Ended,
    Error,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Loading => "loading",
            State::Switching => "switching",
            State::Playing => "playing",
            State::Paused => "paused",
            State::Ended => "ended",
            State::Error => "error",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Status {
    pub state: State,
    pub message: Option<String>,
    pub position_us: u64,
    pub duration_us: u64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub transfer: Transfer,
    pub hdr10: Option<Hdr10>,
    pub frames_shown: u64,
    /// `hdmi_hdr_status` of the HDMI transmitter two seconds into the playback.
    pub hdmi_hdr: Option<String>,
    /// The display mode that fits the file, if the display advertises it.
    pub wanted_mode: Option<String>,
    /// The Dolby Vision mode the file needs.
    pub dv: DvMode,
    /// The enhancement layer was dropped and the metadata converted to profile 8.1.
    pub dv_converted: bool,
}

/// What the user chose for a playback.
#[derive(Debug, Clone, Copy, Default)]
pub struct PlayOptions {
    /// Output Dolby Vision; off plays a Dolby Vision file as its HDR10 base layer.
    pub dolby_vision: bool,
    /// A profile 7 file (with an enhancement layer) plays as profile 8.1: the enhancement layer is dropped and the
    /// metadata converted. Off keeps both layers (lossless) on the stream path.
    pub convert_dv_to_81: bool,
}

/// An environment variable that is set to something; an empty value counts as unset.
fn env_flag(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty())
}

/// Asks the owner of the display for a mode and a Dolby Vision state (`DvMode::name`).
pub type ModeRequest = Box<dyn Fn(&str, &str) + Send + Sync>;

/// How the display owner is reached, and the Dolby Vision state it is in now.
pub struct ModeControl {
    pub current_dv: String,
    pub request: ModeRequest,
}

struct Shared {
    status: Mutex<Status>,
    stop: AtomicBool,
    paused: AtomicBool,
    /// A position (microseconds) the session is asked to continue from.
    seek_to: Mutex<Option<u64>>,
    stop_at: Mutex<Option<Instant>>,
    tweaks: Mutex<PlaybackTweaks>,
    /// The decoder is closed and opened again at a seek, see `run`.
    reopens_decoder: AtomicBool,
}

pub struct Player {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Player {
    /// Starts a session and returns at once; the status starts as `Loading`.
    /// `on_mode` is called with the display mode a file needs when the display is in another one; the
    /// session then ends in the `Switching` state and is started again once the mode has changed.
    pub fn start(source: Source, on_mode: Option<ModeControl>, options: PlayOptions) -> Player {
        let shared = Arc::new(Shared {
            status: Mutex::new(Status {
                state: State::Loading,
                message: None,
                position_us: 0,
                duration_us: 0,
                width: 0,
                height: 0,
                fps: 0.0,
                transfer: Transfer::Sdr,
                hdr10: None,
                frames_shown: 0,
                hdmi_hdr: None,
                wanted_mode: None,
                dv: DvMode::Off,
                dv_converted: false,
            }),
            stop: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            seek_to: Mutex::new(None),
            stop_at: Mutex::new(None),
            tweaks: Mutex::new(PlaybackTweaks::default()),
            reopens_decoder: AtomicBool::new(false),
        });
        let session = shared.clone();
        let thread = std::thread::spawn(move || {
            if let Err(message) = run(&session, source, on_mode, options) {
                let mut status = session.status.lock().unwrap();
                status.state = State::Error;
                status.message = Some(message);
            }
        });
        Player { shared, thread: Some(thread) }
    }

    pub fn status(&self) -> Status {
        self.shared.status.lock().unwrap().clone()
    }

    /// Continues from `position_us`: the session restarts the decoder at the keyframe before it and shows
    /// the frames from that position on. The reported position changes at once.
    pub fn seek(&self, position_us: u64) {
        let duration = self.shared.status.lock().unwrap().duration_us;
        let target = if duration > 0 { position_us.min(duration.saturating_sub(1_000_000)) } else { position_us };
        self.shared.status.lock().unwrap().position_us = target;
        *self.shared.seek_to.lock().unwrap() = Some(target);
    }

    pub fn set_paused(&self, paused: bool) {
        self.shared.paused.store(paused, Ordering::Relaxed);
    }

    pub fn is_paused(&self) -> bool {
        self.shared.paused.load(Ordering::Relaxed)
    }

    /// Stops the session and waits for it to finish.
    pub fn stop(&mut self) {
        let start = Instant::now();
        *self.shared.stop_at.lock().unwrap() = Some(start);
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
            eprintln!("player: stopped after {} ms", start.elapsed().as_millis());
        }
    }

    /// True once the session has ended, failed or been stopped.
    pub fn is_finished(&self) -> bool {
        matches!(self.status().state, State::Ended | State::Error)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The pixel size of a display mode by its name (`2160p24hz`, `1080p60hz`, `smpte24hz`).
/// The display mode that fits a video: its own resolution (4K or 1080p) at a refresh rate that is
/// a multiple of the frame rate, taken from the modes the display advertises (`disp_cap`).
fn pick_mode(width: u32, height: u32, fps_num: u32, fps_den: u32, advertised: &str) -> Option<String> {
    let modes: Vec<&str> = advertised.split_whitespace().map(|m| m.trim_end_matches('*')).collect();
    let lines = if width > 2560 || height > 1440 { "2160p" } else { "1080p" };
    let fps = fps_num as f64 / fps_den as f64;
    // 23.976 plays at 24 Hz (the transmitter applies the 1000/1001 fraction itself)
    let rate = [(24.0, 24), (25.0, 25), (30.0, 30), (50.0, 50), (60.0, 60)]
        .iter()
        .find(|(nominal, _)| (fps - nominal).abs() < 0.1 || (fps * 1.001 - nominal).abs() < 0.1)
        .map(|(_, hz)| *hz)
        .or_else(|| (fps > 0.0).then(|| if fps <= 30.0 { 24 } else { 60 }))?;
    let name = format!("{lines}{rate}hz");
    modes.contains(&name.as_str()).then_some(name)
}

fn display_size(mode: &str) -> (u32, u32) {
    if mode.starts_with("smpte") {
        (4096, 2160)
    } else if mode.starts_with("2160") {
        (3840, 2160)
    } else if mode.starts_with("720") {
        (1280, 720)
    } else {
        (1920, 1080)
    }
}

/// Sysfs settings changed for the length of a playback and put back afterwards.
///
/// - `blackout_policy` 0 leaves the last frame on screen while the decoder is closed, as Kodi does around a reset.
/// - `hdr_mute_frame` 0 stops the HDMI transmitter from muting the whole output (overlay included) for 20 frames
///   whenever the stream restarts, as a seek does. It is changed only once playback runs, so the mute still hides
///   the change of the HDR signalling at the start and, after `restore`, at the end.
#[derive(Default)]
struct PlaybackTweaks {
    blackout: Option<String>,
    mute: Option<String>,
}

const BLACKOUT_POLICY: &str = "/sys/class/video/blackout_policy";
const HDR_MUTE_FRAME: &str = "/sys/class/amhdmitx/amhdmitx0/hdr_mute_frame";

impl PlaybackTweaks {
    fn keep_last_frame(&mut self) {
        if self.blackout.is_none() {
            self.blackout = std::fs::read_to_string(BLACKOUT_POLICY).ok().map(|v| v.trim().to_string());
            write_sysfs(BLACKOUT_POLICY, "0");
        }
    }

    fn overlay_survives_restarts(&mut self) {
        if self.mute.is_none() {
            self.mute = std::fs::read_to_string(HDR_MUTE_FRAME).ok().map(|v| v.trim().to_string());
            write_sysfs(HDR_MUTE_FRAME, "0");
        }
    }

    /// Puts the mute back; the blackout policy follows when the tweaks are dropped.
    fn restore_mute(&mut self) {
        if let Some(previous) = self.mute.take() {
            write_sysfs(HDR_MUTE_FRAME, &previous);
        }
    }
}

impl Drop for PlaybackTweaks {
    fn drop(&mut self) {
        self.restore_mute();
        if let Some(previous) = self.blackout.take() {
            write_sysfs(BLACKOUT_POLICY, &previous);
        }
    }
}

/// Milliseconds since the session was asked to stop, for the shutdown log.
fn since_stop(shared: &Shared) -> String {
    match *shared.stop_at.lock().unwrap() {
        Some(at) => format!("{} ms after stop", at.elapsed().as_millis()),
        None => "not stopping".to_string(),
    }
}

fn set_state(shared: &Shared, state: State) {
    shared.status.lock().unwrap().state = state;
}

fn run(shared: &Shared, source: Source, on_mode: Option<ModeControl>, options: PlayOptions) -> Result<()> {
    let (mut demuxer, info) = HevcDemuxer::open(source.open()?, DvHandling::Drop)?;
    let mut first = demuxer.next_access_unit()?.ok_or("the file has no video")?;
    // What happens to the Dolby Vision data: a file with an enhancement layer (profile 7) keeps both layers and
    // uses the stream path, or, when the user chose it, is converted to profile 8.1 and plays on the single-layer
    // path, which restarts cleanly at a seek; LUMEN_NO_DV=1 plays the HDR10 base layer.
    let mut handling = DvHandling::Drop;
    let mut dv = DvMode::Off;
    if options.dolby_vision && !env_flag("LUMEN_NO_DV") && (first.dv_rpu || first.dv_el) {
        handling = if first.dv_el && options.convert_dv_to_81 { DvHandling::ConvertTo81 } else { DvHandling::Keep };
        // the first read dropped the Dolby Vision NAL units: read again with them
        (demuxer, _) = HevcDemuxer::open(source.open()?, handling)?;
        first = demuxer.next_access_unit()?.ok_or("the file has no video")?;
        dv = if handling == DvHandling::ConvertTo81 { DvMode::Rpu } else { DvMode::from_flags(first.dv_rpu, first.dv_el) };
    }
    {
        let mut status = shared.status.lock().unwrap();
        status.duration_us = info.duration_us;
        status.width = info.width;
        status.height = info.height;
        status.fps = info.fps_num as f64 / info.fps_den as f64;
        status.transfer = info.transfer;
        status.dv = dv;
        status.dv_converted = handling == DvHandling::ConvertTo81;
        status.hdr10 = parse_hdr10_sei(&first.data);
        // not every container flags the transfer function; mastering display SEI exists only in PQ and HLG streams
        if status.transfer == Transfer::Sdr && status.hdr10.as_ref().is_some_and(|h| h.primaries.is_some()) {
            status.transfer = Transfer::Pq;
        }
    }

    // show the video layer full screen
    write_sysfs("/sys/class/video/disable_video", "0");
    write_sysfs("/sys/class/video/screen_mode", "1");
    // The display mode belongs to the process that owns the DRM device (the browser), so sysfs writes
    // are ignored here; the mode that fits the file is reported for whoever starts the browser.
    let advertised = std::fs::read_to_string("/sys/class/amhdmitx/amhdmitx0/disp_cap").unwrap_or_default();
    shared.status.lock().unwrap().wanted_mode = pick_mode(info.width, info.height, info.fps_num, info.fps_den, &advertised);
    let mode = std::fs::read_to_string("/sys/class/display/mode").unwrap_or_default().trim().to_string();
    // the lock is released before the state changes below, which take it again
    let wanted = shared.status.lock().unwrap().wanted_mode.clone();
    if let Some(control) = &on_mode {
        let switch_mode = wanted.as_ref().is_some_and(|w| *w != mode);
        if switch_mode || control.current_dv != dv.name() {
            (control.request)(wanted.as_deref().unwrap_or(&mode), dv.name());
            set_state(shared, State::Switching);
            return Ok(());
        }
    }
    let (width, height) = display_size(&mode);
    write_sysfs("/sys/class/video/axis", &format!("0 0 {} {}", width - 1, height - 1));

    shared.tweaks.lock().unwrap().keep_last_frame();
    shared.reopens_decoder.store(dv == DvMode::Layered, Ordering::Relaxed);
    let mut output = Some(VideoOutput::open()?);
    let mut decoder = Some(HevcDecoder::open(info.width, info.height, info.fps_num, info.fps_den, dv)?);
    // one segment per start position: a seek ends the segment and the next one starts at the target
    let mut target_us = 0u64;
    let mut segment = Some((demuxer, first));
    let outcome = loop {
        let (demuxer, first) = match segment.take() {
            Some(open) => open,
            None => {
                set_state(shared, State::Loading);
                let started = Instant::now();
                let (mut demuxer, _) = HevcDemuxer::open(source.open()?, handling)?;
                demuxer.seek(target_us)?;
                let first = demuxer.next_access_unit()?.ok_or("nothing to play at that position")?;
                if dv == DvMode::Layered {
                    // the enhancement layer is decoded in a pass of its own that a codec_reset leaves in a stale
                    // state (decode errors, black pictures); the decoder and the video queue are opened again
                    drop(decoder.take());
                    drop(output.take());
                    output = Some(VideoOutput::open()?);
                    decoder = Some(HevcDecoder::open(info.width, info.height, info.fps_num, info.fps_den, dv)?);
                } else if let Some(decoder) = decoder.as_mut() {
                    // the codec and the video queue stay open, so the last frame stays on screen meanwhile
                    decoder.reset();
                }
                eprintln!("player: seek to {} ms prepared in {} ms", target_us / 1000, started.elapsed().as_millis());
                (demuxer, first)
            }
        };
        let (Some(output), Some(decoder)) = (output.as_ref(), decoder.as_mut()) else { break Err("decoder is not open".to_string()) };
        match play_segment(shared, output, decoder, demuxer, first, target_us) {
            Ok(SegmentEnd::Seek(position)) => target_us = position,
            Ok(SegmentEnd::Done) => break Ok(()),
            Err(e) => break Err(e),
        }
    };
    // the HDMI mute is back before the decoder closes, so the change of the signalling at the end is hidden again
    shared.tweaks.lock().unwrap().restore_mute();
    // the decoder closes before the video is switched off
    drop(decoder);
    drop(output);
    eprintln!("player: writer and decoder done");
    write_sysfs("/sys/class/video/disable_video", "1");
    // the blackout policy is restored when the player is dropped
    outcome
}

enum SegmentEnd {
    Done,
    Seek(u64),
}

/// Plays from the keyframe `first` until the file ends, the session is stopped or a seek is requested.
/// `target_us` is the position to show first; frames of the keyframe's group before it are decoded and dropped.
fn play_segment(shared: &Shared, output: &VideoOutput, decoder: &mut HevcDecoder, mut demuxer: HevcDemuxer<Box<dyn crate::MediaRead>>, first: crate::AccessUnit, target_us: u64) -> Result<SegmentEnd> {
    let origin_pts = first.pts_us;
    let skip_before_us = target_us.saturating_sub(origin_pts);
    let started = Instant::now();
    let eof = AtomicBool::new(false);
    let display_done = AtomicBool::new(false);
    let writer_done = AtomicBool::new(false);
    let writer_error: Mutex<Option<String>> = Mutex::new(None);
    let (eof, display_done, writer_done, writer_error) = (&eof, &display_done, &writer_done, &writer_error);

    let mut outcome = Ok(DisplayEnd::Stopped);
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let mut written = 0usize;
            let mut unit = Some(first);
            let mut result: Result<()> = Ok(());
            while let Some(au) = unit.take() {
                if shared.stop.load(Ordering::Relaxed) || display_done.load(Ordering::Relaxed) {
                    break;
                }
                if let Err(e) = decoder.write_until(&au.data, au.pts_us.saturating_sub(origin_pts), &|| shared.stop.load(Ordering::Relaxed) || display_done.load(Ordering::Relaxed)) {
                    result = Err(e);
                    break;
                }
                written += 1;
                if written == PREFILL {
                    decoder.resume();
                }
                match demuxer.next_access_unit() {
                    Ok(next) => unit = next,
                    Err(e) => {
                        result = Err(e);
                        break;
                    }
                }
            }
            if written < PREFILL {
                decoder.resume();
            }
            if let Err(e) = &result {
                eprintln!("player: writer stopped: {e} ({})", since_stop(shared));
            }
            // a write given up on because of a seek or a stop is not an error
            if let Err(e) = result {
                if e != "aborted" {
                    *writer_error.lock().unwrap() = Some(e);
                }
            }
            eof.store(true, Ordering::Relaxed);
            // the decoder must stay open until the last frame has been taken from the queue
            while !display_done.load(Ordering::Relaxed) && !shared.stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(20));
            }
            writer_done.store(true, Ordering::Relaxed);
        });

        outcome = display_loop(shared, output, eof, writer_error, skip_before_us, origin_pts, started);
        eprintln!("player: display loop ended ({})", since_stop(shared));
        display_done.store(true, Ordering::Relaxed);
        // a writer blocked on a full decoder only continues when frames leave the queue: keep it
        // moving until the writer is done
        let drain_started = Instant::now();
        while !writer_done.load(Ordering::Relaxed) {
            if drain_started.elapsed() > Duration::from_secs(1) && drain_started.elapsed().as_millis() % 1000 < 6 {
                eprintln!("player: still waiting for the writer ({})", since_stop(shared));
            }
            match output.dequeue() {
                Ok(Some(frame)) => {
                    let _ = output.queue(frame.index, false);
                }
                _ => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    });

    Ok(match outcome? {
        DisplayEnd::Seek(position) => SegmentEnd::Seek(position),
        DisplayEnd::Ended | DisplayEnd::Stopped => SegmentEnd::Done,
    })
}

enum DisplayEnd {
    Ended,
    Stopped,
    Seek(u64),
}

fn display_loop(shared: &Shared, output: &VideoOutput, eof: &AtomicBool, writer_error: &Mutex<Option<String>>, skip_before_us: u64, base_us: u64, segment_started: Instant) -> Result<DisplayEnd> {
    let mut shown_in_segment = 0u64;
    let mut dropped_in_segment = 0u64;
    // the first frame shown starts the clock: (its wall time, its timestamp)
    let mut clock_start: Option<(Instant, u64)> = None;
    let mut paused_total = Duration::ZERO;
    let mut paused_since: Option<Instant> = None;
    let mut pending: Option<crate::Frame> = None;
    let mut last_frame_at = Instant::now();

    while !shared.stop.load(Ordering::Relaxed) {
        if let Some(position) = shared.seek_to.lock().unwrap().take() {
            return Ok(DisplayEnd::Seek(position));
        }
        if shared.paused.load(Ordering::Relaxed) {
            if paused_since.is_none() {
                paused_since = Some(Instant::now());
                set_state(shared, State::Paused);
            }
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        if let Some(since) = paused_since.take() {
            paused_total += since.elapsed();
            set_state(shared, State::Playing);
        }

        let frame = match pending.take() {
            Some(frame) => frame,
            None => match output.dequeue()? {
                Some(frame) => {
                    last_frame_at = Instant::now();
                    frame
                }
                None => {
                    if let Some(error) = writer_error.lock().unwrap().take() {
                        return Err(error);
                    }
                    if eof.load(Ordering::Relaxed) && last_frame_at.elapsed() > END_GRACE {
                        set_state(shared, State::Ended);
                        return Ok(DisplayEnd::Ended);
                    }
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                }
            },
        };

        // frames of the keyframe's group before the seek target are decoded but not shown
        if frame.pts_us < skip_before_us {
            output.queue(frame.index, true)?;
            dropped_in_segment += 1;
            continue;
        }
        // the clock starts at the first shown frame; later frames follow their timestamps
        let (start, first_pts) = *clock_start.get_or_insert_with(|| (Instant::now(), frame.pts_us));
        let due = start + paused_total + Duration::from_micros(frame.pts_us.saturating_sub(first_pts));
        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            // short sleeps keep stop and pause responsive
            std::thread::sleep(wait.min(Duration::from_millis(10)));
            pending = Some(frame);
            continue;
        }
        output.queue(frame.index, false)?;

        let mut status = shared.status.lock().unwrap();
        status.state = State::Playing;
        status.position_us = base_us + frame.pts_us;
        status.frames_shown += 1;
        shown_in_segment += 1;
        // a decoder that is reopened at a seek (Dolby Vision with an enhancement layer) switches the Dolby Vision
        // engine off and on again, and the display needs the HDMI mute to resync; only a reset keeps the signal
        if status.frames_shown == 24 && !shared.reopens_decoder.load(Ordering::Relaxed) {
            shared.tweaks.lock().unwrap().overlay_survives_restarts();
        }
        if shown_in_segment == 1 {
            eprintln!("player: first frame of the segment shown {} ms after it started, {} earlier frames dropped", segment_started.elapsed().as_millis(), dropped_in_segment);
        }
        if status.frames_shown == 48 {
            status.hdmi_hdr = std::fs::read_to_string("/sys/class/amhdmitx/amhdmitx0/hdmi_hdr_status").ok().map(|s| s.trim().to_string());
        }
    }
    eprintln!("player: display loop saw the stop flag ({})", since_stop(shared));
    Ok(DisplayEnd::Stopped)
}

#[cfg(test)]
mod tests {
    use super::{display_size, pick_mode};

    #[test]
    fn the_video_axis_follows_the_display_mode() {
        assert_eq!(display_size("2160p24hz"), (3840, 2160));
        assert_eq!(display_size("smpte24hz"), (4096, 2160));
        assert_eq!(display_size("1080p60hz"), (1920, 1080));
        assert_eq!(display_size("720p50hz"), (1280, 720));
        assert_eq!(display_size(""), (1920, 1080));
    }

    const CAP: &str = "1080i60hz\n1080p60hz*\n1080p24hz\n2160p24hz\n2160p25hz\n2160p30hz\n2160p50hz\n2160p60hz\nsmpte24hz\n";

    #[test]
    fn the_mode_matches_the_resolution_and_frame_rate() {
        assert_eq!(pick_mode(3840, 2160, 24000, 1001, CAP).as_deref(), Some("2160p24hz"));
        assert_eq!(pick_mode(3840, 1600, 24, 1, CAP).as_deref(), Some("2160p24hz"));
        assert_eq!(pick_mode(1920, 1080, 24000, 1001, CAP).as_deref(), Some("1080p24hz"));
        assert_eq!(pick_mode(3840, 2160, 50, 1, CAP).as_deref(), Some("2160p50hz"));
        assert_eq!(pick_mode(3840, 2160, 60000, 1001, CAP).as_deref(), Some("2160p60hz"));
    }

    #[test]
    fn a_mode_the_display_does_not_advertise_is_not_chosen() {
        assert_eq!(pick_mode(3840, 2160, 24, 1, "1080p60hz*\n1080p24hz\n"), None);
        assert_eq!(pick_mode(1920, 1080, 25, 1, CAP), None);
    }
}
