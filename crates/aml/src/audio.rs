//! Sound: the audio thread that plays the packets of a file, and the ALSA sink it plays them through.
//!
//! Dolby Digital and Dolby Digital Plus go to the receiver as they are (IEC 61937 bursts, see `iec61937`).
//! The thread works against a [`Sink`], so everything but the sound card is testable; [`Alsa`] is the real
//! sink, loaded from `libasound.so.2` at run time.
//!
//! A playback starts with [`AudioOut::seek`] (the position to start from), then packets, then
//! [`AudioOut::begin`], which starts the sound behind enough silence for the first picture to be ready and returns
//! the position of the sound card. While it plays, [`AudioOut::position`] reports that position after each burst: the
//! timestamp of the end of what was written less what the card has not played yet (`snd_pcm_delay`). The video follows
//! it. Pausing drops what the card has buffered; [`AudioOut::resume`] replays the most recent bursts from the
//! position of the picture.

use crate::iec61937::{pack_ac3, pack_dts, pack_dtshd, Eac3Packer, TruehdPacker};
use crate::pcm::{decode_pcm_to_f32, downmix_to_stereo, f32_to_s16_le, NightModeDrc, PcmFormat, SwAudioCodec, SwAudioDecoder};
use crate::avsync::Position;
use crate::{AudioPacket, Result};
use std::collections::VecDeque;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// What the thread plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioKind {
    /// Dolby Digital: a burst per 1536-sample frame, sent as stereo at the sample rate.
    Ac3 { sample_rate: u32 },
    /// Dolby Digital Plus (and Atmos): a burst per 1536 samples, sent as stereo at four times the sample rate.
    Eac3 { sample_rate: u32 },
    /// The core of DTS: a burst per frame of 512, 1024 or 2048 samples, sent as stereo at the sample rate.
    Dts { sample_rate: u32 },
    /// DTS-HD MA and DTS:X, and DTS-HD High Resolution (`high_res`): 32768-byte HBR bursts sent as eight channels at 192 kHz
    /// (or 176.4 kHz).
    DtsHd { sample_rate: u32, high_res: bool },
    /// Dolby TrueHD (and Atmos): a burst per MAT frame of 20 ms, sent as eight channels at 192 kHz.
    TrueHd { sample_rate: u32 },
    /// Decoded linear PCM (with optional stereo downmix and Night Mode DRC).
    Pcm { sample_rate: u32, channels: u32, format: PcmFormat, downmix_stereo: bool, night_mode: bool },
    /// Software-decoded compressed audio (AAC, FLAC, MP3/MP2/MP1, Vorbis, ALAC) output as linear PCM.
    Decoded { codec: SwAudioCodec, sample_rate: u32, channels: u32, downmix_stereo: bool, night_mode: bool },
}

impl AudioKind {
    /// The rate the sound card is opened with.
    pub fn link_rate(self) -> u32 {
        match self {
            AudioKind::Ac3 { sample_rate }
            | AudioKind::Dts { sample_rate }
            | AudioKind::Pcm { sample_rate, .. }
            | AudioKind::Decoded { sample_rate, .. } => sample_rate,
            AudioKind::Eac3 { sample_rate } => sample_rate * 4,
            // HBR links (TrueHD / DTS-HD) run at 192 kHz (or 176.4 kHz for 44.1 kHz family)
            AudioKind::TrueHd { sample_rate } | AudioKind::DtsHd { sample_rate, .. } => if sample_rate % 11025 == 0 { 176400 } else { 192000 },
        }
    }

    /// Channels the sound card is opened with.
    pub fn link_channels(self) -> u32 {
        match self {
            AudioKind::TrueHd { .. } | AudioKind::DtsHd { .. } => 8,
            AudioKind::Pcm { channels, downmix_stereo, .. } | AudioKind::Decoded { channels, downmix_stereo, .. } => {
                if downmix_stereo || channels <= 2 { 2 } else { channels.min(8) }
            }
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
            AudioKind::Dts { sample_rate } | AudioKind::DtsHd { sample_rate, .. } => 512 * 1_000_000 / sample_rate as u64,
            // one access unit of 40 samples
            AudioKind::TrueHd { sample_rate } => 40 * 1_000_000 / sample_rate as u64,
            AudioKind::Pcm { sample_rate, .. } => 256 * 1_000_000 / sample_rate.max(1) as u64,
            AudioKind::Decoded { sample_rate, .. } => 1024 * 1_000_000 / sample_rate.max(1) as u64,
        }
    }
}

/// Sound that is queued before it starts.
const PREROLL_US: u64 = 190_000;
/// Silence is written in pieces of this length, so that a pause or a stop does not wait for the end of a long one.
const SILENCE_US: u64 = 10_000;
/// A hole in the timestamps longer than this is filled with silence.
const GAP_US: i64 = 40_000;

