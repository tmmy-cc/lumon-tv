//! Sound: the audio thread that plays the packets of a file, and the ALSA sink it plays them through.
//!
//! Dolby Digital and Dolby Digital Plus go to the receiver as they are (IEC 61937 bursts, see `iec61937`).
//! The thread works against a [`Sink`], so everything but the sound card is testable; [`Alsa`] is the real
//! sink, loaded from `libasound.so.2` at run time.
//!
//! A playback starts with [`AudioOut::flush`] (the position to start from), then packets, then
//! [`AudioOut::begin`], which starts the sound and returns how long it takes to come out; the video waits for that
//! long before it shows the matching picture. Pausing drops what the card has buffered; the next flush replays the
//! most recent bursts from the position of the picture, so the sound neither jumps ahead nor skips.

use crate::iec61937::{pack_ac3, pack_dts, Eac3Packer, TruehdPacker};
use crate::{AudioPacket, Result};
use std::collections::VecDeque;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::Duration;

/// What the thread plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioKind {
    /// Dolby Digital: a burst per 1536-sample frame, sent as stereo at the sample rate.
    Ac3 { sample_rate: u32 },
    /// Dolby Digital Plus (and Atmos): a burst per 1536 samples, sent as stereo at four times the sample rate.
    Eac3 { sample_rate: u32 },
    /// The core of DTS: a burst per frame of 512, 1024 or 2048 samples, sent as stereo at the sample rate.
    Dts { sample_rate: u32 },
    /// Dolby TrueHD (and Atmos): a burst per MAT frame of 20 ms, sent as eight channels at 192 kHz.
    TrueHd { sample_rate: u32 },
}

impl AudioKind {
    /// The rate the sound card is opened with.
    pub fn link_rate(self) -> u32 {
        match self {
            AudioKind::Ac3 { sample_rate } | AudioKind::Dts { sample_rate } => sample_rate,
            AudioKind::Eac3 { sample_rate } => sample_rate * 4,
            // a MAT frame always fills the same time; 44.1 kHz material uses the 44.1 kHz family
            AudioKind::TrueHd { sample_rate } => if sample_rate % 11025 == 0 { 176400 } else { 192000 },
        }
    }

    /// Channels the sound card is opened with.
    pub fn link_channels(self) -> u32 {
        match self {
            AudioKind::TrueHd { .. } => 8,
            _ => 2,
        }
    }

    /// Bytes of one frame of the link (16-bit samples).
    fn frame_bytes(self) -> usize {
        self.link_channels() as usize * 2
    }

    /// Duration of one audio frame in microseconds.
    fn frame_us(self) -> u64 {
        match self {
            AudioKind::Ac3 { sample_rate } | AudioKind::Eac3 { sample_rate } => 1536 * 1_000_000 / sample_rate as u64,
            // the shortest frame: an older packet is dropped only when it surely ends before the position
            AudioKind::Dts { sample_rate } => 512 * 1_000_000 / sample_rate as u64,
            // one access unit of 40 samples
            AudioKind::TrueHd { sample_rate } => 40 * 1_000_000 / sample_rate as u64,
        }
    }

    /// Bursts queued before the sound starts: about 190 ms.
    fn preroll(self) -> usize {
        match self {
            AudioKind::Ac3 { .. } | AudioKind::Eac3 { .. } => 6,
            AudioKind::Dts { .. } => 18,
            AudioKind::TrueHd { .. } => 10,
        }
    }
}

/// Where the bytes of the bursts go.
pub trait Sink: Send {
    /// Writes the bytes (16-bit little-endian stereo samples), waiting while the card's buffer is full.
    fn write(&mut self, bytes: &[u8]) -> Result<()>;
    /// Frames written to the card that have not been played yet.
    fn delay_frames(&mut self) -> i64;
    /// Throws away what is buffered and stops.
    fn drop_buffered(&mut self);
}

type SinkFactory = Box<dyn FnOnce(AudioKind) -> Result<Box<dyn Sink>> + Send>;

enum Message {
    Packet(AudioPacket),
    Flush(u64),
    Begin(Sender<Duration>),
    Pause,
    /// Plays what is queued, then ends.
    Finish,
    Stop,
}

/// A burst ready to be written and the time of the audio it carries.
struct Burst {
    pts_us: u64,
    /// The time the burst takes on the link.
    duration_us: u64,
    bytes: Vec<u8>,
}

