//! A playback session: demux a file, decode on the hardware and show each frame at its time.
//!
//! One thread demuxes and writes access units into the decoder; the session thread takes the
//! decoded frames from the video queue and releases each at its presentation time. Pausing
//! holds the pending frame and moves the clock forward by the paused time. The status is
//! readable at any time from other threads.

use crate::{parse_hdr10_sei, write_sysfs, AudioInfo, AudioKind, AudioOut, DvHandling, SubtitleCue, SubtitleInfo, DvMode, Hdr10, HevcDecoder, HevcDemuxer, Result, Source, Transfer, VideoOutput};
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
    /// Bits per channel, chroma subsampling and the colour primaries of the stream.
    pub bit_depth: u32,
    pub chroma: &'static str,
    pub primaries: Option<String>,
    pub frames_shown: u64,
    /// `hdmi_hdr_status` of the HDMI transmitter two seconds into the playback.
    pub hdmi_hdr: Option<String>,
    /// The display mode that fits the file, if the display advertises it.
    pub wanted_mode: Option<String>,
    /// The Dolby Vision mode the file needs.
    pub dv: DvMode,
    /// The enhancement layer was dropped and the metadata converted to profile 8.1.
    pub dv_converted: bool,
    /// The audio track that plays, such as `EAC3 5.1`; none when the file has no playable track.
    pub audio: Option<String>,
    /// The audio and subtitle tracks of the file with the one that plays.
    pub audio_tracks: Vec<AudioTrackStatus>,
    pub subtitle_tracks: Vec<SubtitleTrackStatus>,
    pub audio_track: Option<u64>,
    pub subtitle_track: Option<u64>,
    /// The subtitle line on screen now; none between lines and without a subtitle track.
    pub subtitle_text: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AudioTrackStatus {
    pub id: u64,
    /// `EAC3 5.1`
    pub label: String,
    pub language: Option<String>,
    pub name: Option<String>,
    pub default: bool,
    /// The track can be played: its format is passed through and the setting and the receiver allow it.
    pub playable: bool,
}

#[derive(Debug, Clone)]
pub struct SubtitleTrackStatus {
    pub id: u64,
    pub codec: String,
    pub language: Option<String>,
    pub name: Option<String>,
    pub default: bool,
    pub forced: bool,
    pub hearing_impaired: bool,
    /// The track holds text; picture subtitles cannot be shown.
    pub playable: bool,
}

/// Which compressed audio formats may be sent to the receiver as they are (the setting and the receiver agree).
#[derive(Debug, Clone, Copy, Default)]
pub struct AudioOptions {
    pub ac3: bool,
    pub eac3: bool,
    pub dts: bool,
    pub truehd: bool,
    /// Per format: how much later (earlier when negative) the receiver plays the sound, in milliseconds.
    pub delay_ac3_ms: i32,
    pub delay_eac3_ms: i32,
    pub delay_dts_ms: i32,
    pub delay_truehd_ms: i32,
}

impl AudioOptions {
    fn delay_ms(&self, kind: AudioKind) -> i64 {
        let ms = match kind {
            AudioKind::Ac3 { .. } => self.delay_ac3_ms,
            AudioKind::Eac3 { .. } => self.delay_eac3_ms,
            AudioKind::Dts { .. } => self.delay_dts_ms,
            AudioKind::TrueHd { .. } => self.delay_truehd_ms,
        };
        ms.clamp(-1000, 1000) as i64
    }
}

/// How a track is passed through, `None` when the setting or the receiver does not allow its format (or the file
/// does not say its sample rate).
pub fn audio_kind(t: &AudioInfo, options: AudioOptions) -> Option<AudioKind> {
    if t.sample_rate == 0 {
        return None;
    }
    match t.codec.as_str() {
        "A_AC3" if options.ac3 => Some(AudioKind::Ac3 { sample_rate: t.sample_rate }),
        "A_EAC3" if options.eac3 => Some(AudioKind::Eac3 { sample_rate: t.sample_rate }),
        "A_DTS" if options.dts => Some(AudioKind::Dts { sample_rate: t.sample_rate }),
        "A_TRUEHD" if options.truehd => Some(AudioKind::TrueHd { sample_rate: t.sample_rate }),
        _ => None,
    }
}