/// Where the bytes of the bursts go.
pub trait Sink: Send {
    /// Writes the bytes (16-bit little-endian stereo samples), waiting while the card's buffer is full.
    fn write(&mut self, bytes: &[u8]) -> Result<()>;
    /// Frames the card takes before a write waits.
    fn buffer_frames(&self) -> u64;
    /// Plays what was written from now on.
    fn start(&mut self);
    /// Frames written to the card that have not been played yet, `None` while it does not play.
    fn delay_frames(&mut self) -> Option<i64>;
    /// Waits until everything written has been played.
    fn drain(&mut self);
    /// Throws away what is buffered and stops.
    fn drop_buffered(&mut self);
}

type SinkFactory = Box<dyn FnOnce(AudioKind) -> Result<Box<dyn Sink>> + Send>;

enum Message {
    Packet(AudioPacket),
    Seek(u64),
    Resume(u64),
    Begin(Start, Sender<Option<Position>>),
    /// The pictures started without the sound: it joins them at this position as soon as it can.
    Join(Position),
    Pause,
    /// Plays what is queued, then ends.
    Finish,
    Stop,
}

/// The sound of `target_us` comes out `lead_us` after the start or later.
#[derive(Clone, Copy)]
struct Start {
    target_us: i64,
    lead_us: i64,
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
    /// The latest measured position of the card, until it is taken.
    position: Arc<Mutex<Option<Position>>>,
    thread: Option<JoinHandle<()>>,
}

/// Sound kept for a replay after a pause.
const HISTORY_US: u64 = 1_500_000;

impl AudioOut {
    /// Starts the thread; the sound card is opened by `open` inside it.
    pub fn start(kind: AudioKind, open: SinkFactory) -> AudioOut {
        AudioOut::start_with_extra(kind, Vec::new(), open)
    }

    /// Starts the thread with optional codec-specific configuration bytes for software decoders.
    pub fn start_with_extra(kind: AudioKind, extra_data: Vec<u8>, open: SinkFactory) -> AudioOut {
        let (tx, rx) = channel();
        let position = Arc::new(Mutex::new(None));
        let published = position.clone();
        let thread = std::thread::spawn(move || run(kind, extra_data, open, rx, published));
        AudioOut { tx, delay_ms: 0, position, thread: Some(thread) }
    }

    /// The real thing: HDMI audio output to the sound card of the box.
    pub fn start_alsa(kind: AudioKind) -> AudioOut {
        AudioOut::start_alsa_with_extra(kind, Vec::new())
    }

    /// HDMI audio output with codec-specific configuration bytes for software decoders.
    pub fn start_alsa_with_extra(kind: AudioKind, extra_data: Vec<u8>) -> AudioOut {
        AudioOut::start_with_extra(kind, extra_data, Box::new(|kind| Ok(Box::new(Alsa::open(kind)?) as Box<dyn Sink>)))
    }

    /// How much later than it leaves the card this format is heard, against the delay of the display, in milliseconds.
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

    /// Starts again at another position: everything queued and played before is forgotten, the packets from
    /// `from_us` on follow.
    pub fn seek(&self, from_us: u64) {
        let _ = self.tx.send(Message::Seek(from_us));
    }

    /// Continues after a pause: what was played after `from_us` is queued again, ahead of what is queued already.
    pub fn resume(&self, from_us: u64) {
        let _ = self.tx.send(Message::Resume(from_us));
    }

    /// Starts the sound so that `target_us` leaves the card `lead` from now or a little later, with silence before it
    /// as needed. Returns the position of the card; `None` when there is no sound card or nothing to play yet.
    pub fn begin(&self, target_us: u64, lead: Duration) -> Option<Position> {
        let (reply, answer) = channel();
        self.tx.send(Message::Begin(Start { target_us: target_us as i64, lead_us: lead.as_micros() as i64 }, reply)).ok()?;
        // the thread answers when the pre-roll is queued; the picture does not wait longer than this for it
        answer.recv_timeout(Duration::from_millis(700)).ok().flatten()
    }

    /// After a `begin` without an answer: the pictures run as if the sound were at `position`, and the sound joins
    /// them there once it is queued.
    pub fn join(&self, position: Position) {
        let _ = self.tx.send(Message::Join(position));
    }

    /// The position of the card measured since the last call.
    pub fn position(&self) -> Option<Position> {
        self.position.lock().unwrap().take()
    }

