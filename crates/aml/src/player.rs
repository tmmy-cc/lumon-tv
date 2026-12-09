//! A playback session: demux a file, decode on the hardware and show each frame at its time.
//!
//! One thread demuxes and writes access units into the decoder; the session thread takes the
//! decoded frames from the video queue and releases each at its presentation time. Pausing
//! holds the pending frame and moves the clock forward by the paused time. The status is
//! readable at any time from other threads.

use crate::{parse_hdr10_sei, write_sysfs, Hdr10, HevcDecoder, HevcDemuxer, Result, Source, Transfer, VideoOutput};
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
    Playing,
    Paused,
    Ended,
    Error,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Loading => "loading",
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
}

struct Shared {
    status: Mutex<Status>,
    stop: AtomicBool,
    paused: AtomicBool,
}

pub struct Player {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Player {
    /// Starts a session and returns at once; the status starts as `Loading`.
    pub fn start(source: Source) -> Player {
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
            }),
            stop: AtomicBool::new(false),
            paused: AtomicBool::new(false),
        });
        let session = shared.clone();
        let thread = std::thread::spawn(move || {
            if let Err(message) = run(&session, source) {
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

    pub fn set_paused(&self, paused: bool) {
        self.shared.paused.store(paused, Ordering::Relaxed);
    }

    pub fn is_paused(&self) -> bool {
        self.shared.paused.load(Ordering::Relaxed)
    }

    /// Stops the session and waits for it to finish.
    pub fn stop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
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

fn set_state(shared: &Shared, state: State) {
    shared.status.lock().unwrap().state = state;
}

fn run(shared: &Shared, source: Source) -> Result<()> {
    let (mut demuxer, info) = HevcDemuxer::open(source.open()?)?;
    let first = demuxer.next_access_unit()?.ok_or("the file has no video")?;
    let origin_pts = first.pts_us;
    {
        let mut status = shared.status.lock().unwrap();
        status.duration_us = info.duration_us;
        status.width = info.width;
        status.height = info.height;
        status.fps = info.fps_num as f64 / info.fps_den as f64;
        status.transfer = info.transfer;
        status.hdr10 = parse_hdr10_sei(&first.data);
        // not every container flags the transfer function; mastering display SEI exists only in PQ and HLG streams
        if status.transfer == Transfer::Sdr && status.hdr10.as_ref().is_some_and(|h| h.primaries.is_some()) {
            status.transfer = Transfer::Pq;
        }
    }

    // show the video layer full screen
    write_sysfs("/sys/class/video/disable_video", "0");
    write_sysfs("/sys/class/video/screen_mode", "1");
    write_sysfs("/sys/class/video/axis", "0 0 1919 1079");

    let output = VideoOutput::open()?;
    let mut decoder = HevcDecoder::open(info.width, info.height, info.fps_num, info.fps_den)?;

    let eof = AtomicBool::new(false);
    let display_done = AtomicBool::new(false);
    let writer_error: Mutex<Option<String>> = Mutex::new(None);
    let (eof, display_done, writer_error) = (&eof, &display_done, &writer_error);

    let mut outcome = Ok(());
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let mut written = 0usize;
            let mut unit = Some(first);
            let mut result: Result<()> = Ok(());
            while let Some(au) = unit.take() {
                if shared.stop.load(Ordering::Relaxed) {
                    break;
                }
                if let Err(e) = decoder.write(&au.data, au.pts_us.saturating_sub(origin_pts)) {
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
            if let Err(e) = result {
                *writer_error.lock().unwrap() = Some(e);
            }
            eof.store(true, Ordering::Relaxed);
            // the decoder must stay open until the last frame has been taken from the queue
            while !display_done.load(Ordering::Relaxed) && !shared.stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(20));
            }
        });

        outcome = display_loop(shared, &output, eof, writer_error);
        display_done.store(true, Ordering::Relaxed);
    });

    write_sysfs("/sys/class/video/disable_video", "1");
    outcome
}

fn display_loop(shared: &Shared, output: &VideoOutput, eof: &AtomicBool, writer_error: &Mutex<Option<String>>) -> Result<()> {
    let mut clock_start: Option<Instant> = None;
    let mut paused_total = Duration::ZERO;
    let mut paused_since: Option<Instant> = None;
    let mut pending: Option<crate::Frame> = None;
    let mut last_frame_at = Instant::now();

    while !shared.stop.load(Ordering::Relaxed) {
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
                        return Ok(());
                    }
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                }
            },
        };

        // the clock starts at the first frame; later frames follow their timestamps
        let start = *clock_start.get_or_insert_with(Instant::now);
        let due = start + paused_total + Duration::from_micros(frame.pts_us);
        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            // short sleeps keep stop and pause responsive
            std::thread::sleep(wait.min(Duration::from_millis(10)));
            pending = Some(frame);
            continue;
        }
        output.queue(frame.index, false)?;

        let mut status = shared.status.lock().unwrap();
        status.state = State::Playing;
        status.position_us = frame.pts_us;
        status.frames_shown += 1;
        if status.frames_shown == 48 {
            status.hdmi_hdr = std::fs::read_to_string("/sys/class/amhdmitx/amhdmitx0/hdmi_hdr_status").ok().map(|s| s.trim().to_string());
        }
    }
    Ok(())
}