/// The audio thread. Dropping it stops the sound.
pub struct AudioOut {
    tx: Sender<Message>,
    delay_ms: i64,
    thread: Option<JoinHandle<()>>,
}

/// Bursts kept for a replay after a pause: about 1.3 seconds.
const HISTORY: usize = 40;

impl AudioOut {
    /// Starts the thread; the sound card is opened by `open` inside it.
    pub fn start(kind: AudioKind, open: SinkFactory) -> AudioOut {
        let (tx, rx) = channel();
        let thread = std::thread::spawn(move || run(kind, open, rx));
        AudioOut { tx, delay_ms: 0, thread: Some(thread) }
    }

    /// The real thing: Dolby Digital (Plus) to the HDMI device of the box.
    pub fn start_alsa(kind: AudioKind) -> AudioOut {
        AudioOut::start(kind, Box::new(|kind| Ok(Box::new(Alsa::open(kind)?) as Box<dyn Sink>)))
    }

    /// How much later than the card's latency the receiver plays this format, in milliseconds (negative: earlier).
    /// Receivers take different times to decode a format, so the picture is shifted by this much.
    pub fn with_receiver_delay(mut self, ms: i64) -> AudioOut {
        self.delay_ms = ms;
        self
    }

    pub fn set_receiver_delay(&mut self, ms: i64) {
        self.delay_ms = ms;
    }

    pub fn receiver_delay_ms(&self) -> i64 {
        self.delay_ms
    }

    pub fn push(&self, packet: AudioPacket) {
        let _ = self.tx.send(Message::Packet(packet));
    }

    /// Starts again at `from_us`: stops the sound, forgets what is queued older than that and replays the history
    /// from there (after a pause) or discards it (`from_us` far from it, after a seek).
    pub fn flush(&self, from_us: u64) {
        let _ = self.tx.send(Message::Flush(from_us));
    }

    /// Starts the sound with what is queued. Returns how long it takes until it is heard; zero when there is
    /// no sound card or nothing to play.
    pub fn begin(&self) -> Duration {
        let (reply, answer) = channel();
        if self.tx.send(Message::Begin(reply)).is_err() {
            return Duration::ZERO;
        }
        // the thread answers when the pre-roll is queued; the picture does not wait longer than this for it
        answer.recv_timeout(Duration::from_millis(700)).unwrap_or(Duration::ZERO)
    }

    /// Stops the sound at once (pause) and keeps what was played last; a flush and a begin start it again.
    pub fn pause(&self) {
        let _ = self.tx.send(Message::Pause);
    }

