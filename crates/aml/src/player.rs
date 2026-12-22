//! A playback session: demux a file, decode on the hardware and show each frame at its time.
//!
//! One thread demuxes and writes access units into the decoder; the session thread takes the
//! decoded frames from the video queue and releases each at the refresh of the display that puts it
//! on the HDMI link when its sound is heard (`avsync`). A start, a seek and a resume set the clock from the
//! position of the sound card; while it plays the clock follows that position. The status is readable at any
//! time from other threads.

use crate::avsync::{shift, AvClock, Position, Presenter};
use crate::vblank::Vblanks;
use crate::{parse_hdr10_sei, parse_hdr10p_sei, set_3d_mode, write_sysfs, AudioInfo, AudioKind, AudioOut, Codec, DtsExtension, DvHandling, Stereo3d, SubtitleCue, SubtitleImageMeta, SubtitleInfo, DvMode, Demuxer, Hdr10, VideoDecoder, Result, Source, Transfer, VideoOutput};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Access units written before the decoder starts to output.
const PREFILL: usize = 12;
/// How long after the last frame, with the file read to its end, the session counts as finished.
const END_GRACE: Duration = Duration::from_millis(1500);
/// How long after a refresh a frame is released: the interrupt that takes the previous frame is over by then.
const RELEASE_MARGIN: Duration = Duration::from_millis(2);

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
    /// The bitmap subtitle on screen now (PGS / VobSub), if any.
    pub subtitle_image: Option<SubtitleImageMeta>,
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
    /// What the receiver gets of a DTS track, for the mark on the screen: see `audio_profile`.
    pub profile: Option<&'static str>,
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
    pub dts_hd: bool,
    pub truehd: bool,
    pub downmix_stereo: bool,
    pub night_mode: bool,
    /// Per format: how much later (earlier when negative) than it leaves the sound card the sound is heard, against
    /// the delay of the display, in milliseconds.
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
            AudioKind::Dts { .. } | AudioKind::DtsHd { .. } => self.delay_dts_ms,
            AudioKind::TrueHd { .. } => self.delay_truehd_ms,
            AudioKind::Pcm { .. } | AudioKind::Decoded { .. } => 0,
        };
        ms.clamp(-1000, 1000) as i64
    }
}

/// Whether a DTS track is DTS-HD (Master Audio, DTS:X or High Resolution): what its packets say (`probe_dts`), else, for a
/// track that was not probed, what its name says.
fn is_dts_hd(t: &AudioInfo) -> bool {
    match t.dts_ext {
        DtsExtension::Lossless | DtsExtension::HighRes => true,
        DtsExtension::None => t.name.as_deref().is_some_and(|n| {
            let n = n.to_lowercase();
            n.contains("hd") || n.contains("dts:x") || n.contains("hra")
        }),
    }
}

/// What the packets of a DTS track carry beyond the core, from its first packets: the container does not say, and many
/// files give the track no name. `None` when nothing could be read.
fn probe_dts(source: &Source, track: u64) -> DtsExtension {
    let Ok(reader) = source.open() else { return DtsExtension::None };
    let Ok((mut demuxer, _)) = Demuxer::open(reader, DvHandling::Drop) else { return DtsExtension::None };
    demuxer.select_audio(Some(track));
    let (mut seen, mut found) = (0, DtsExtension::None);
    // the audio packets arrive with the video; a few seconds of film hold hundreds of them
    for _ in 0..240 {
        if !matches!(demuxer.next_access_unit(), Ok(Some(_))) {
            break;
        }
        for packet in demuxer.take_audio() {
            match crate::dts_extension(&packet.data) {
                DtsExtension::Lossless => return DtsExtension::Lossless,
                DtsExtension::HighRes => found = DtsExtension::HighRes,
                DtsExtension::None => {}
            }
            seen += 1;
        }
        if seen >= 8 {
            break;
        }
    }
    found
}