/// The audio track to play and how: the default track of the file among the formats that may be passed through,
/// else the first of them. `None` when no track can be played (the video plays without sound).
pub fn choose_audio(tracks: &[AudioInfo], options: AudioOptions) -> Option<(AudioInfo, AudioKind)> {
    let playable = |t: &AudioInfo| audio_kind(t, options);
    let candidates: Vec<&AudioInfo> = tracks.iter().filter(|t| t.sample_rate > 0 && playable(t).is_some()).collect();
    let pick = candidates.iter().find(|t| t.default).or(candidates.first())?;
    playable(pick).map(|kind| ((*pick).clone(), kind))
}

fn subtitle_status(t: &SubtitleInfo) -> SubtitleTrackStatus {
    SubtitleTrackStatus {
        id: t.track,
        codec: t.codec.clone(),
        language: t.language.clone(),
        name: t.name.clone(),
        default: t.default,
        forced: t.forced,
        hearing_impaired: t.hearing_impaired,
        playable: t.is_text(),
    }
}

/// A short name of the track for the screen, such as `EAC3 5.1`.
pub fn audio_label(track: &AudioInfo) -> String {
    let codec = match track.codec.as_str() {
        "A_AC3" => "AC3",
        "A_EAC3" => "EAC3",
        "A_DTS" => "DTS",
        other => other.trim_start_matches("A_"),
    };
    let layout = match track.channels {
        0 => String::new(),
        1 => " 1.0".to_string(),
        2 => " 2.0".to_string(),
        n => format!(" {}.1", n - 1),
    };
    format!("{codec}{layout}")
}