    /// Stops the sound at once (pause) and keeps what was played last; `resume` and `begin` start it again.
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
    /// Timestamp of the first packet in the burst being collected.
    eac3_pts: Option<u64>,
    truehd: TruehdPacker,
    sw_decoder: Option<SwAudioDecoder>,
    drc: NightModeDrc,
    /// Bursts waiting for their turn.
    queue: VecDeque<Burst>,
    /// The latest bursts that were written.
    history: VecDeque<Burst>,
    from_us: u64,
    playing: bool,
    /// Silence to write before the next burst.
    silence_us: u64,
    /// The position in the film where everything written so far ends.
    end_us: i64,
    /// A begin that waits for the pre-roll to be queued.
    pending_begin: Option<(Start, Sender<Option<Position>>)>,
    pending_join: Option<Position>,
    published: Arc<Mutex<Option<Position>>>,
    /// LUMON_AUDIO_DEBUG: a line about every 64th piece written.
    debug: bool,
    steps: u64,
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
            AudioKind::Eac3 { .. } => {
                let first = *self.eac3_pts.get_or_insert(packet.pts_us);
                let burst = self.eac3.push(&packet.data);
                if burst.is_some() {
                    self.eac3_pts = None;
                }
                burst.map(|b| self.burst(first, b)).into_iter().collect()
            }
            AudioKind::Dts { .. } => pack_dts(&packet.data).map(|b| self.burst(packet.pts_us, b)).into_iter().collect(),
            AudioKind::DtsHd { .. } => pack_dtshd(&packet.data).map(|b| self.burst(packet.pts_us, b)).into_iter().collect(),
            AudioKind::TrueHd { .. } => self.truehd.push(packet.pts_us, &packet.data).into_iter().map(|(pts, b)| self.burst(pts, b)).collect(),
            AudioKind::Pcm { channels, format, downmix_stereo, night_mode, .. } => {
                let mut samples = decode_pcm_to_f32(&packet.data, format);
                let out_ch = if downmix_stereo || channels <= 2 {
                    samples = downmix_to_stereo(&samples, channels as usize);
                    2
                } else {
                    channels as usize
                };
                if night_mode {
                    self.drc.process_in_place(&mut samples, out_ch);
                }
                let bytes = f32_to_s16_le(&samples);
                if bytes.is_empty() { Vec::new() } else { vec![self.burst(packet.pts_us, bytes)] }
            }
            AudioKind::Decoded { downmix_stereo, night_mode, .. } => {
                let Some(dec) = self.sw_decoder.as_mut() else {
                    return Vec::new();
                };
                let (mut samples, ch) = dec.decode_packet(&packet.data);
                if samples.is_empty() {
                    return Vec::new();
                }
                let link_ch = self.kind.link_channels() as usize;
                let out_ch = if downmix_stereo || link_ch == 2 {
                    samples = downmix_to_stereo(&samples, ch);
                    2
                } else {
                    ch
                };
                if night_mode {
                    self.drc.process_in_place(&mut samples, out_ch);
                }
                let bytes = f32_to_s16_le(&samples);
                if bytes.is_empty() { Vec::new() } else { vec![self.burst(packet.pts_us, bytes)] }
            }
        }
    }

    /// Writes to the card; a failing card ends the playing state (the thread goes on and keeps taking packets).
    fn write(&mut self, bytes: &[u8]) {
        if !self.sink.as_mut().is_some_and(|sink| sink.write(bytes).is_ok()) {
            self.playing = false;
        }
    }

    fn has_work(&self) -> bool {
        self.silence_us > 0 || !self.queue.is_empty()
    }

    /// Writes the next piece, silence or a burst, and publishes the position of the card. Returns the duration of the
    /// piece, `None` when nothing is queued.
    fn step(&mut self) -> Option<u64> {
        if self.silence_us == 0 {
            let next = self.queue.front()?;
            let gap = next.pts_us as i64 - self.end_us;
            if gap > GAP_US {
                self.silence_us = gap as u64;
            }
        }
        let duration_us = if self.silence_us > 0 {
            let piece = self.silence_us.min(SILENCE_US);
            let frames = (piece * self.kind.link_rate() as u64 / 1_000_000) as usize;
            self.write(&vec![0; frames * self.kind.frame_bytes()]);
            self.silence_us -= piece;
            self.end_us += piece as i64;
            piece
        } else {
            let burst = self.queue.pop_front()?;
            self.write(&burst.bytes);
            self.end_us = (burst.pts_us + burst.duration_us) as i64;
            let duration = burst.duration_us;
            self.history.push_back(burst);
            while self.history.front().is_some_and(|b| b.pts_us as i64 + (HISTORY_US as i64) < self.end_us) {
                self.history.pop_front();
            }
            duration
        };
        let position = self.position();
        if self.debug {
            self.steps += 1;
            if self.steps % 64 == 0 {
                let delay = self.sink.as_mut().and_then(|s| s.delay_frames());
                eprintln!("audio-debug: step {} end {} us, piece {} us, queue {}, silence {} us, delay {:?} frames, measured {:?}", self.steps, self.end_us, duration_us, self.queue.len(), self.silence_us, delay, position.map(|p| p.media_us));
            }
        }
        *self.published.lock().unwrap() = position;
        Some(duration_us)
    }

    /// What the card plays now: the end of what was written less what it has not played.
    fn position(&mut self) -> Option<Position> {
        let frames = self.sink.as_mut()?.delay_frames()?.max(0);
        Some(Position { at: Instant::now(), media_us: self.end_us - frames * 1_000_000 / self.kind.link_rate() as i64 })
    }

    /// Stops the sound and keeps the history and the queue.
    fn pause(&mut self) {
        self.pending_begin = None;
        self.pending_join = None;
        if let Some(sink) = self.sink.as_mut() {
            sink.drop_buffered();
        }
        self.playing = false;
        self.silence_us = 0;
        *self.published.lock().unwrap() = None;
    }

    fn seek(&mut self, from_us: u64) {
        self.pause();
        // the file is read again from the new position: nothing of the old one may stay in line
        self.queue.clear();
        self.history.clear();
        self.eac3.reset();
        self.eac3_pts = None;
        self.truehd.reset();
        if let Some(dec) = self.sw_decoder.as_mut() {
            dec.reset();
        }
        self.from_us = from_us;
    }

    fn resume(&mut self, from_us: u64) {
        self.pause();
        while let Some(burst) = self.history.pop_back() {
            self.queue.push_front(burst);
        }
        self.queue.retain(|b| b.pts_us + b.duration_us > from_us);
        self.from_us = from_us;
    }

    fn is_prerolled(&self) -> bool {
        self.queue.iter().map(|b| b.duration_us).sum::<u64>() >= PREROLL_US
    }

    /// Starts the card: silence so that the target is heard late enough, then the queue.
    fn begin(&mut self, start: Start) -> Option<Position> {
        let buffer_us = {
            let sink = self.sink.as_ref()?;
            sink.buffer_frames() * 1_000_000 / self.kind.link_rate() as u64
        };
        let first_us = self.queue.front()?.pts_us as i64;
        self.silence_us = (start.lead_us + first_us - start.target_us).max(0) as u64;
        self.end_us = first_us - self.silence_us as i64;
        self.playing = true;
        // half of the buffer is written before the card starts, the thread writes the rest while it plays
        let mut written = 0;
        while written < buffer_us / 2 && self.playing {
            match self.step() {
                Some(us) => written += us,
                None => break,
            }
        }
        if !self.playing {
            return None;
        }
        self.sink.as_mut()?.start();
        *self.published.lock().unwrap() = None;
        self.position()
    }

    /// Starts the sound behind pictures that run already: what is over is skipped, what is to come waits in silence.
    fn join(&mut self, pictures: Position) {
        let now = Instant::now();
        let target_us = pictures.media_us + now.saturating_duration_since(pictures.at).as_micros() as i64 - pictures.at.saturating_duration_since(now).as_micros() as i64;
        while self.queue.front().is_some_and(|b| (b.pts_us as i64) < target_us) {
            self.queue.pop_front();
        }
        if self.queue.is_empty() {
            // all of it was over: wait for more
            self.pending_join = Some(pictures);
            return;
        }
        self.begin(Start { target_us, lead_us: 0 });
    }

    /// Starts a sound that was waiting for its pre-roll.
    fn start_pending(&mut self) {
        if !self.is_prerolled() {
            return;
        }
        if let Some((start, reply)) = self.pending_begin.take() {
            let position = self.begin(start);
            let _ = reply.send(position);
        } else if let Some(pictures) = self.pending_join.take() {
            self.join(pictures);
        }
    }
}