    /// Plays out what is queued (the end of the file) and ends the thread.
    pub fn finish(mut self) {
        let _ = self.tx.send(Message::Finish);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for AudioOut {
    fn drop(&mut self) {
        let _ = self.tx.send(Message::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct State {
    kind: AudioKind,
    sink: Option<Box<dyn Sink>>,
    eac3: Eac3Packer,
    truehd: TruehdPacker,
    /// Bursts waiting for their turn.
    queue: VecDeque<Burst>,
    /// The latest bursts that were written.
    history: VecDeque<Burst>,
    from_us: u64,
    playing: bool,
    /// A begin that waits for the pre-roll to be queued.
    pending_begin: Option<Sender<Duration>>,
}

impl State {
    fn burst(&self, pts_us: u64, bytes: Vec<u8>) -> Burst {
        let frames = (bytes.len() / self.kind.frame_bytes()) as u64;
        Burst { pts_us, duration_us: frames * 1_000_000 / self.kind.link_rate() as u64, bytes }
    }

    /// The bursts a packet completes: none while a burst is being collected.
    fn bursts_for(&mut self, packet: &AudioPacket) -> Vec<Burst> {
        match self.kind {
            AudioKind::Ac3 { .. } => pack_ac3(&packet.data).map(|b| self.burst(packet.pts_us, b)).into_iter().collect(),
            AudioKind::Eac3 { .. } => self.eac3.push(&packet.data).map(|b| self.burst(packet.pts_us, b)).into_iter().collect(),
            AudioKind::Dts { .. } => pack_dts(&packet.data).map(|b| self.burst(packet.pts_us, b)).into_iter().collect(),
            AudioKind::TrueHd { .. } => self.truehd.push(packet.pts_us, &packet.data).into_iter().map(|(pts, b)| self.burst(pts, b)).collect(),
        }
    }

    /// Writes one burst; a failing card ends the playing state (the thread goes on and keeps taking packets).
    fn play(&mut self, burst: Burst) {
        let ok = match self.sink.as_mut() {
            Some(sink) => sink.write(&burst.bytes).is_ok(),
            None => false,
        };
        if !ok {
            self.playing = false;
        }
        self.history.push_back(burst);
        while self.history.len() > HISTORY {
            self.history.pop_front();
        }
    }

    /// Stops the sound and keeps the history and the queue.
    fn pause(&mut self) {
        self.pending_begin = None;
        if let Some(sink) = self.sink.as_mut() {
            sink.drop_buffered();
        }
        self.playing = false;
        self.eac3.reset();
    }

    fn flush(&mut self, from_us: u64) {
        self.pending_begin = None;
        self.pause();
        // after a pause the position is where the history ends: replay from there; after a seek, or at the start,
        // the position is elsewhere and the history is of no use
        let replay: Vec<Burst> = self.history.drain(..).filter(|b| b.pts_us + b.duration_us > from_us).collect();
        let continues = replay.last().is_some_and(|b| b.pts_us + 2 * b.duration_us >= from_us) && replay.first().is_some_and(|b| b.pts_us <= from_us + b.duration_us);
        if !continues {
            // a seek or a start: a MAT frame that was being filled belongs to the old position
            self.truehd.reset();
        }
        let mut queue: VecDeque<Burst> = if continues { replay.into() } else { VecDeque::new() };
        // what was queued behind the history stays in line, what was queued from before the position goes
        queue.extend(self.queue.drain(..).filter(|b| b.pts_us + b.duration_us > from_us));
        self.queue = queue;
        self.from_us = from_us;
    }

    fn begin(&mut self) -> Duration {
        // the sound starts with what is queued; the card's buffer fills and the first sound is `delay` away
        let mut written = 0;
        while written < self.kind.preroll() {
            match self.queue.pop_front() {
                Some(burst) => {
                    self.play(burst);
                    written += 1;
                }
                None => break,
            }
        }
        if written == 0 || self.sink.is_none() {
            return Duration::ZERO;
        }
        self.playing = true;
        let frames = self.sink.as_mut().map(|s| s.delay_frames()).unwrap_or(0).max(0) as u64;
        Duration::from_micros(frames * 1_000_000 / self.kind.link_rate() as u64)
    }
}

fn run(kind: AudioKind, open: SinkFactory, rx: Receiver<Message>) {
    let sink = match open(kind) {
        Ok(sink) => Some(sink),
        Err(error) => {
            eprintln!("audio: no sound output: {error}");
            None
        }
    };
    let mut state = State { kind, sink, eac3: Eac3Packer::default(), truehd: TruehdPacker::default(), queue: VecDeque::new(), history: VecDeque::new(), from_us: 0, playing: false, pending_begin: None };
    loop {
        // while playing, the queued bursts are written between the messages
        let message = if state.playing && !state.queue.is_empty() {
            match rx.try_recv() {
                Ok(message) => message,
                Err(TryRecvError::Empty) => {
                    if let Some(burst) = state.queue.pop_front() {
                        state.play(burst);
                    }
                    continue;
                }
                Err(TryRecvError::Disconnected) => break,
            }
        } else {
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(message) => message,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        };
        match message {
            Message::Packet(packet) => {
                // an older packet than the start position is not played
                if packet.pts_us + state.kind.frame_us() <= state.from_us {
                    continue;
                }
                for burst in state.bursts_for(&packet) {
                    state.queue.push_back(burst);
                }
                // a begin that was waiting for the pre-roll starts now
                if state.pending_begin.is_some() && state.queue.len() >= state.kind.preroll() {
                    let latency = state.begin();
                    if let Some(reply) = state.pending_begin.take() {
                        let _ = reply.send(latency);
                    }
                }
            }
            Message::Flush(from_us) => state.flush(from_us),
            Message::Pause => state.pause(),
            Message::Begin(reply) => {
                if state.queue.len() >= state.kind.preroll() || state.sink.is_none() {
                    let latency = state.begin();
                    let _ = reply.send(latency);
                } else {
                    // not enough queued yet: answer when the packets have arrived
                    state.pending_begin = Some(reply);
                }
            }
            Message::Finish => {
                while state.playing {
                    match state.queue.pop_front() {
                        Some(burst) => state.play(burst),
                        None => break,
                    }
                }
                break;
            }
            Message::Stop => {
                if let Some(sink) = state.sink.as_mut() {
                    sink.drop_buffered();
                }
                break;
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// ALSA

use libloading::Library;
use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void, CString};

const SND_PCM_STREAM_PLAYBACK: c_int = 0;
const SND_PCM_FORMAT_S16_LE: c_int = 2;
const SND_PCM_ACCESS_RW_INTERLEAVED: c_int = 3;

/// IEC 958 channel status code of a sampling rate (AES3 byte), as the "hdmi" device takes it.
pub fn aes3_for_rate(rate: u32) -> &'static str {
    match rate {
        44100 => "0x00",
        32000 => "0x03",
        88200 => "0x08",
        96000 => "0x0a",
        176400 => "0x0c",
        192000 => "0x0e",
        _ => "0x02",
    }
}

/// The ALSA device for compressed audio: the receiver is told by the channel status that it is not PCM.
pub fn passthrough_device(rate: u32) -> String {
    let card = std::env::var("LUMEN_ALSA_HDMI").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "hdmi:CARD=AMLAUGESOUND,DEV=0".to_string());
    format!("{card},AES0=0x06,AES1=0x82,AES2=0x00,AES3={}", aes3_for_rate(rate))
}

type Pcm = *mut c_void;
type Mixer = *mut c_void;
type MixerId = *mut c_void;
type MixerElem = *mut c_void;

/// The functions of alsa-lib that are used.
struct Api {
    _lib: Library,
    open: unsafe extern "C" fn(*mut Pcm, *const c_char, c_int, c_int) -> c_int,
    set_params: unsafe extern "C" fn(Pcm, c_int, c_int, c_uint, c_uint, c_int, c_uint) -> c_int,
    writei: unsafe extern "C" fn(Pcm, *const c_void, c_ulong) -> c_long,
    recover: unsafe extern "C" fn(Pcm, c_int, c_int) -> c_int,
    delay: unsafe extern "C" fn(Pcm, *mut c_long) -> c_int,
    drop: unsafe extern "C" fn(Pcm) -> c_int,
    prepare: unsafe extern "C" fn(Pcm) -> c_int,
    close: unsafe extern "C" fn(Pcm) -> c_int,
    mixer_open: unsafe extern "C" fn(*mut Mixer, c_int) -> c_int,
    mixer_attach: unsafe extern "C" fn(Mixer, *const c_char) -> c_int,
    mixer_register: unsafe extern "C" fn(Mixer, *mut c_void, *mut c_void) -> c_int,
    mixer_load: unsafe extern "C" fn(Mixer) -> c_int,
    mixer_close: unsafe extern "C" fn(Mixer) -> c_int,
    id_malloc: unsafe extern "C" fn(*mut MixerId) -> c_int,
    id_free: unsafe extern "C" fn(MixerId),
    id_set_index: unsafe extern "C" fn(MixerId, c_uint),
    id_set_name: unsafe extern "C" fn(MixerId, *const c_char),
    find_selem: unsafe extern "C" fn(Mixer, MixerId) -> MixerElem,
    set_enum_item: unsafe extern "C" fn(MixerElem, c_int, c_uint) -> c_int,
}

impl Api {
    fn load() -> Result<Api> {
        unsafe {
            let lib = Library::new("libasound.so.2").map_err(|e| format!("libasound.so.2: {e}"))?;
            macro_rules! symbol {
                ($name:literal) => {
                    *lib.get(concat!($name, "\0").as_bytes()).map_err(|e| format!("{}: {e}", $name))?
                };
            }
            Ok(Api {
                open: symbol!("snd_pcm_open"),
                set_params: symbol!("snd_pcm_set_params"),
                writei: symbol!("snd_pcm_writei"),
                recover: symbol!("snd_pcm_recover"),
                delay: symbol!("snd_pcm_delay"),
                drop: symbol!("snd_pcm_drop"),
                prepare: symbol!("snd_pcm_prepare"),
                close: symbol!("snd_pcm_close"),
                mixer_open: symbol!("snd_mixer_open"),
                mixer_attach: symbol!("snd_mixer_attach"),
                mixer_register: symbol!("snd_mixer_selem_register"),
                mixer_load: symbol!("snd_mixer_load"),
                mixer_close: symbol!("snd_mixer_close"),
                id_malloc: symbol!("snd_mixer_selem_id_malloc"),
                id_free: symbol!("snd_mixer_selem_id_free"),
                id_set_index: symbol!("snd_mixer_selem_id_set_index"),
                id_set_name: symbol!("snd_mixer_selem_id_set_name"),
                find_selem: symbol!("snd_mixer_find_selem"),
                set_enum_item: symbol!("snd_mixer_selem_set_enum_item"),
                _lib: lib,
            })
        }
    }

    /// Sets enumerated controls of the card (name and item number), as the Kodi sink does before it opens the
    /// device. A control that is not there is skipped.
    fn set_controls(&self, card: &str, controls: &[(&str, u32)]) -> Result<()> {
        unsafe {
            let mut mixer: Mixer = std::ptr::null_mut();
            if (self.mixer_open)(&mut mixer, 0) < 0 {
                return Err("snd_mixer_open failed".to_string());
            }
            let card = CString::new(card).map_err(|e| e.to_string())?;
            if (self.mixer_attach)(mixer, card.as_ptr()) < 0 || (self.mixer_register)(mixer, std::ptr::null_mut(), std::ptr::null_mut()) < 0 || (self.mixer_load)(mixer) < 0 {
                (self.mixer_close)(mixer);
                return Err(format!("the mixer of {} cannot be loaded", card.to_string_lossy()));
            }
            let mut id: MixerId = std::ptr::null_mut();
            if (self.id_malloc)(&mut id) < 0 {
                (self.mixer_close)(mixer);
                return Err("snd_mixer_selem_id_malloc failed".to_string());
            }
            for (name, item) in controls {
                let name = CString::new(*name).map_err(|e| e.to_string())?;
                (self.id_set_index)(id, 0);
                (self.id_set_name)(id, name.as_ptr());
                let elem = (self.find_selem)(mixer, id);
                if elem.is_null() {
                    eprintln!("audio: the control {} is not there", name.to_string_lossy());
                    continue;
                }
                (self.set_enum_item)(elem, 0, *item);
            }
            (self.id_free)(id);
            (self.mixer_close)(mixer);
        }
        Ok(())
    }
}

/// The values of the Amlogic "IEC958 mode codec" controls.
fn codec_item(kind: AudioKind) -> u32 {
    match kind {
        AudioKind::Ac3 { .. } => 2,
        AudioKind::Dts { .. } => 3,
        AudioKind::Eac3 { .. } => 4,
        AudioKind::TrueHd { .. } => 7,
    }
}

/// The controls that route the sound to the HDMI transmitter: the source (Spdif_b = 1, Tdm_B = 3) and the format
/// of each source. TrueHD goes over the eight-channel TDM-B link, the others over SPDIF-B.
fn route_controls(kind: AudioKind) -> Vec<(&'static str, u32)> {
    let codec = codec_item(kind);
    let source = if matches!(kind, AudioKind::TrueHd { .. }) { 3 } else { 1 };
    vec![("HDMITX Audio Source Select", source), ("Audio spdif_b format", codec), ("Audio I2S to HDMITX Format", codec), ("Audio spdif format", codec)]
}

pub struct Alsa {
    api: Api,
    pcm: Pcm,
    frame_bytes: usize,
}

// SAFETY: the PCM handle is used by the audio thread only.
unsafe impl Send for Alsa {}

impl Alsa {
    /// Opens the device for `kind`: 16-bit samples, 100 ms of buffer, no resampling.
    pub fn open(kind: AudioKind) -> Result<Alsa> {
        let api = Api::load()?;
        // the card is told what the stream is before the device is opened
        if let Err(error) = api.set_controls("hw:0", &route_controls(kind)) {
            eprintln!("audio: the routing could not be set: {error}");
        }
        let rate = kind.link_rate();
        let device = match kind {
            // the eight-channel link of the card, the device that Kodi's "surround71" leads to
            AudioKind::TrueHd { .. } => std::env::var("LUMEN_ALSA_TDM").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "hw:CARD=AMLAUGESOUND,DEV=3".to_string()),
            _ => passthrough_device(rate),
        };
        let name = CString::new(device).map_err(|e| e.to_string())?;
        let mut pcm: Pcm = std::ptr::null_mut();
        let ret = unsafe { (api.open)(&mut pcm, name.as_ptr(), SND_PCM_STREAM_PLAYBACK, 0) };
        if ret < 0 {
            return Err(format!("snd_pcm_open {}: error {ret}", name.to_string_lossy()));
        }
        let ret = unsafe { (api.set_params)(pcm, SND_PCM_FORMAT_S16_LE, SND_PCM_ACCESS_RW_INTERLEAVED, kind.link_channels(), rate, 0, 100_000) };
        if ret < 0 {
            unsafe { (api.close)(pcm) };
            return Err(format!("snd_pcm_set_params {} channels at {rate} Hz: error {ret}", kind.link_channels()));
        }
        Ok(Alsa { api, pcm, frame_bytes: kind.frame_bytes() })
    }
}

impl Sink for Alsa {
    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        let mut frames = bytes.len() / self.frame_bytes;
        let mut data = bytes.as_ptr();
        while frames > 0 {
            let written = unsafe { (self.api.writei)(self.pcm, data as *const c_void, frames as c_ulong) };
            if written < 0 {
                // an underrun or a suspend: recover and write the rest again
                let ret = unsafe { (self.api.recover)(self.pcm, written as c_int, 1) };
                if ret < 0 {
                    return Err(format!("snd_pcm_writei: error {written}, recover {ret}"));
                }
                continue;
            }
            frames -= written as usize;
            data = unsafe { data.add(written as usize * self.frame_bytes) };
        }
        Ok(())
    }

    fn delay_frames(&mut self) -> i64 {
        let mut delay: c_long = 0;
        if unsafe { (self.api.delay)(self.pcm, &mut delay) } < 0 {
            return 0;
        }
        delay as i64
    }

    fn drop_buffered(&mut self) {
        unsafe {
            (self.api.drop)(self.pcm);
            (self.api.prepare)(self.pcm);
        }
    }
}

impl Drop for Alsa {
    fn drop(&mut self) {
        unsafe {
            (self.api.drop)(self.pcm);
            (self.api.close)(self.pcm);
        }
        // the card goes back to stereo PCM on SPDIF-B, where other players expect it
        let _ = self.api.set_controls("hw:0", &[("HDMITX Audio Source Select", 1), ("Audio spdif_b format", 0), ("Audio I2S to HDMITX Format", 0), ("Audio spdif format", 0)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    const AC3: &[u8] = include_bytes!("../tests/tone.ac3");
    const EAC3: &[u8] = include_bytes!("../tests/tone.eac3");

    /// Records what the thread does to the card.
    #[derive(Default)]
    struct Log {
        /// The first sample pair after the preamble of each written burst is not needed: the length is.
        writes: Vec<usize>,
        /// The AC-3 frame sizes in bits from the preambles, in write order.
        lengths: Vec<u16>,
        drops: usize,
        buffered_frames: i64,
    }

    struct Fake(Arc<Mutex<Log>>, usize);

    impl Sink for Fake {
        fn write(&mut self, bytes: &[u8]) -> Result<()> {
            let mut log = self.0.lock().unwrap();
            log.writes.push(bytes.len());
            log.lengths.push(u16::from_le_bytes([bytes[6], bytes[7]]));
            log.buffered_frames += (bytes.len() / self.1) as i64;
            Ok(())
        }
        fn delay_frames(&mut self) -> i64 {
            self.0.lock().unwrap().buffered_frames
        }
        fn drop_buffered(&mut self) {
            let mut log = self.0.lock().unwrap();
            log.drops += 1;
            log.buffered_frames = 0;
        }
    }

    /// `count` frames of 32 ms: the eight frames of the fixture, repeated.
    fn ac3_packets(count: usize) -> Vec<AudioPacket> {
        let frames: Vec<&[u8]> = AC3.chunks(1792).collect();
        (0..count).map(|i| AudioPacket { pts_us: i as u64 * 32_000, data: frames[i % frames.len()].to_vec() }).collect()
    }

    fn start(kind: AudioKind) -> (AudioOut, Arc<Mutex<Log>>) {
        let log = Arc::new(Mutex::new(Log::default()));
        let l = log.clone();
        (AudioOut::start(kind, Box::new(move |kind| Ok(Box::new(Fake(l, kind.frame_bytes())) as Box<dyn Sink>))), log)
    }

    #[test]
    fn the_link_rate_is_four_times_the_sample_rate_for_dolby_digital_plus() {
        assert_eq!(AudioKind::Ac3 { sample_rate: 48000 }.link_rate(), 48000);
        assert_eq!(AudioKind::Eac3 { sample_rate: 48000 }.link_rate(), 192000);
        assert_eq!(aes3_for_rate(48000), "0x02");
        assert_eq!(aes3_for_rate(192000), "0x0e");
        assert_eq!(aes3_for_rate(44100), "0x00");
        assert!(passthrough_device(192000).ends_with("AES0=0x06,AES1=0x82,AES2=0x00,AES3=0x0e"));
    }

    /// Waits until the log has at least `n` writes: the thread works on its own time.
    fn wait_for_writes(log: &Arc<Mutex<Log>>, n: usize) {
        for _ in 0..400 {
            if log.lock().unwrap().writes.len() >= n {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("only {} writes, wanted {n}", log.lock().unwrap().writes.len());
    }

    #[test]
    fn a_playback_starts_with_the_queued_bursts_reports_the_delay_and_plays_the_rest_in_order() {
        let (out, log) = start(AudioKind::Ac3 { sample_rate: 48000 });
        out.flush(0);
        for p in ac3_packets(8) {
            out.push(p);
        }
        let latency = out.begin();
        // six bursts of 1536 frames are buffered before the answer: 9216 frames at 48 kHz = 192 ms
        assert_eq!(latency, Duration::from_millis(192));
        for p in ac3_packets(10).into_iter().skip(8) {
            out.push(p);
        }
        out.finish();
        let log = log.lock().unwrap();
        assert_eq!(log.writes.len(), 10, "all ten bursts: {:?}", log.writes);
        assert!(log.writes.iter().all(|&n| n == 6144));
        assert!(log.lengths.iter().all(|&l| l == 1792 * 8));
    }

    #[test]
    fn packets_older_than_the_start_position_are_not_played() {
        let (out, log) = start(AudioKind::Ac3 { sample_rate: 48000 });
        out.flush(320_000); // ten frames in
        for p in ac3_packets(20) {
            out.push(p);
        }
        out.begin();
        out.finish();
        assert_eq!(log.lock().unwrap().writes.len(), 10, "frames 10 to 19");
    }

    #[test]
    fn a_pause_drops_the_card_and_the_resume_replays_from_the_position_of_the_picture() {
        let (out, log) = start(AudioKind::Ac3 { sample_rate: 48000 });
        out.flush(0);
        for p in ac3_packets(30) {
            out.push(p);
        }
        out.begin();
        wait_for_writes(&log, 30);
        out.pause();
        // the picture stopped at the 10th frame: the 20 bursts from there are written again
        out.flush(10 * 32_000);
        out.begin();
        out.finish();
        let log = log.lock().unwrap();
        assert_eq!(log.drops, 3, "the first flush, the pause and the second flush");
        assert_eq!(log.writes.len(), 30 + 20);
    }

    #[test]
    fn a_resume_without_history_for_the_position_starts_from_what_is_queued() {
        let (out, log) = start(AudioKind::Ac3 { sample_rate: 48000 });
        out.flush(0);
        for p in ac3_packets(10) {
            out.push(p);
        }
        out.begin();
        wait_for_writes(&log, 10);
        out.pause();
        // a position far beyond what was played: the history is no use, new packets follow
        out.flush(60_000_000);
        for p in ac3_packets(8).into_iter().map(|p| AudioPacket { pts_us: p.pts_us + 60_000_000, data: p.data }) {
            out.push(p);
        }
        out.begin();
        out.finish();
        assert_eq!(log.lock().unwrap().writes.len(), 10 + 8);
    }

    #[test]
    fn a_seek_forgets_the_old_audio() {
        let (out, log) = start(AudioKind::Ac3 { sample_rate: 48000 });
        out.flush(0);
        for p in ac3_packets(12) {
            out.push(p);
        }
        out.begin();
        wait_for_writes(&log, 12);
        out.flush(60_000_000);
        // an old packet that arrives late is not played
        out.push(AudioPacket { pts_us: 13 * 32_000, data: AC3[..1792].to_vec() });
        for p in ac3_packets(8).into_iter().map(|p| AudioPacket { pts_us: p.pts_us + 60_000_000, data: p.data }) {
            out.push(p);
        }
        out.begin();
        out.finish();
        assert_eq!(log.lock().unwrap().writes.len(), 12 + 8);
    }

    #[test]
    fn dolby_digital_plus_bursts_are_four_times_as_long() {
        let (out, log) = start(AudioKind::Eac3 { sample_rate: 48000 });
        out.flush(0);
        // the three access units of the fixture, repeated to eight
        let mut units = Vec::new();
        let mut pos = 0;
        while pos + 4 <= EAC3.len() {
            let size = (((EAC3[pos + 2] as usize & 7) << 8 | EAC3[pos + 3] as usize) + 1) * 2;
            units.push(&EAC3[pos..pos + size]);
            pos += size;
        }
        assert_eq!(units.len(), 3);
        for i in 0..8usize {
            out.push(AudioPacket { pts_us: i as u64 * 32_000, data: units[i % 3].to_vec() });
        }
        let latency = out.begin();
        out.finish();
        let log = log.lock().unwrap();
        assert_eq!(log.writes, vec![24576; 8]);
        // six bursts of 6144 frames at 192 kHz are buffered when the sound starts: 192 ms, as for 48 kHz
        assert_eq!(latency, Duration::from_millis(192));
    }

    #[test]
    fn dts_frames_are_played_with_a_preroll_of_the_same_length() {
        let dts = include_bytes!("../tests/tone.dts");
        let (out, log) = start(AudioKind::Dts { sample_rate: 48000 });
        out.flush(0);
        for (i, frame) in dts.chunks(1024).enumerate() {
            out.push(AudioPacket { pts_us: i as u64 * 10_667, data: frame.to_vec() });
        }
        // eighteen bursts of 512 frames at 48 kHz = 192 ms
        assert_eq!(out.begin(), Duration::from_millis(192));
        out.finish();
        let log = log.lock().unwrap();
        assert_eq!(log.writes, vec![2048; 24]);
    }

    #[test]
    fn truehd_access_units_become_mat_bursts_of_eight_channels_at_192_khz() {
        let thd = include_bytes!("../tests/tone.thd");
        let (out, log) = start(AudioKind::TrueHd { sample_rate: 48000 });
        assert_eq!(AudioKind::TrueHd { sample_rate: 48000 }.link_channels(), 8);
        out.flush(0);
        let mut pos = 0;
        let mut i = 0u64;
        while pos + 4 <= thd.len() {
            let size = ((((thd[pos] & 0x0F) as usize) << 8) | thd[pos + 1] as usize) * 2;
            if size == 0 || pos + size > thd.len() {
                break;
            }
            out.push(AudioPacket { pts_us: i * 833, data: thd[pos..pos + size].to_vec() });
            pos += size;
            i += 1;
        }
        // ten bursts of 3840 frames at 192 kHz = 200 ms
        assert_eq!(out.begin(), Duration::from_millis(200));
        out.finish();
        let log = log.lock().unwrap();
        assert_eq!(log.writes, vec![61440; 19]);
    }

    #[test]
    fn a_begin_before_the_pre_roll_is_there_waits_for_the_packets() {
        let (out, log) = start(AudioKind::Ac3 { sample_rate: 48000 });
        out.flush(0);
        let packets = ac3_packets(8);
        let (first, rest) = packets.split_at(2);
        for p in first {
            out.push(p.clone());
        }
        let rest = rest.to_vec();
        let sender = out.tx.clone();
        let feeder = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            for p in rest {
                let _ = sender.send(Message::Packet(p));
            }
        });
        let latency = out.begin();
        feeder.join().unwrap();
        assert_eq!(latency, Duration::from_millis(192), "answered when six bursts were queued");
        out.finish();
        assert_eq!(log.lock().unwrap().writes.len(), 8);
    }

    #[test]
    fn without_a_sound_card_nothing_breaks_and_the_latency_is_zero() {
        let out = AudioOut::start(AudioKind::Ac3 { sample_rate: 48000 }, Box::new(|_| Err("no card".to_string())));
        out.flush(0);
        for p in ac3_packets(8) {
            out.push(p);
        }
        assert_eq!(out.begin(), Duration::ZERO);
        out.pause();
        out.finish();
    }
}