/// What the user chose for a playback.
#[derive(Debug, Clone, Copy, Default)]
pub struct PlayOptions {
    pub audio: AudioOptions,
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

/// The moment the pictures start: when the sound is heard, `latency` from now plus the receiver's own delay in
/// milliseconds (negative when the receiver is quicker than the card's latency suggests).
fn clock_origin(latency: Duration, receiver_delay_ms: i64) -> Instant {
    let now = Instant::now();
    let wait = latency + Duration::from_millis(receiver_delay_ms.max(0) as u64);
    (now + wait).checked_sub(Duration::from_millis((-receiver_delay_ms).max(0) as u64)).unwrap_or(now)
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
    /// An audio track the session is asked to switch to, taken at the next start of a segment.
    audio_request: Mutex<Option<u64>>,
    /// New receiver delays, taken at the next start of a segment.
    audio_delays: Mutex<Option<AudioOptions>>,
    /// The subtitle track that is shown and the lines read for it that are not over yet.
    subtitles: Mutex<SubtitleState>,
    /// The decoder is closed and opened again at a seek, see `run`.
    reopens_decoder: AtomicBool,
}

#[derive(Default)]
struct SubtitleState {
    track: Option<u64>,
    cues: Vec<SubtitleCue>,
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
                bit_depth: 8,
                chroma: "4:2:0",
                primaries: None,
                frames_shown: 0,
                hdmi_hdr: None,
                wanted_mode: None,
                dv: DvMode::Off,
                dv_converted: false,
                audio: None,
                audio_tracks: Vec::new(),
                subtitle_tracks: Vec::new(),
                audio_track: None,
                subtitle_track: None,
                subtitle_text: None,
            }),
            stop: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            seek_to: Mutex::new(None),
            stop_at: Mutex::new(None),
            tweaks: Mutex::new(PlaybackTweaks::default()),
            audio_request: Mutex::new(None),
            audio_delays: Mutex::new(None),
            subtitles: Mutex::new(SubtitleState::default()),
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
        let mut status = self.shared.status.lock().unwrap().clone();
        let subtitles = self.shared.subtitles.lock().unwrap();
        status.subtitle_track = subtitles.track;
        status.subtitle_text = subtitles
            .cues
            .iter()
            .filter(|cue| cue.start_us <= status.position_us && status.position_us < cue.end_us)
            .map(|cue| cue.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
            .into();
        status.subtitle_text = status.subtitle_text.filter(|t| !t.is_empty());
        status
    }

    /// Switches to another audio track of the file: the session continues from the current position with the new
    /// track. Returns false when the track does not exist or cannot be played.
    pub fn set_audio(&self, track: u64) -> bool {
        let position = {
            let status = self.shared.status.lock().unwrap();
            if !status.audio_tracks.iter().any(|t| t.id == track && t.playable) {
                return false;
            }
            if status.audio_track == Some(track) && self.shared.audio_request.lock().unwrap().is_none() {
                return true;
            }
            status.position_us
        };
        *self.shared.audio_request.lock().unwrap() = Some(track);
        self.seek(position);
        true
    }

    /// Applies new receiver delays: the session continues from the current position, which starts the sound again
    /// with the delay of its format.
    pub fn set_audio_delays(&self, options: AudioOptions) {
        let position = self.shared.status.lock().unwrap().position_us;
        *self.shared.audio_delays.lock().unwrap() = Some(options);
        self.seek(position);
    }

    /// Shows the lines of a subtitle track, or none (`None`). Returns false for a track that does not exist or holds
    /// pictures. The file was read ahead of the picture without the track, so the session continues from the current
    /// position to read the lines of the next seconds.
    pub fn set_subtitle(&self, track: Option<u64>) -> bool {
        if let Some(id) = track {
            if !self.shared.status.lock().unwrap().subtitle_tracks.iter().any(|t| t.id == id && t.playable) {
                return false;
            }
        }
        {
            let mut subtitles = self.shared.subtitles.lock().unwrap();
            subtitles.track = track;
            subtitles.cues.clear();
        }
        // the file was read ahead of the picture without this track: the lines of the next seconds are read again,
        // by continuing from the current position
        if track.is_some() {
            let position = self.shared.status.lock().unwrap().position_us;
            self.seek(position);
        }
        true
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

/// Puts the video layer and the HDMI mute back when a session ends by an error.
struct DisplayGuard<'a>(&'a Shared);