/// How a track is played: passed through as compressed IEC 61937 bursts or decoded to linear PCM.
pub fn audio_kind(t: &AudioInfo, options: AudioOptions) -> Option<AudioKind> {
    if t.sample_rate == 0 {
        return None;
    }
    match t.codec.as_str() {
        "A_AC3" if options.ac3 => Some(AudioKind::Ac3 { sample_rate: t.sample_rate }),
        "A_EAC3" if options.eac3 => Some(AudioKind::Eac3 { sample_rate: t.sample_rate }),
        // DTS-HD is what the packets say (`probe_dts`); the name of the track is the guess where they were not looked at
        "A_DTS" if options.dts_hd && is_dts_hd(t) => Some(AudioKind::DtsHd { sample_rate: t.sample_rate }),
        "A_DTS" if options.dts => Some(AudioKind::Dts { sample_rate: t.sample_rate }),
        "A_TRUEHD" if options.truehd => Some(AudioKind::TrueHd { sample_rate: t.sample_rate }),
        codec => {
            if let Some(format) = crate::pcm::PcmFormat::from_codec(codec, 16) {
                Some(AudioKind::Pcm {
                    sample_rate: t.sample_rate,
                    channels: t.channels.max(2),
                    format,
                    downmix_stereo: options.downmix_stereo,
                    night_mode: options.night_mode,
                })
            } else if let Some(sw) = crate::pcm::SwAudioCodec::from_codec(codec) {
                Some(AudioKind::Decoded {
                    codec: sw,
                    sample_rate: t.sample_rate,
                    channels: t.channels.max(2),
                    downmix_stereo: options.downmix_stereo,
                    night_mode: options.night_mode,
                })
            } else if (options.downmix_stereo || options.night_mode)
                && crate::pcm::SwAudioCodec::from_passthrough_fallback(codec).is_some()
            {
                let sw = crate::pcm::SwAudioCodec::from_passthrough_fallback(codec).unwrap();
                Some(AudioKind::Decoded {
                    codec: sw,
                    sample_rate: t.sample_rate,
                    channels: t.channels.max(2),
                    downmix_stereo: options.downmix_stereo,
                    night_mode: options.night_mode,
                })
            } else {
                None
            }
        }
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
        playable: t.is_playable(),
    }
}

/// What the receiver gets of a DTS track, for the mark on the screen: `dts` (the core), `dts-hd-ma` (Master Audio, and DTS:X,
/// which the track information of the server tells apart) or `dts-hd-hra` (High Resolution). It follows what is sent, so a
/// DTS-HD track with the setting off is the core. `None` for the other formats, whose marks the label tells.
pub fn audio_profile(track: &AudioInfo, options: AudioOptions) -> Option<&'static str> {
    match audio_kind(track, options)? {
        AudioKind::Dts { .. } => Some("dts"),
        AudioKind::DtsHd { .. } if track.dts_ext == DtsExtension::HighRes || (track.dts_ext == DtsExtension::None && track.name.as_deref().is_some_and(|n| n.to_lowercase().contains("hra"))) => Some("dts-hd-hra"),
        AudioKind::DtsHd { .. } => Some("dts-hd-ma"),
        _ => None,
    }
}

/// A short name of the track for the screen, such as `EAC3 5.1`.
pub fn audio_label(track: &AudioInfo) -> String {
    let codec = match track.codec.as_str() {
        "A_AC3" => "AC3",
        "A_EAC3" => "EAC3",
        "A_DTS" => "DTS",
        "A_MPEG/L3" => "MP3",
        "A_MPEG/L2" => "MP2",
        "A_MPEG/L1" => "MP1",
        c if c == "A_AAC" || c.starts_with("A_AAC/") => "AAC",
        "A_FLAC" => "FLAC",
        "A_VORBIS" => "VORBIS",
        "A_ALAC" => "ALAC",
        "A_OPUS" => "OPUS",
        "A_WMA" => "WMA",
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
    /// Output HDR10+ dynamic metadata when present in HEVC T.35 SEI NAL units.
    pub hdr10_plus: bool,
    /// Where playback starts, in microseconds (the resume point); 0 starts at the beginning.
    pub start_us: u64,
}

/// An environment variable that is set to something; an empty value counts as unset.
fn env_flag(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty())
}

/// Starts the sound and the clock for the picture `media_us`, which can be on the HDMI link `lead` from now. The
/// picture is due when its sound is heard: at the time it leaves the sound card plus the receiver's delay.
fn start_clock(audio: Option<&AudioOut>, media_us: u64, lead: Duration) -> AvClock {
    let delay_us = audio.map_or(0, |a| a.receiver_delay_ms()) * 1000;
    let sound_lead_us = lead.as_micros() as i64 - delay_us;
    if let Some(position) = audio.and_then(|a| a.begin(media_us, Duration::from_micros(sound_lead_us.max(0) as u64))) {
        return AvClock::new(position, delay_us);
    }
    // no sound, or not yet: the pictures start and the sound joins them
    let position = Position { at: shift(Instant::now(), sound_lead_us), media_us: media_us as i64 };
    if let Some(audio) = audio {
        audio.join(position);
    }
    AvClock::new(position, delay_us)
}