fn run(kind: AudioKind, extra_data: Vec<u8>, open: SinkFactory, rx: Receiver<Message>, published: Arc<Mutex<Option<Position>>>) {
    let sink = match open(kind) {
        Ok(sink) => Some(sink),
        Err(error) => {
            eprintln!("audio: no sound output: {error}");
            None
        }
    };
    let sw_decoder = match kind {
        AudioKind::Decoded { codec, sample_rate, channels, .. } => match SwAudioDecoder::new(codec, sample_rate, channels, &extra_data) {
            Ok(dec) => Some(dec),
            Err(error) => {
                eprintln!("audio: {error}");
                None
            }
        },
        _ => None,
    };
    let mut state = State {
        kind,
        sink,
        eac3: Eac3Packer::default(),
        eac3_pts: None,
        truehd: TruehdPacker::default(),
        sw_decoder,
        drc: NightModeDrc::new(kind.link_rate()),
        queue: VecDeque::new(),
        history: VecDeque::new(),
        from_us: 0,
        playing: false,
        silence_us: 0,
        end_us: 0,
        pending_begin: None,
        pending_join: None,
        published,
        debug: std::env::var_os("LUMON_AUDIO_DEBUG").is_some(),
        steps: 0,
    };
    loop {
        // while playing, the queued bursts are written between the messages
        let message = if state.playing && state.has_work() {
            match rx.try_recv() {
                Ok(message) => message,
                Err(TryRecvError::Empty) => {
                    state.step();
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
                state.start_pending();
            }
            Message::Seek(from_us) => state.seek(from_us),
            Message::Resume(from_us) => state.resume(from_us),
            Message::Pause => state.pause(),
            Message::Begin(start, reply) => {
                if state.sink.is_none() {
                    let _ = reply.send(None);
                } else {
                    state.pending_begin = Some((start, reply));
                    state.start_pending();
                }
            }
            Message::Join(pictures) => {
                state.pending_begin = None;
                if !state.playing && state.sink.is_some() {
                    state.pending_join = Some(pictures);
                    state.start_pending();
                }
            }
            Message::Finish => {
                while state.playing && state.step().is_some() {}
                if state.playing {
                    if let Some(sink) = state.sink.as_mut() {
                        sink.drain();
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
const SND_PCM_STATE_PREPARED: c_int = 2;
const SND_PCM_STATE_RUNNING: c_int = 3;
/// The buffer of the card in microseconds.
const BUFFER_US: c_uint = 200_000;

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
    let card = std::env::var("LUMON_ALSA_HDMI").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "hdmi:CARD=AMLAUGESOUND,DEV=0".to_string());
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
    get_params: unsafe extern "C" fn(Pcm, *mut c_ulong, *mut c_ulong) -> c_int,
    state: unsafe extern "C" fn(Pcm) -> c_int,
    start: unsafe extern "C" fn(Pcm) -> c_int,
    drain: unsafe extern "C" fn(Pcm) -> c_int,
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
                get_params: symbol!("snd_pcm_get_params"),
                state: symbol!("snd_pcm_state"),
                start: symbol!("snd_pcm_start"),
                drain: symbol!("snd_pcm_drain"),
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

    /// Sets enumerated controls of the card (name and item number), before the sink opens the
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

/// The values of the Amlogic "IEC958 mode codec" controls, which tell the HDMI transmitter what the stream is. The kernel
/// (CoreELEC 5.15, read from the box with `amixer cget`) lists them as: 0 Stereo PCM, 1 DTS RAW Mode, 2 Dolby Digital,
/// 3 DTS, 4 Dolby Digital Plus, 5 DTS-HD, 6 Multi-channel LPCM, 7 Dolby TrueHD, 8 DTS-HD MA, 9 HIGH SR Stereo LPCM,
/// 10 Dolby Digital(Layout B), 11 One Bit Audio. DTS-HD MA and DTS:X are 8: with item 5, the high-resolution variant, a
/// receiver does not accept them. DTS-HD High Resolution is item 5.
fn codec_item(kind: AudioKind) -> u32 {
    match kind {
        AudioKind::Pcm { channels, downmix_stereo, .. } | AudioKind::Decoded { channels, downmix_stereo, .. } => {
            if downmix_stereo || channels <= 2 { 0 } else { 1 }
        }
        AudioKind::Ac3 { .. } => 2,
        AudioKind::Dts { .. } => 3,
        AudioKind::Eac3 { .. } => 4,
        AudioKind::DtsHd { high_res: true, .. } => 5,
        AudioKind::DtsHd { .. } => 8,
        AudioKind::TrueHd { .. } => 7,
    }
}

/// The controls that route the sound to the HDMI transmitter: the source (Spdif_b = 1, Tdm_B = 3) and the format
/// of each source. TrueHD, DTS-HD and multichannel PCM go over TDM-B, the others over SPDIF-B.
fn route_controls(kind: AudioKind) -> Vec<(&'static str, u32)> {
    let codec = codec_item(kind);
    let source = match kind {
        AudioKind::TrueHd { .. } | AudioKind::DtsHd { .. } => 3,
        AudioKind::Pcm { channels, downmix_stereo, .. } | AudioKind::Decoded { channels, downmix_stereo, .. }
            if !downmix_stereo && channels > 2 => 3,
        _ => 1,
    };
    vec![("HDMITX Audio Source Select", source), ("Audio spdif_b format", codec), ("Audio I2S to HDMITX Format", codec), ("Audio spdif format", codec)]
}

pub struct Alsa {
    api: Api,
    pcm: Pcm,
    frame_bytes: usize,
    buffer_frames: u64,
}

// SAFETY: the PCM handle is used by the audio thread only.
unsafe impl Send for Alsa {}

impl Alsa {
    /// Opens the device for `kind`: 16-bit samples, 200 ms of buffer, no resampling.
    pub fn open(kind: AudioKind) -> Result<Alsa> {
        let api = Api::load()?;
        // the card is told what the stream is before the device is opened
        if let Err(error) = api.set_controls("hw:0", &route_controls(kind)) {
            eprintln!("audio: the routing could not be set: {error}");
        }
        let rate = kind.link_rate();
        let device = match kind {
            // the eight-channel link of the card, the device the "surround71" ALSA name leads to
            AudioKind::TrueHd { .. } | AudioKind::DtsHd { .. } => std::env::var("LUMON_ALSA_TDM").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "hw:CARD=AMLAUGESOUND,DEV=3".to_string()),
            AudioKind::Pcm { .. } | AudioKind::Decoded { .. } => std::env::var("LUMON_ALSA_PCM").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "hw:CARD=AMLAUGESOUND,DEV=3".to_string()),
            _ => passthrough_device(rate),
        };
        let name = CString::new(device).map_err(|e| e.to_string())?;
        let mut pcm: Pcm = std::ptr::null_mut();
        let ret = unsafe { (api.open)(&mut pcm, name.as_ptr(), SND_PCM_STREAM_PLAYBACK, 0) };
        if ret < 0 {
            return Err(format!("snd_pcm_open {}: error {ret}", name.to_string_lossy()));
        }
        let ret = unsafe { (api.set_params)(pcm, SND_PCM_FORMAT_S16_LE, SND_PCM_ACCESS_RW_INTERLEAVED, kind.link_channels(), rate, 0, BUFFER_US) };
        if ret < 0 {
            unsafe { (api.close)(pcm) };
            return Err(format!("snd_pcm_set_params {} channels at {rate} Hz: error {ret}", kind.link_channels()));
        }
        let (mut buffer, mut period): (c_ulong, c_ulong) = (0, 0);
        if unsafe { (api.get_params)(pcm, &mut buffer, &mut period) } < 0 || buffer == 0 {
            buffer = rate as c_ulong / 10;
        }
        eprintln!("audio: {} channels at {rate} Hz, buffer of {buffer} frames, period of {period}", kind.link_channels());
        Ok(Alsa { api, pcm, frame_bytes: kind.frame_bytes(), buffer_frames: buffer as u64 })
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

    fn buffer_frames(&self) -> u64 {
        self.buffer_frames
    }

    fn start(&mut self) {
        // a card that started by itself when its buffer was full is left alone
        if unsafe { (self.api.state)(self.pcm) } == SND_PCM_STATE_PREPARED {
            let ret = unsafe { (self.api.start)(self.pcm) };
            if ret < 0 {
                eprintln!("audio: snd_pcm_start: error {ret}");
            }
        }
    }

    fn delay_frames(&mut self) -> Option<i64> {
        // before the start and after an underrun the delay stands still and says nothing about the position
        if unsafe { (self.api.state)(self.pcm) } != SND_PCM_STATE_RUNNING {
            return None;
        }
        let mut delay: c_long = 0;
        (unsafe { (self.api.delay)(self.pcm, &mut delay) } >= 0).then_some(delay as i64)
    }

    fn drain(&mut self) {
        unsafe { (self.api.drain)(self.pcm) };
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
    /// The numbers are the items of the kernel's list of the codec controls on the box (see `codec_item`).
    #[test]
    fn the_codec_controls_name_the_format_the_kernel_lists() {
        assert_eq!(codec_item(AudioKind::Ac3 { sample_rate: 48000 }), 2, "Dolby Digital");
        assert_eq!(codec_item(AudioKind::Dts { sample_rate: 48000 }), 3, "DTS");
        assert_eq!(codec_item(AudioKind::Eac3 { sample_rate: 48000 }), 4, "Dolby Digital Plus");
        assert_eq!(codec_item(AudioKind::TrueHd { sample_rate: 48000 }), 7, "Dolby TrueHD");
        assert_eq!(codec_item(AudioKind::DtsHd { sample_rate: 48000, high_res: false }), 8, "DTS-HD MA, not item 5, the high-resolution DTS-HD");
        assert_eq!(codec_item(AudioKind::DtsHd { sample_rate: 96000, high_res: true }), 5, "DTS-HD High Resolution");
        // DTS-HD and TrueHD are sent over TDM-B (3), the others over SPDIF-B (1)
        let source = |kind| route_controls(kind).iter().find(|(name, _)| *name == "HDMITX Audio Source Select").map(|(_, value)| *value);
        assert_eq!(source(AudioKind::DtsHd { sample_rate: 48000, high_res: false }), Some(3));
        assert_eq!(source(AudioKind::Dts { sample_rate: 48000 }), Some(1));
    }

    use super::*;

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
        running: bool,
        /// Frames of silence written in pieces of their own.
        silence_frames: usize,
    }

    /// The log, the bytes of a frame and the frames of the buffer.
    struct Fake(Arc<Mutex<Log>>, usize, u64);

    impl Sink for Fake {
        fn write(&mut self, bytes: &[u8]) -> Result<()> {
            let mut log = self.0.lock().unwrap();
            log.buffered_frames += (bytes.len() / self.1) as i64;
            if bytes.iter().all(|&b| b == 0) {
                log.silence_frames += bytes.len() / self.1;
                return Ok(());
            }
            log.writes.push(bytes.len());
            log.lengths.push(u16::from_le_bytes([bytes[6], bytes[7]]));
            Ok(())
        }
        fn buffer_frames(&self) -> u64 {
            self.2
        }
        fn start(&mut self) {
            self.0.lock().unwrap().running = true;
        }
        /// The card plays nothing by itself, so the position stays where the sound began.
        fn delay_frames(&mut self) -> Option<i64> {
            let log = self.0.lock().unwrap();
            log.running.then_some(log.buffered_frames)
        }
        fn drain(&mut self) {}
        fn drop_buffered(&mut self) {
            let mut log = self.0.lock().unwrap();
            log.drops += 1;
            log.buffered_frames = 0;
            log.running = false;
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
        (AudioOut::start(kind, Box::new(move |kind| Ok(Box::new(Fake(l, kind.frame_bytes(), kind.link_rate() as u64 / 5)) as Box<dyn Sink>))), log)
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
    fn a_playback_starts_with_the_queued_bursts_reports_the_position_and_plays_the_rest_in_order() {
        let (out, log) = start(AudioKind::Ac3 { sample_rate: 48000 });
        out.seek(0);
        for p in ac3_packets(8) {
            out.push(p);
        }
        let position = out.begin(0, Duration::ZERO).expect("the card plays");
        assert_eq!(position.media_us, 0, "nothing is played yet: the card is at the first burst, whatever it has buffered");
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
        out.seek(320_000); // ten frames in
        for p in ac3_packets(20) {
            out.push(p);
        }
        out.begin(0, Duration::ZERO);
        out.finish();
        assert_eq!(log.lock().unwrap().writes.len(), 10, "frames 10 to 19");
    }

    #[test]
    fn a_pause_drops_the_card_and_the_resume_replays_from_the_position_of_the_picture() {
        let (out, log) = start(AudioKind::Ac3 { sample_rate: 48000 });
        out.seek(0);
        for p in ac3_packets(30) {
            out.push(p);
        }
        out.begin(0, Duration::ZERO);
        wait_for_writes(&log, 30);
        out.pause();
        // the picture stopped at the 10th frame: the 20 bursts from there are written again
        out.resume(10 * 32_000);
        let position = out.begin(10 * 32_000, Duration::ZERO).unwrap();
        assert_eq!(position.media_us, 10 * 32_000);
        out.finish();
        let log = log.lock().unwrap();
        assert_eq!(log.drops, 3, "the seek, the pause and the resume");
        assert_eq!(log.writes.len(), 30 + 20);
    }

    #[test]
    fn a_resume_without_history_for_the_position_starts_from_what_is_queued() {
        let (out, log) = start(AudioKind::Ac3 { sample_rate: 48000 });
        out.seek(0);
        for p in ac3_packets(10) {
            out.push(p);
        }
        out.begin(0, Duration::ZERO);
        wait_for_writes(&log, 10);
        out.pause();
        // a position far beyond what was played: the history is no use, new packets follow
        out.resume(60_000_000);
        for p in ac3_packets(8).into_iter().map(|p| AudioPacket { pts_us: p.pts_us + 60_000_000, data: p.data }) {
            out.push(p);
        }
        out.begin(0, Duration::ZERO);
        out.finish();
        assert_eq!(log.lock().unwrap().writes.len(), 10 + 8);
    }

    #[test]
    fn a_seek_forgets_the_old_audio() {
        let (out, log) = start(AudioKind::Ac3 { sample_rate: 48000 });
        out.seek(0);
        for p in ac3_packets(12) {
            out.push(p);
        }
        out.begin(0, Duration::ZERO);
        wait_for_writes(&log, 12);
        out.seek(60_000_000);
        // an old packet that arrives late is not played
        out.push(AudioPacket { pts_us: 13 * 32_000, data: AC3[..1792].to_vec() });
        for p in ac3_packets(8).into_iter().map(|p| AudioPacket { pts_us: p.pts_us + 60_000_000, data: p.data }) {
            out.push(p);
        }
        out.begin(0, Duration::ZERO);
        out.finish();
        assert_eq!(log.lock().unwrap().writes.len(), 12 + 8);
    }

    #[test]
    fn dolby_digital_plus_bursts_are_four_times_as_long() {
        let (out, log) = start(AudioKind::Eac3 { sample_rate: 48000 });
        out.seek(0);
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
        let position = out.begin(0, Duration::ZERO).unwrap();
        out.finish();
        let log = log.lock().unwrap();
        assert_eq!(log.writes, vec![24576; 8]);
        assert_eq!(position.media_us, 0);
    }

    #[test]
    fn dts_frames_are_played_from_the_same_position() {
        let dts = include_bytes!("../tests/tone.dts");
        let (out, log) = start(AudioKind::Dts { sample_rate: 48000 });
        out.seek(0);
        for (i, frame) in dts.chunks(1024).enumerate() {
            out.push(AudioPacket { pts_us: i as u64 * 10_667, data: frame.to_vec() });
        }
        // the durations are whole microseconds, so their sum is off by some
        assert!(out.begin(0, Duration::ZERO).unwrap().media_us.abs() < 100);
        out.finish();
        let log = log.lock().unwrap();
        assert_eq!(log.writes, vec![2048; 24]);
    }

    #[test]
    fn truehd_access_units_become_mat_bursts_of_eight_channels_at_192_khz() {
        let thd = include_bytes!("../tests/tone.thd");
        let (out, log) = start(AudioKind::TrueHd { sample_rate: 48000 });
        assert_eq!(AudioKind::TrueHd { sample_rate: 48000 }.link_channels(), 8);
        out.seek(0);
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
        // the durations are whole microseconds, so their sum is off by some
        assert!(out.begin(0, Duration::ZERO).unwrap().media_us.abs() < 100);
        out.finish();
        let log = log.lock().unwrap();
        assert_eq!(log.writes, vec![61440; 19]);
    }

    #[test]
    fn a_begin_before_the_pre_roll_is_there_waits_for_the_packets() {
        let (out, log) = start(AudioKind::Ac3 { sample_rate: 48000 });
        out.seek(0);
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
        let position = out.begin(0, Duration::ZERO);
        feeder.join().unwrap();
        assert_eq!(position.map(|p| p.media_us), Some(0), "answered when the pre-roll was queued");
        out.finish();
        assert_eq!(log.lock().unwrap().writes.len(), 8);
    }

    #[test]
    fn without_a_sound_card_nothing_breaks_and_there_is_no_position() {
        let out = AudioOut::start(AudioKind::Ac3 { sample_rate: 48000 }, Box::new(|_| Err("no card".to_string())));
        out.seek(0);
        for p in ac3_packets(8) {
            out.push(p);
        }
        assert_eq!(out.begin(0, Duration::ZERO), None);
        out.join(Position { at: Instant::now(), media_us: 0 });
        out.pause();
        out.finish();
    }

    #[test]
    fn silence_leads_in_so_that_the_target_is_heard_after_the_lead() {
        let (out, log) = start(AudioKind::Ac3 { sample_rate: 48000 });
        // the target is 8 ms into the burst that holds it
        out.seek(40_000);
        for p in ac3_packets(12) {
            out.push(p);
        }
        let position = out.begin(40_000, Duration::from_millis(100)).unwrap();
        assert_eq!(position.media_us, 40_000 - 100_000, "the target is 100 ms away");
        out.finish();
        let log = log.lock().unwrap();
        assert_eq!(log.silence_frames, 92 * 48, "the burst begins 8 ms before the target");
        assert_eq!(log.writes.len(), 11);
    }

    #[test]
    fn a_track_that_starts_later_than_the_picture_waits_in_silence() {
        let (out, log) = start(AudioKind::Ac3 { sample_rate: 48000 });
        out.seek(0);
        for p in ac3_packets(10) {
            out.push(AudioPacket { pts_us: p.pts_us + 500_000, data: p.data });
        }
        assert_eq!(out.begin(0, Duration::from_millis(50)).unwrap().media_us, -50_000);
        out.finish();
        assert_eq!(log.lock().unwrap().silence_frames, 550 * 48);
    }

    #[test]
    fn a_hole_in_the_track_is_filled_with_silence() {
        let (out, log) = start(AudioKind::Ac3 { sample_rate: 48000 });
        out.seek(0);
        for (i, p) in ac3_packets(16).into_iter().enumerate() {
            out.push(AudioPacket { pts_us: p.pts_us + if i < 8 { 0 } else { 300_000 }, data: p.data });
        }
        out.begin(0, Duration::ZERO);
        wait_for_writes(&log, 16);
        let position = (0..200).find_map(|_| out.position().or_else(|| { std::thread::sleep(Duration::from_millis(5)); None }));
        assert_eq!(position.unwrap().media_us, 0, "the fake card never moves: the end less all that was written is the start");
        out.finish();
        assert_eq!(log.lock().unwrap().silence_frames, 300 * 48);
    }

    #[test]
    fn a_seek_to_where_the_sound_is_does_not_play_anything_twice() {
        let (out, log) = start(AudioKind::Ac3 { sample_rate: 48000 });
        out.seek(0);
        for p in ac3_packets(30) {
            out.push(p);
        }
        out.begin(0, Duration::ZERO);
        wait_for_writes(&log, 30);
        // another delay or subtitle: the session seeks to the current position and reads the file from there again
        out.seek(10 * 32_000);
        for p in ac3_packets(30) {
            out.push(p);
        }
        out.begin(10 * 32_000, Duration::ZERO);
        out.finish();
        assert_eq!(log.lock().unwrap().writes.len(), 30 + 20);
    }

    #[test]
    fn a_sound_that_comes_too_late_joins_the_running_pictures() {
        let (out, log) = start(AudioKind::Ac3 { sample_rate: 48000 });
        out.seek(0);
        // the first two seconds of the sound are over when it arrives
        let at = Instant::now();
        out.join(Position { at, media_us: 2_000_000 });
        for p in ac3_packets(150) {
            out.push(p);
        }
        wait_for_writes(&log, 20);
        let position = (0..200).find_map(|_| out.position().or_else(|| { std::thread::sleep(Duration::from_millis(5)); None })).unwrap();
        // the card starts where the pictures were when it started
        let late = position.media_us - 2_000_000;
        assert!((0..2_000_000).contains(&late), "{late}");
        out.finish();
        assert!(log.lock().unwrap().writes.len() <= 150 - 62);
    }

    #[test]
    fn a_burst_of_several_packets_has_the_time_of_the_first() {
        let mut state = State {
            kind: AudioKind::Eac3 { sample_rate: 48000 },
            sink: None,
            eac3: Eac3Packer::default(),
            eac3_pts: None,
            truehd: TruehdPacker::default(),
            sw_decoder: None,
            drc: NightModeDrc::new(48000),
            queue: VecDeque::new(),
            history: VecDeque::new(),
            from_us: 0,
            playing: false,
            silence_us: 0,
            end_us: 0,
            pending_begin: None,
            pending_join: None,
            published: Arc::default(),
            debug: false,
            steps: 0,
        };
        // a frame of two blocks (fscod 48 kHz, block code 1): three packets make a burst
        let mut unit = EAC3[..64].to_vec();
        unit[4] = unit[4] & 0x0F | 0x10;
        let mut push = |pts_us| state.bursts_for(&AudioPacket { pts_us, data: unit.clone() });
        assert!(push(1000).is_empty() && push(11_667).is_empty());
        assert_eq!(push(22_333)[0].pts_us, 1000);
        assert!(push(33_000).is_empty());
    }
}