impl Drop for DisplayGuard<'_> {
    fn drop(&mut self) {
        self.0.tweaks.lock().unwrap().restore_mute();
        write_sysfs("/sys/class/video/disable_video", "1");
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
    }
    // the audio track that plays
    let mut audio_options = options.audio;
    let mut audio_choice = choose_audio(&info.audio, audio_options);
    if handling != DvHandling::Drop || audio_choice.is_some() {
        // the first read dropped the Dolby Vision NAL units and the audio: read again with them
        (demuxer, _) = HevcDemuxer::open(source.open()?, handling)?;
        demuxer.select_audio(audio_choice.as_ref().map(|(track, _)| track.track));
        first = demuxer.next_access_unit()?.ok_or("the file has no video")?;
        if handling != DvHandling::Drop {
            dv = if handling == DvHandling::ConvertTo81 { DvMode::Rpu } else { DvMode::from_flags(first.dv_rpu, first.dv_el) };
        }
    }
    {
        let mut status = shared.status.lock().unwrap();
        status.duration_us = info.duration_us;
        status.width = info.width;
        status.height = info.height;
        status.fps = info.fps_num as f64 / info.fps_den as f64;
        status.transfer = info.transfer;
        status.bit_depth = info.bit_depth;
        status.chroma = info.chroma;
        status.primaries = info.primaries.clone();
        status.dv = dv;
        status.dv_converted = handling == DvHandling::ConvertTo81;
        status.audio = audio_choice.as_ref().map(|(track, _)| audio_label(track));
        status.audio_track = audio_choice.as_ref().map(|(track, _)| track.track);
        status.audio_tracks = info
            .audio
            .iter()
            .map(|t| AudioTrackStatus { id: t.track, label: audio_label(t), language: t.language.clone(), name: t.name.clone(), default: t.default, playable: audio_kind(t, audio_options).is_some() })
            .collect();
        status.subtitle_tracks = info.subtitles.iter().map(subtitle_status).collect();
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

    // whatever ends the session, an error included, the video is switched off and the HDMI mute is back; the decoder and
    // the output declared below are dropped before this guard
    let _display = DisplayGuard(shared);
    shared.tweaks.lock().unwrap().keep_last_frame();
    shared.reopens_decoder.store(dv == DvMode::Layered, Ordering::Relaxed);
    let mut output = Some(VideoOutput::open()?);
    let mut decoder = Some(HevcDecoder::open(info.width, info.height, info.fps_num, info.fps_den, dv)?);
    let mut audio_out = audio_choice.as_ref().map(|(_, kind)| AudioOut::start_alsa(*kind).with_receiver_delay(audio_options.delay_ms(*kind)));
    // one segment per start position: a seek ends the segment and the next one starts at the target
    let mut target_us = 0u64;
    let mut segment = Some((demuxer, first));
    let outcome = loop {
        let (demuxer, first) = match segment.take() {
            Some(open) => open,
            None => {
                set_state(shared, State::Loading);
                let started = Instant::now();
                if let Some(delays) = shared.audio_delays.lock().unwrap().take() {
                    audio_options = delays;
                    if let (Some(audio), Some((_, kind))) = (audio_out.as_mut(), audio_choice.as_ref()) {
                        audio.set_receiver_delay(audio_options.delay_ms(*kind));
                    }
                }
                // another audio track was asked for: the old sound stops and the card is opened for the new format
                let requested = shared.audio_request.lock().unwrap().take();
                if let Some(wanted) = requested {
                    if let Some(track) = info.audio.iter().find(|t| t.track == wanted) {
                        if let Some(kind) = audio_kind(track, audio_options) {
                            drop(audio_out.take());
                            audio_out = Some(AudioOut::start_alsa(kind).with_receiver_delay(audio_options.delay_ms(kind)));
                            audio_choice = Some((track.clone(), kind));
                            let mut status = shared.status.lock().unwrap();
                            status.audio = Some(audio_label(track));
                            status.audio_track = Some(wanted);
                        }
                    }
                }
                // lines read for the old position are of no use at the new one
                shared.subtitles.lock().unwrap().cues.clear();
                let (mut demuxer, _) = HevcDemuxer::open(source.open()?, handling)?;
                demuxer.select_audio(audio_choice.as_ref().map(|(track, _)| track.track));
                demuxer.select_subtitle(shared.subtitles.lock().unwrap().track);
                demuxer.seek(target_us)?;
                // a position at the very end of the file has nothing left to show: the playback is over
                let Some(first) = demuxer.next_access_unit()? else {
                    set_state(shared, State::Ended);
                    break Ok(());
                };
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
        match play_segment(shared, output, decoder, audio_out.as_ref(), demuxer, first, target_us) {
            Ok(SegmentEnd::Seek(position)) => target_us = position,
            Ok(SegmentEnd::Done) => break Ok(()),
            Err(e) => break Err(e),
        }
    };
    // at the end of the file the last sound plays out; a stop silences it at once
    if let Some(audio) = audio_out {
        if shared.stop.load(Ordering::Relaxed) || outcome.is_err() {
            drop(audio);
        } else {
            audio.finish();
        }
    }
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
fn play_segment(shared: &Shared, output: &VideoOutput, decoder: &mut HevcDecoder, audio: Option<&AudioOut>, mut demuxer: HevcDemuxer<Box<dyn crate::MediaRead>>, first: crate::AccessUnit, target_us: u64) -> Result<SegmentEnd> {
    let origin_pts = first.pts_us;
    let skip_before_us = target_us.saturating_sub(origin_pts);
    let started = Instant::now();
    // the sound starts again at the target; the packets read while the target was found come first
    if let Some(audio) = audio {
        audio.flush(target_us);
    }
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
            // the audio of a file is read together with its video: hand each packet on as it comes
            let forward = |demuxer: &mut HevcDemuxer<Box<dyn crate::MediaRead>>| {
                if let Some(audio) = audio {
                    for packet in demuxer.take_audio() {
                        audio.push(packet);
                    }
                }
                // the subtitle track may have been changed on the screen; its lines are kept until they are over
                let mut subtitles = shared.subtitles.lock().unwrap();
                if demuxer.subtitle_track() != subtitles.track {
                    demuxer.select_subtitle(subtitles.track);
                }
                let cues = demuxer.take_subtitles();
                if !cues.is_empty() {
                    let position = shared.status.lock().unwrap().position_us;
                    subtitles.cues.retain(|c| c.end_us + 10_000_000 > position);
                    subtitles.cues.extend(cues);
                }
            };
            forward(&mut demuxer);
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
                let next = demuxer.next_access_unit();
                forward(&mut demuxer);
                match next {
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

        outcome = display_loop(shared, output, audio, eof, writer_error, skip_before_us, origin_pts, started);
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

fn display_loop(shared: &Shared, output: &VideoOutput, audio: Option<&AudioOut>, eof: &AtomicBool, writer_error: &Mutex<Option<String>>, skip_before_us: u64, base_us: u64, segment_started: Instant) -> Result<DisplayEnd> {
    let mut shown_in_segment = 0u64;
    let mut dropped_in_segment = 0u64;
    // the first frame shown starts the clock: (its wall time, its timestamp)
    let mut clock_start: Option<(Instant, u64)> = None;
    let mut paused_total = Duration::ZERO;
    let mut paused_since: Option<Instant> = None;
    // the timestamp of the picture on screen, to restart the sound from it after a pause
    let mut last_shown_pts = 0u64;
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
                if let (Some(audio), Some(_)) = (audio, clock_start) {
                    audio.pause();
                }
            }
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        if let Some(since) = paused_since.take() {
            // a pause before the first picture of a segment (a seek or a track change while paused) is no part of the
            // clock: it has not started yet
            if clock_start.is_some() {
                paused_total += since.elapsed();
            }
            set_state(shared, State::Playing);
            if let (Some(audio), Some(_)) = (audio, clock_start) {
                // the sound restarts from the picture on screen and the pictures wait for it
                audio.flush(base_us + last_shown_pts);
                paused_total += clock_origin(audio.begin(), audio.receiver_delay_ms()).saturating_duration_since(Instant::now());
            }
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
        // the sound starts with the first picture; the picture waits as long as the sound takes to come out
        let (start, first_pts) = *clock_start.get_or_insert_with(|| {
            let latency = audio.map(|a| a.begin()).unwrap_or_default();
            (clock_origin(latency, audio.map_or(0, |a| a.receiver_delay_ms())), frame.pts_us)
        });
        let due = start + paused_total + Duration::from_micros(frame.pts_us.saturating_sub(first_pts));
        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            // short sleeps keep stop and pause responsive
            std::thread::sleep(wait.min(Duration::from_millis(10)));
            pending = Some(frame);
            continue;
        }
        output.queue(frame.index, false)?;
        last_shown_pts = frame.pts_us;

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
    use super::{audio_label, choose_audio, clock_origin, display_size, pick_mode, AudioOptions};
    use crate::{AudioInfo, AudioKind};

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

    fn track(n: u64, codec: &str, channels: u32, default: bool) -> AudioInfo {
        AudioInfo { track: n, codec: codec.to_string(), channels, sample_rate: 48000, language: None, name: None, default }
    }

    const BOTH: AudioOptions = AudioOptions { ac3: true, eac3: true, dts: false, delay_ac3_ms: 0, delay_eac3_ms: 0, delay_dts_ms: 0, delay_truehd_ms: 0, truehd: false };

    #[test]
    fn the_default_track_is_played_when_it_can_be_passed_through_else_the_first_that_can() {
        let tracks = [track(2, "A_DTS", 6, true), track(3, "A_AC3", 6, false), track(4, "A_EAC3", 8, true)];
        let (picked, kind) = choose_audio(&tracks, BOTH).unwrap();
        assert_eq!((picked.track, kind), (4, AudioKind::Eac3 { sample_rate: 48000 }), "the default of the playable ones");
        let (picked, kind) = choose_audio(&tracks, AudioOptions { ac3: true, eac3: false, dts: false, ..AudioOptions::default() }).unwrap();
        assert_eq!((picked.track, kind), (3, AudioKind::Ac3 { sample_rate: 48000 }));
        assert!(choose_audio(&tracks, AudioOptions::default()).is_none(), "nothing may be passed through");
        assert!(choose_audio(&[track(1, "A_DTS", 6, true), track(2, "A_FLAC", 2, false)], BOTH).is_none(), "no decoder for these yet");
        assert!(choose_audio(&[], BOTH).is_none());
    }

    #[test]
    fn a_dts_track_plays_when_dts_may_be_passed_through() {
        let tracks = [track(1, "A_DTS", 6, true), track(2, "A_AC3", 6, false)];
        let all = AudioOptions { ac3: true, eac3: true, dts: true, ..AudioOptions::default() };
        assert_eq!(choose_audio(&tracks, all).unwrap().1, AudioKind::Dts { sample_rate: 48000 });
        assert_eq!(choose_audio(&tracks, BOTH).unwrap().0.track, 2, "without DTS the Dolby Digital track is taken");
        assert_eq!(audio_label(&tracks[0]), "DTS 5.1");
    }

    #[test]
    fn a_truehd_track_plays_when_truehd_may_be_passed_through() {
        let tracks = [track(1, "A_TRUEHD", 8, true), track(2, "A_AC3", 6, false)];
        let on = AudioOptions { ac3: true, truehd: true, ..AudioOptions::default() };
        assert_eq!(choose_audio(&tracks, on).unwrap().1, AudioKind::TrueHd { sample_rate: 48000 });
        assert_eq!(audio_label(&tracks[0]), "TRUEHD 7.1");
        assert_eq!(choose_audio(&tracks, AudioOptions { ac3: true, ..AudioOptions::default() }).unwrap().0.track, 2);
    }

    #[test]
    fn the_first_playable_track_is_taken_when_none_is_marked_default() {
        let tracks = [track(5, "A_EAC3", 6, false), track(6, "A_AC3", 6, false)];
        assert_eq!(choose_audio(&tracks, BOTH).unwrap().0.track, 5);
    }

    #[test]
    fn the_label_has_the_codec_and_the_layout() {
        assert_eq!(audio_label(&track(1, "A_EAC3", 6, false)), "EAC3 5.1");
        assert_eq!(audio_label(&track(1, "A_AC3", 8, false)), "AC3 7.1");
        assert_eq!(audio_label(&track(1, "A_AC3", 2, false)), "AC3 2.0");
        assert_eq!(audio_label(&track(1, "A_TRUEHD", 8, false)), "TRUEHD 7.1");
    }

    #[test]
    fn the_pictures_start_when_the_sound_is_heard() {
        use std::time::{Duration, Instant};
        let ahead = |latency_ms: u64, delay: i64| {
            let now = Instant::now();
            let origin = clock_origin(Duration::from_millis(latency_ms), delay);
            (origin.checked_duration_since(now).map(|d| d.as_millis() as i64)).unwrap_or_else(|| -(now.duration_since(origin).as_millis() as i64))
        };
        assert!((100..=105).contains(&ahead(100, 0)));
        assert!((150..=155).contains(&ahead(100, 50)), "a slow receiver: the picture waits longer");
        assert!((-205..=-195).contains(&ahead(100, -300)), "a quick receiver: the picture is due 200 ms ago");
    }
}