/// Asks the owner of the display for a mode and a Dolby Vision state (`DvMode::name`).
/// Returns `true` when the display switched live in-place (playback continues immediately)
/// or `false` when the browser is restarting (the session ends in `State::Switching`).
pub type ModeRequest = Box<dyn Fn(&str, &str) -> bool + Send + Sync>;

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
                subtitle_image: None,
            }),
            stop: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            seek_to: Mutex::new(None),
            stop_at: Mutex::new(None),
            tweaks: Mutex::new(PlaybackTweaks::default()),
            audio_request: Mutex::new(None),
            audio_delays: Mutex::new(None),
            subtitles: Mutex::new(SubtitleState::default()),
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
            .filter(|cue| cue.image.is_none() && cue.start_us <= status.position_us && status.position_us < cue.end_us)
            .map(|cue| cue.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
            .into();
        status.subtitle_text = status.subtitle_text.filter(|t| !t.is_empty());
        status.subtitle_image = subtitles
            .cues
            .iter()
            .rev()
            .find(|cue| cue.image.is_some() && cue.start_us <= status.position_us && status.position_us < cue.end_us)
            .and_then(|cue| cue.image.as_ref().map(|img| img.meta()));
        status
    }

    /// Returns the PNG bytes of a decoded bitmap subtitle by its image ID.
    pub fn subtitle_png(&self, id: u64) -> Option<Arc<Vec<u8>>> {
        let subtitles = self.shared.subtitles.lock().unwrap();
        subtitles.cues.iter().find_map(|cue| cue.image.as_ref().filter(|img| img.id == id).map(|img| img.png.clone()))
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

/// Reads advertised display modes from `amhdmitx0/disp_cap` (5.15) or the connected HDMI DRM connector (6.12+).
fn read_advertised_modes() -> String {
    if let Ok(s) = std::fs::read_to_string("/sys/class/amhdmitx/amhdmitx0/disp_cap") {
        if !s.trim().is_empty() {
            return s;
        }
    }
    if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.contains("HDMI") {
                // Force a DRM connector re-probe so the sysfs mode list is refreshed after HDMI hotplug.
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

/// The display mode that fits a video: its own resolution (4K or 1080p) at a refresh rate that is
/// a multiple of the frame rate, taken from the modes the display advertises (`disp_cap` or DRM `modes`).
fn pick_mode(width: u32, height: u32, fps_num: u32, fps_den: u32, advertised: &str) -> Option<String> {
    let modes: Vec<&str> = advertised.split_whitespace().map(|m| m.trim_end_matches('*')).collect();
    let lines = if width > 2560 || height > 1440 { "2160p" } else { "1080p" };
    let fps = fps_num as f64 / fps_den as f64;
    let matched = [(24.0, 24), (25.0, 25), (30.0, 30), (50.0, 50), (60.0, 60)]
        .iter()
        .find(|(nominal, _)| (fps - nominal).abs() < 0.1 || (fps * 1.001 - nominal).abs() < 0.1)
        .map(|&(nominal, hz)| (hz, (fps - nominal).abs() >= 0.01 && (fps * 1.001 - nominal).abs() < 0.1))
        .or_else(|| (fps > 0.0).then(|| (if fps <= 30.0 { 24 } else { 60 }, false)))?;
    let (rate, fractional) = matched;
    if fractional {
        let frac_name = format!("{lines}{}hz", rate - 1);
        if modes.contains(&frac_name.as_str()) {
            return Some(frac_name);
        }
    }
    let name = format!("{lines}{rate}hz");
    modes.contains(&name.as_str()).then_some(name)
}

/// The rectangle of the video layer that shows a picture of the given shape as large as it fits on the display, in the
/// middle, with bars where the shapes differ: left, top, right and bottom edge as the `axis` file wants them.
fn fit_axis(width: u32, height: u32, aspect: f64) -> (u32, u32, u32, u32) {
    if !(aspect.is_finite() && aspect > 0.1) {
        return (0, 0, width - 1, height - 1);
    }
    let (w, h) = if aspect > width as f64 / height as f64 {
        (width, ((width as f64 / aspect).round() as u32).clamp(1, height))
    } else {
        (((height as f64 * aspect).round() as u32).clamp(1, width), height)
    };
    let (x, y) = ((width - w) / 2, (height - h) / 2);
    (x, y, x + w - 1, y + h - 1)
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
/// - `blackout_policy` 0 leaves the last frame on screen while the decoder is closed, around a reset.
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
        set_3d_mode(Stereo3d::Off);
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
    let (mut demuxer, mut info) = Demuxer::open(source.open()?, DvHandling::Drop)?;
    if options.audio.dts_hd {
        for t in info.audio.iter_mut().filter(|t| t.codec == "A_DTS") {
            t.dts_ext = probe_dts(&source, t.track);
        }
    }
    let mut first = demuxer.next_access_unit()?.ok_or("the file has no video")?;
    // What happens to the Dolby Vision data: a file with an enhancement layer (profile 7) keeps both layers and
    // uses the stream path, or, when the user chose it, is converted to profile 8.1 and plays on the single-layer
    // path, which restarts cleanly at a seek; LUMON_NO_DV=1 plays the HDR10 base layer.
    let mut handling = DvHandling::Drop;
    let mut dv = DvMode::Off;
    if options.dolby_vision && !env_flag("LUMON_NO_DV") && (first.dv_rpu || first.dv_el) {
        handling = if first.dv_el && options.convert_dv_to_81 { DvHandling::ConvertTo81 } else { DvHandling::Keep };
    }
    // the audio track that plays
    let mut audio_options = options.audio;
    let mut audio_choice = choose_audio(&info.audio, audio_options);
    if handling != DvHandling::Drop || audio_choice.is_some() {
        // the first read dropped the Dolby Vision NAL units and the audio: read again with them
        (demuxer, _) = Demuxer::open(source.open()?, handling)?;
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
            .map(|t| AudioTrackStatus { id: t.track, label: audio_label(t), language: t.language.clone(), name: t.name.clone(), default: t.default, playable: audio_kind(t, audio_options).is_some(), profile: audio_profile(t, audio_options) })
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
    let advertised = read_advertised_modes();
    shared.status.lock().unwrap().wanted_mode = pick_mode(info.width, info.height, info.fps_num, info.fps_den, &advertised);
    let mut mode = std::fs::read_to_string("/sys/class/display/mode").unwrap_or_default().trim().to_string();
    // the lock is released before the state changes below, which take it again
    let wanted = shared.status.lock().unwrap().wanted_mode.clone();
    if let Some(control) = &on_mode {
        let switch_mode = wanted.as_ref().is_some_and(|w| *w != mode);
        if switch_mode || control.current_dv != dv.name() {
            let target_mode = wanted.as_deref().unwrap_or(&mode);
            if (control.request)(target_mode, dv.name()) {
                mode = target_mode.to_string();
            } else {
                set_state(shared, State::Switching);
                return Ok(());
            }
        }
    }
    let (width, height) = display_size(&mode);
    let (x0, y0, x1, y1) = fit_axis(width, height, info.aspect);
    write_sysfs("/sys/class/video/axis", &format!("{x0} {y0} {x1} {y1}"));

    // whatever ends the session, an error included, the video is switched off and the HDMI mute is back; the decoder and
    // the output declared below are dropped before this guard
    let _display = DisplayGuard(shared);
    shared.tweaks.lock().unwrap().keep_last_frame();
    if info.codec == Codec::H264Mvc {
        set_3d_mode(Stereo3d::FramePacked);
    }
    let hdr10_meta = shared.status.lock().unwrap().hdr10.clone();
    let output = VideoOutput::open()?;
    let mut decoder = Some(VideoDecoder::open_with_hdr(info.codec, info.width, info.height, info.fps_num, info.fps_den, dv, hdr10_meta.as_ref())?);
    let send_hdr10p = options.hdr10_plus && dv == DvMode::Off;
    let mut audio_out = audio_choice.as_ref().map(|(track, kind)| {
        AudioOut::start_alsa_with_extra(*kind, track.codec_private.clone()).with_receiver_delay(audio_options.delay_ms(*kind))
    });
    // one segment per start position: a seek ends the segment and the next one starts at the target,
    // reusing the already-open demuxer so seeks skip re-parsing container headers
    let mut target_us = options.start_us;
    let mut initial_first = if options.start_us > 0 { None } else { Some(first) };
    let mut decoder_used = false;
    let mut fel_recoveries = 0u32;
    let outcome = loop {
        let first = match initial_first.take() {
            Some(first) => first,
            None => {
                set_state(shared, State::Loading);
                // coalesce rapid skip presses so only the final target resets/reopens the decoder
                if decoder_used
                    && shared.audio_request.lock().unwrap().is_none()
                    && shared.audio_delays.lock().unwrap().is_none()
                {
                    const SEEK_COALESCE: Duration = Duration::from_millis(350);
                    let mut last_seek = Instant::now();
                    while last_seek.elapsed() < SEEK_COALESCE {
                        if shared.stop.load(Ordering::Relaxed) {
                            break;
                        }
                        if let Some(newer) = shared.seek_to.lock().unwrap().take() {
                            target_us = newer;
                            last_seek = Instant::now();
                        }
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    if shared.stop.load(Ordering::Relaxed) {
                        break Ok(());
                    }
                }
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
                            audio_out = Some(
                                AudioOut::start_alsa_with_extra(kind, track.codec_private.clone())
                                    .with_receiver_delay(audio_options.delay_ms(kind)),
                            );
                            audio_choice = Some((track.clone(), kind));
                            let mut status = shared.status.lock().unwrap();
                            status.audio = Some(audio_label(track));
                            status.audio_track = Some(wanted);
                        }
                    }
                }
                // lines read for the old position are of no use at the new one
                shared.subtitles.lock().unwrap().cues.clear();
                demuxer.select_audio(audio_choice.as_ref().map(|(track, _)| track.track));
                demuxer.select_subtitle(shared.subtitles.lock().unwrap().track);
                if demuxer.seek(target_us).is_err() {
                    let (mut reopened, _) = Demuxer::open(source.open()?, handling)?;
                    reopened.select_audio(audio_choice.as_ref().map(|(track, _)| track.track));
                    reopened.select_subtitle(shared.subtitles.lock().unwrap().track);
                    reopened.seek(target_us)?;
                    demuxer = reopened;
                }
                if let Some(newer) = shared.seek_to.lock().unwrap().take() {
                    target_us = newer;
                    continue;
                }
                // a position at the very end of the file has nothing left to show: the playback is over
                let Some(first) = demuxer.next_access_unit()? else {
                    set_state(shared, State::Ended);
                    break Ok(());
                };
                if decoder_used {
                    if dv == DvMode::Layered {
                        // Dual-layer Profile 7 FEL (STREAM_TYPE_STREAM) can desync its BL+EL parser across
                        // codec_reset(); reopen back-to-back now that `first` is buffered (~40-60 ms)
                        // so amdolby_vision stays in Dolby Vision without dropping to SDR.
                        let reopen_started = Instant::now();
                        drop(decoder.take());
                        while let Ok(Some(frame)) = output.dequeue() {
                            let _ = output.queue(frame.index, true);
                        }
                        decoder = Some(VideoDecoder::open_with_hdr(
                            info.codec,
                            info.width,
                            info.height,
                            info.fps_num,
                            info.fps_den,
                            dv,
                            hdr10_meta.as_ref(),
                        )?);
                        eprintln!("player: profile 7 FEL decoder reopened in {} ms", reopen_started.elapsed().as_millis());
                    } else if let Some(dec) = decoder.as_mut() {
                        dec.reset();
                    }
                }
                eprintln!("player: seek to {} ms prepared in {} ms", target_us / 1000, started.elapsed().as_millis());
                first
            }
        };
        decoder_used = true;
        let frames_before = shared.status.lock().unwrap().frames_shown;
        match play_segment(shared, &output, decoder.as_mut().unwrap(), audio_out.as_ref(), &mut demuxer, first, target_us, send_hdr10p) {
            Ok(SegmentEnd::Seek(position)) => {
                fel_recoveries = 0;
                target_us = position;
            }
            Ok(SegmentEnd::Done) => break Ok(()),
            Err(e) if e == "decoder stalled" && dv == DvMode::Layered && fel_recoveries < 3 => {
                let status = shared.status.lock().unwrap();
                if status.frames_shown > frames_before + 48 {
                    fel_recoveries = 0;
                }
                fel_recoveries += 1;
                let resume_at = status.position_us.max(target_us) + 2_000_000;
                drop(status);
                eprintln!("player: profile 7 FEL decoder stalled, recovering at {} ms (attempt {fel_recoveries}/3)", resume_at / 1000);
                target_us = resume_at;
            }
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
fn play_segment(shared: &Shared, output: &VideoOutput, decoder: &mut VideoDecoder, audio: Option<&AudioOut>, demuxer: &mut Demuxer<Box<dyn crate::MediaRead>>, first: crate::AccessUnit, target_us: u64, send_hdr10p: bool) -> Result<SegmentEnd> {
    let origin_pts = first.pts_us;
    let skip_before_us = target_us.saturating_sub(origin_pts);
    let started = Instant::now();
    // the sound starts again at the target; the packets read while the target was found come first
    if let Some(audio) = audio {
        audio.seek(target_us);
    }
    let eof = AtomicBool::new(false);
    let stream_ready = AtomicBool::new(decoder.is_stream_ready());
    let display_done = AtomicBool::new(false);
    let writer_done = AtomicBool::new(false);
    let writer_error: Mutex<Option<String>> = Mutex::new(None);
    let (eof, stream_ready, display_done, writer_done, writer_error) = (&eof, &stream_ready, &display_done, &writer_done, &writer_error);

    let mut outcome = Ok(DisplayEnd::Stopped);
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let mut written = 0usize;
            let mut unit = Some(first);
            let mut result: Result<()> = Ok(());
            // the audio of a file is read together with its video: hand each packet on as it comes
            let forward = |demuxer: &mut Demuxer<Box<dyn crate::MediaRead>>| {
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
                    for cue in cues {
                        // A PGS clear marker or new bitmap cue ends any open-ended earlier bitmap cue.
                        if cue.image.is_some() || (cue.text.is_empty() && cue.start_us == cue.end_us) {
                            for prev in subtitles.cues.iter_mut().rev() {
                                if prev.image.is_some() && prev.end_us > cue.start_us {
                                    prev.end_us = cue.start_us;
                                }
                            }
                        }
                        if cue.image.is_some() || !cue.text.is_empty() {
                            subtitles.cues.push(cue);
                        }
                    }
                }
            };
            forward(demuxer);
            while let Some(au) = unit.take() {
                if shared.stop.load(Ordering::Relaxed) || display_done.load(Ordering::Relaxed) {
                    break;
                }
                if send_hdr10p {
                    if let Some(sei) = parse_hdr10p_sei(&au.data) {
                        decoder.checkin_hdr10p(&sei);
                    }
                }
                if let Err(e) = decoder.write_until(&au.data, au.pts_us.saturating_sub(origin_pts), &|| shared.stop.load(Ordering::Relaxed) || display_done.load(Ordering::Relaxed), &|| shared.paused.load(Ordering::Relaxed)) {
                    result = Err(e);
                    break;
                }
                if decoder.is_stream_ready() {
                    stream_ready.store(true, Ordering::Release);
                }
                written += 1;
                if written == PREFILL {
                    decoder.resume();
                }
                let next = demuxer.next_access_unit();
                forward(demuxer);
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
            decoder.mark_stream_ready();
            stream_ready.store(true, Ordering::Release);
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

        outcome = display_loop(shared, output, audio, eof, stream_ready, writer_error, skip_before_us, origin_pts, started);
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

fn display_loop(shared: &Shared, output: &VideoOutput, audio: Option<&AudioOut>, eof: &AtomicBool, stream_ready: &AtomicBool, writer_error: &Mutex<Option<String>>, skip_before_us: u64, base_us: u64, segment_started: Instant) -> Result<DisplayEnd> {
    let mut shown_in_segment = 0u64;
    let mut dropped_in_segment = 0u64;
    let mut late_in_segment = 0u64;
    let mut moved_us = 0i64;
    // set by the first frame of the segment and again by the first one after a pause
    let mut clock: Option<AvClock> = None;
    let mut presenter = Presenter::default();
    let mut vblanks = Vblanks::open(&std::fs::read_to_string("/sys/class/display/mode").unwrap_or_default());
    let mut paused = false;
    // the timestamp of the picture on screen, to restart the sound from it after a pause
    let mut last_shown_pts = skip_before_us;
    let mut pending: Option<crate::Frame> = None;
    let mut last_frame_at = Instant::now();

    while !shared.stop.load(Ordering::Relaxed) {
        if let Some(position) = shared.seek_to.lock().unwrap().take() {
            return Ok(DisplayEnd::Seek(position));
        }
        if shared.paused.load(Ordering::Relaxed) {
            if !paused {
                paused = true;
                set_state(shared, State::Paused);
                // the sound stops; it and the clock start again together
                if let (Some(audio), Some(_)) = (audio, clock.take()) {
                    audio.pause();
                    audio.resume(base_us + last_shown_pts);
                }
            }
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        if paused {
            paused = false;
            set_state(shared, State::Playing);
            presenter = Presenter::default();
        }

        if !stream_ready.load(Ordering::Acquire) && !eof.load(Ordering::Acquire) {
            if let Some(error) = writer_error.lock().unwrap().take() {
                return Err(error);
            }
            std::thread::sleep(Duration::from_millis(5));
            continue;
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
        let refresh = vblanks.now();
        let media_us = (base_us + frame.pts_us) as i64;
        let clock = clock.get_or_insert_with(|| start_clock(audio, media_us as u64, refresh.lead()));
        if let Some(measured) = audio.and_then(|a| a.position()) {
            if let Some(correction) = clock.observe(measured) {
                moved_us += correction;
                if correction.abs() >= 1000 {
                    eprintln!("player: the clock follows the sound by {correction} us, {moved_us} us in this segment");
                }
            }
        }
        let picture_at = clock.picture_at(media_us);
        let due = presenter.release_at(picture_at, media_us, &refresh) + RELEASE_MARGIN;
        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            // short sleeps keep stop and pause responsive
            std::thread::sleep(wait.min(Duration::from_millis(10)));
            pending = Some(frame);
            continue;
        }
        let edge = refresh.before(Instant::now());
        // a late frame gives way when the next one is due as well
        if presenter.is_late(picture_at, edge, &refresh) {
            if let Some(next) = output.dequeue()? {
                last_frame_at = Instant::now();
                pending = Some(next);
                if presenter.is_due(clock.picture_at((base_us + next.pts_us) as i64), edge, &refresh) {
                    output.queue(frame.index, true)?;
                    late_in_segment += 1;
                    continue;
                }
            }
        }
        output.queue(frame.index, false)?;
        presenter.released(edge, media_us);
        last_shown_pts = frame.pts_us;

        let mut status = shared.status.lock().unwrap();
        status.state = State::Playing;
        status.position_us = base_us + frame.pts_us;
        status.frames_shown += 1;
        shown_in_segment += 1;
        if status.frames_shown == 24 {
            shared.tweaks.lock().unwrap().overlay_survives_restarts();
        }
        if shown_in_segment == 1 {
            eprintln!("player: first frame of the segment shown {} ms after it started, {} earlier frames dropped", segment_started.elapsed().as_millis(), dropped_in_segment);
        }
        if shown_in_segment % 720 == 0 {
            let off_us = picture_at.saturating_duration_since(edge + refresh.period * 2).as_micros() as i64 - (edge + refresh.period * 2).saturating_duration_since(picture_at).as_micros() as i64;
            eprintln!("player: {shown_in_segment} frames shown, {late_in_segment} skipped, the picture is {off_us} us ahead of the sound, refresh {:.4} ms", refresh.period.as_secs_f64() * 1000.0);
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
    use super::{audio_kind, audio_label, audio_profile, choose_audio, display_size, pick_mode, start_clock, AudioOptions};
    use crate::{AudioInfo, AudioKind, AudioOut, AudioPacket, DtsExtension, Result, Sink};
    use std::time::{Duration, Instant};

    #[test]
    fn a_picture_is_fitted_into_the_display_with_bars_where_the_shapes_differ() {
        use super::fit_axis;
        assert_eq!(fit_axis(3840, 2160, 3840.0 / 1608.0), (0, 276, 3839, 1883), "scope in a 16:9 display: bars above and below");
        assert_eq!(fit_axis(1920, 1080, 16.0 / 9.0), (0, 0, 1919, 1079));
        assert_eq!(fit_axis(1920, 1080, 4.0 / 3.0), (240, 0, 1679, 1079), "4:3 in a 16:9 display: bars at the sides");
        assert_eq!(fit_axis(1920, 1080, 0.0), (0, 0, 1919, 1079), "an unknown shape fills the display");
    }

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

    #[test]
    fn the_profile_of_a_dts_track_is_what_the_receiver_gets() {
        let all = AudioOptions { dts: true, dts_hd: true, ..AudioOptions::default() };
        let dts = |name: Option<&str>, ext: DtsExtension| AudioInfo { name: name.map(str::to_string), dts_ext: ext, ..track(1, "A_DTS", 8, true) };
        assert_eq!(audio_profile(&dts(None, DtsExtension::None), all), Some("dts"));
        assert_eq!(audio_profile(&dts(None, DtsExtension::Lossless), all), Some("dts-hd-ma"));
        assert_eq!(audio_profile(&dts(None, DtsExtension::HighRes), all), Some("dts-hd-hra"));
        assert_eq!(audio_profile(&dts(Some("DTS-HD HRA 7.1"), DtsExtension::None), all), Some("dts-hd-hra"), "not probed: the name");
        assert_eq!(audio_profile(&dts(Some("DTS-HD MA 5.1"), DtsExtension::None), all), Some("dts-hd-ma"));
        // DTS-HD turned off in the settings: the receiver gets the core
        let core_only = AudioOptions { dts: true, dts_hd: false, ..AudioOptions::default() };
        assert_eq!(audio_profile(&dts(None, DtsExtension::Lossless), core_only), Some("dts"));
        // nothing is passed through: no profile; other formats have none
        assert_eq!(audio_profile(&dts(None, DtsExtension::Lossless), AudioOptions::default()), None);
        assert_eq!(audio_profile(&track(2, "A_EAC3", 6, false), all), None);
    }

    /// A DTS track that the container gives no name, as most demo files do: the packets decide.
    #[test]
    fn a_dts_track_is_dts_hd_when_its_packets_say_so_whatever_its_name() {
        let all = AudioOptions { dts: true, dts_hd: true, ..AudioOptions::default() };
        let dts = |name: Option<&str>, ext: DtsExtension| AudioInfo { name: name.map(str::to_string), dts_ext: ext, ..track(1, "A_DTS", 8, true) };
        let hd = AudioKind::DtsHd { sample_rate: 48000 };
        let core = AudioKind::Dts { sample_rate: 48000 };
        let kind = |t: &AudioInfo| audio_kind(t, all);
        assert_eq!(kind(&dts(None, DtsExtension::Lossless)), Some(hd), "MA and DTS:X without a name");
        assert_eq!(kind(&dts(None, DtsExtension::HighRes)), Some(hd), "High Resolution without a name");
        assert_eq!(kind(&dts(None, DtsExtension::None)), Some(core), "the core");
        // a track that was not probed keeps the guess by name
        assert_eq!(kind(&dts(Some("DTS-HD MA 5.1 @ 2082 kbps"), DtsExtension::None)), Some(hd));
        assert_eq!(kind(&dts(Some("DTS:X"), DtsExtension::None)), Some(hd));
        assert_eq!(kind(&dts(Some("DTS-HD HRA 7.1"), DtsExtension::None)), Some(hd));
        assert_eq!(kind(&dts(Some("Surround"), DtsExtension::None)), Some(core));
        // the setting that keeps DTS-HD away from the receiver
        let no_hd = AudioOptions { dts: true, dts_hd: false, ..AudioOptions::default() };
        assert_eq!(audio_kind(&dts(None, DtsExtension::Lossless), no_hd), Some(core));
    }

    fn track(n: u64, codec: &str, channels: u32, default: bool) -> AudioInfo {
        AudioInfo { track: n, codec: codec.to_string(), channels, sample_rate: 48000, language: None, name: None, default, dts_ext: Default::default(), codec_private: Vec::new() }
    }

    const BOTH: AudioOptions = AudioOptions { ac3: true, eac3: true, dts: false, dts_hd: false, truehd: false, downmix_stereo: false, night_mode: false, delay_ac3_ms: 0, delay_eac3_ms: 0, delay_dts_ms: 0, delay_truehd_ms: 0 };

    #[test]
    fn the_default_track_is_played_when_it_can_be_passed_through_else_the_first_that_can() {
        let tracks = [track(2, "A_DTS", 6, true), track(3, "A_AC3", 6, false), track(4, "A_EAC3", 8, true)];
        let (picked, kind) = choose_audio(&tracks, BOTH).unwrap();
        assert_eq!((picked.track, kind), (4, AudioKind::Eac3 { sample_rate: 48000 }), "the default of the playable ones");
        let (picked, kind) = choose_audio(&tracks, AudioOptions { ac3: true, eac3: false, dts: false, ..AudioOptions::default() }).unwrap();
        assert_eq!((picked.track, kind), (3, AudioKind::Ac3 { sample_rate: 48000 }));
        assert!(choose_audio(&tracks, AudioOptions::default()).is_none(), "nothing may be passed through");
        let (picked_flac, flac_kind) = choose_audio(&[track(1, "A_DTS", 6, true), track(2, "A_FLAC", 2, false)], BOTH).unwrap();
        assert_eq!(picked_flac.track, 2);
        assert_eq!(
            flac_kind,
            AudioKind::Decoded {
                codec: crate::pcm::SwAudioCodec::Flac,
                sample_rate: 48000,
                channels: 2,
                downmix_stereo: false,
                night_mode: false,
            }
        );
        assert!(choose_audio(&[track(1, "A_DTS", 6, true), track(2, "A_UNKNOWN", 2, false)], BOTH).is_none());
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

    /// A card at 48 kHz that plays in real time.
    struct RealTime {
        written: i64,
        started: Option<Instant>,
    }

    impl Sink for RealTime {
        fn write(&mut self, bytes: &[u8]) -> Result<()> {
            self.written += bytes.len() as i64 / 4;
            while self.delay_frames().is_some_and(|d| d > 9600) {
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(())
        }
        fn buffer_frames(&self) -> u64 {
            9600
        }
        fn start(&mut self) {
            self.started = Some(Instant::now());
        }
        fn delay_frames(&mut self) -> Option<i64> {
            self.started.map(|s| self.written - s.elapsed().as_micros() as i64 * 48 / 1000)
        }
        fn drain(&mut self) {}
        fn drop_buffered(&mut self) {
            *self = RealTime { written: 0, started: None };
        }
    }

    fn sound(delay_ms: i64) -> AudioOut {
        let out = AudioOut::start(AudioKind::Ac3 { sample_rate: 48000 }, Box::new(|_| Ok(Box::new(RealTime { written: 0, started: None }) as Box<dyn Sink>)));
        out.with_receiver_delay(delay_ms)
    }

    fn feed(out: &AudioOut, from: u64, count: u64) {
        let frame = &include_bytes!("../tests/tone.ac3")[..1792];
        for i in 0..count {
            out.push(AudioPacket { pts_us: from + i * 32_000, data: frame.to_vec() });
        }
    }

    /// Milliseconds from now until the picture is due.
    fn due_ms(at: Instant) -> i64 {
        let now = Instant::now();
        at.saturating_duration_since(now).as_millis() as i64 - now.saturating_duration_since(at).as_millis() as i64
    }

    #[test]
    fn the_first_picture_has_its_lead_and_matches_the_position_of_the_card() {
        for delay_ms in [0, 80, -300] {
            let out = sound(delay_ms);
            out.seek(1_000_000);
            feed(&out, 1_000_000, 60);
            let clock = start_clock(Some(&out), 1_000_000, Duration::from_millis(135));
            let first = clock.picture_at(1_000_000);
            assert!((110..=140).contains(&due_ms(first)), "delay {delay_ms}: {}", due_ms(first));
            std::thread::sleep(Duration::from_millis(400));
            let card = out.position().expect("the card plays");
            // the picture of what the card plays is due the receiver delay after it
            let late = due_ms(clock.picture_at(card.media_us)) - due_ms(card.at);
            assert!((late - delay_ms).abs() <= 3, "delay {delay_ms}: {late}");
        }
    }

    #[test]
    fn a_resume_and_a_seek_give_the_same_relation_as_a_start() {
        let out = sound(50);
        out.seek(0);
        feed(&out, 0, 60);
        start_clock(Some(&out), 0, Duration::from_millis(100));
        std::thread::sleep(Duration::from_millis(500));
        let check = |media_us: u64| {
            let clock = start_clock(Some(&out), media_us, Duration::from_millis(100));
            // a burst that begins well before the picture needs no silence and can take longer than the lead
            assert!((80..=150).contains(&due_ms(clock.picture_at(media_us as i64))), "{}", due_ms(clock.picture_at(media_us as i64)));
            std::thread::sleep(Duration::from_millis(200));
            let card = out.position().expect("the card plays");
            let late = due_ms(clock.picture_at(card.media_us)) - due_ms(card.at);
            assert!((late - 50).abs() <= 3, "{late}");
        };
        out.pause();
        out.resume(375_000);
        check(416_667);
        out.seek(60_000_000);
        feed(&out, 59_980_000, 60);
        check(60_000_000);
    }

    #[test]
    fn without_sound_the_pictures_start_after_the_lead() {
        let clock = start_clock(None, 7_000_000, Duration::from_millis(100));
        assert!((95..=100).contains(&due_ms(clock.picture_at(7_000_000))));
    }
}
