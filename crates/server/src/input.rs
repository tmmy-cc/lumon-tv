//! Game controllers, keyboards and remotes: reads the evdev devices (an 8BitDo in Switch mode shows up as a
//! Nintendo Pro Controller), maps buttons and sticks to the keys the UI knows and publishes them
//! on a broadcast channel, which `/api/input` streams to the browser as server-sent events.
//!
//! The UI is shown by a program that has no input stack of its own, so every device reaches the page this way.
//! Keyboards and remotes (infrared, CEC) give the arrow keys, Enter, Escape and Backspace; a keyboard also types text.

use std::collections::HashSet;
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;

const KEY_ESC: u16 = 1;
const KEY_BACKSPACE: u16 = 14;
const KEY_ENTER: u16 = 28;
const KEY_LEFTSHIFT: u16 = 42;
const KEY_RIGHTSHIFT: u16 = 54;
const KEY_SPACE: u16 = 57;
const KEY_UP: u16 = 103;
const KEY_LEFT: u16 = 105;
const KEY_RIGHT: u16 = 106;
const KEY_DOWN: u16 = 108;
const KEY_MUTE: u16 = 113;
const KEY_VOLUMEDOWN: u16 = 114;
const KEY_VOLUMEUP: u16 = 115;
const KEY_BACK: u16 = 158;
/// The menu and context menu keys of a remote: they open the context menu of an item.
const KEY_MENU: u16 = 139;
const KEY_CONTEXT_MENU: u16 = 438;
const KEY_OK: u16 = 0x160;
const BTN_SOUTH: u16 = 0x130;
const BTN_EAST: u16 = 0x131;
/// The top and left face buttons open the context menu of an item (the key `c`, as in Kodi).
const BTN_NORTH: u16 = 0x133;
const BTN_WEST: u16 = 0x134;
const BTN_SELECT: u16 = 0x13a;
const BTN_START: u16 = 0x13b;
const BTN_DPAD_UP: u16 = 0x220;
const BTN_DPAD_DOWN: u16 = 0x221;
const BTN_DPAD_LEFT: u16 = 0x222;
const BTN_DPAD_RIGHT: u16 = 0x223;
const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_HAT0X: u16 = 0x10;
const ABS_HAT0Y: u16 = 0x11;

/// A stick counts as pushed beyond this share of its travel (a Pro Controller reports about +-32767).
const STICK_THRESHOLD: i32 = 16000;
/// Held directions repeat after this delay, then at this interval.
const REPEAT_DELAY: Duration = Duration::from_millis(420);
const REPEAT_INTERVAL: Duration = Duration::from_millis(110);

/// Which face button confirms. Nintendo layouts have A on the right (`BTN_EAST`), Xbox layouts on the bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Nintendo,
    Xbox,
}

impl Layout {
    pub fn from_name(name: &str) -> Layout {
        if name.eq_ignore_ascii_case("xbox") { Layout::Xbox } else { Layout::Nintendo }
    }

    fn confirm(self) -> u16 {
        match self {
            Layout::Nintendo => BTN_EAST,
            Layout::Xbox => BTN_SOUTH,
        }
    }

    fn back(self) -> u16 {
        match self {
            Layout::Nintendo => BTN_SOUTH,
            Layout::Xbox => BTN_EAST,
        }
    }
}

/// One decoded kernel input event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    pub kind: u16,
    pub code: u16,
    pub value: i32,
}

/// `struct input_event` of a 64-bit kernel: a 16-byte timestamp, then type, code and value.
pub const EVENT_SIZE: usize = 24;

pub fn decode(raw: &[u8; EVENT_SIZE]) -> Event {
    Event {
        kind: u16::from_le_bytes([raw[16], raw[17]]),
        code: u16::from_le_bytes([raw[18], raw[19]]),
        value: i32::from_le_bytes([raw[20], raw[21], raw[22], raw[23]]),
    }
}

/// What a controller event does to the held direction and which keys it presses.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    /// A key that fires once.
    Press(&'static str),
    /// A direction that starts being held (and repeats).
    Hold(&'static str),
    /// The held direction ends.
    Release(&'static str),
}

/// Maps events of one device to actions; the stick and hat axes keep their last direction.
pub struct Mapper {
    layout: Layout,
    /// The device is a keyboard or a remote: its keys are the arrow keys, Enter and the characters.
    keyboard: bool,
    shift: bool,
    x: Option<&'static str>,
    y: Option<&'static str>,
    hat_x: Option<&'static str>,
    hat_y: Option<&'static str>,
}

impl Mapper {
    pub fn new(layout: Layout) -> Mapper {
        Mapper { layout, keyboard: false, shift: false, x: None, y: None, hat_x: None, hat_y: None }
    }

    /// A mapper for a keyboard or a remote.
    pub fn keyboard() -> Mapper {
        Mapper { keyboard: true, ..Mapper::new(Layout::Nintendo) }
    }

    pub fn map(&mut self, event: Event) -> Vec<Action> {
        match event.kind {
            EV_KEY => self.key(event.code, event.value),
            EV_ABS => self.axis(event.code, event.value),
            _ => vec![],
        }
    }

    fn key(&mut self, code: u16, value: i32) -> Vec<Action> {
        if self.keyboard {
            return self.keyboard_key(code, value);
        }
        let direction = match code {
            BTN_DPAD_UP => Some("ArrowUp"),
            BTN_DPAD_DOWN => Some("ArrowDown"),
            BTN_DPAD_LEFT => Some("ArrowLeft"),
            BTN_DPAD_RIGHT => Some("ArrowRight"),
            _ => None,
        };
        if let Some(key) = direction {
            return match value {
                1 => vec![Action::Hold(key)],
                0 => vec![Action::Release(key)],
                _ => vec![],
            };
        }
        if value != 1 {
            return vec![];
        }
        let key = if code == self.layout.confirm() || code == BTN_START {
            "Enter"
        } else if code == BTN_NORTH || code == BTN_WEST {
            "c"
        } else if code == self.layout.back() || code == BTN_SELECT {
            "Escape"
        } else {
            return vec![];
        };
        vec![Action::Press(key)]
    }

    /// The keys of a keyboard or a remote. The kernel repeats a held key itself (value 2), so directions are
    /// plain presses here, and the characters of a US layout type text.
    fn keyboard_key(&mut self, code: u16, value: i32) -> Vec<Action> {
        if code == KEY_LEFTSHIFT || code == KEY_RIGHTSHIFT {
            self.shift = value != 0;
            return vec![];
        }
        if value == 0 {
            return vec![];
        }
        let named = match code {
            KEY_UP => Some("ArrowUp"),
            KEY_DOWN => Some("ArrowDown"),
            KEY_LEFT => Some("ArrowLeft"),
            KEY_RIGHT => Some("ArrowRight"),
            KEY_ENTER | KEY_OK => Some("Enter"),
            KEY_ESC | KEY_BACK => Some("Escape"),
            KEY_BACKSPACE => Some("Backspace"),
            KEY_MENU | KEY_CONTEXT_MENU => Some("c"),
            KEY_SPACE => Some(" "),
            KEY_VOLUMEUP => Some("VolumeUp"),
            KEY_VOLUMEDOWN => Some("VolumeDown"),
            KEY_MUTE if value == 1 => Some("VolumeMute"),
            _ => None,
        };
        if let Some(key) = named {
            return vec![Action::Press(key)];
        }
        match character(code, self.shift) {
            Some(c) if value == 1 || value == 2 => vec![Action::Press(c)],
            _ => vec![],
        }
    }

    fn axis(&mut self, code: u16, value: i32) -> Vec<Action> {
        let (slot, negative, positive, threshold): (&mut Option<&'static str>, &'static str, &'static str, i32) = match code {
            ABS_X => (&mut self.x, "ArrowLeft", "ArrowRight", STICK_THRESHOLD),
            ABS_Y => (&mut self.y, "ArrowUp", "ArrowDown", STICK_THRESHOLD),
            ABS_HAT0X => (&mut self.hat_x, "ArrowLeft", "ArrowRight", 1),
            ABS_HAT0Y => (&mut self.hat_y, "ArrowUp", "ArrowDown", 1),
            _ => return vec![],
        };
        let now = if value <= -threshold {
            Some(negative)
        } else if value >= threshold {
            Some(positive)
        } else {
            None
        };
        if *slot == now {
            return vec![];
        }
        let mut actions = Vec::new();
        if let Some(old) = slot.take() {
            actions.push(Action::Release(old));
        }
        if let Some(new) = now {
            actions.push(Action::Hold(new));
        }
        *slot = now;
        actions
    }
}

/// The direction being held on any device and when it started.
#[derive(Default)]
struct Held {
    key: Option<(&'static str, Instant, Instant)>,
}

fn publish(tx: &broadcast::Sender<String>, key: &str) {
    // nobody listening is fine: the page may not be open yet
    let _ = tx.send(key.to_string());
}

/// Reads events from one device until it ends (an unplugged controller ends the read with an error).
fn read_events(mut source: impl Read, mut mapper: Mapper, tx: &broadcast::Sender<String>, held: &Mutex<Held>) {
    let mut raw = [0u8; EVENT_SIZE];
    while source.read_exact(&mut raw).is_ok() {
        for action in mapper.map(decode(&raw)) {
            match action {
                Action::Press(key) => publish(tx, key),
                Action::Hold(key) => {
                    publish(tx, key);
                    let now = Instant::now();
                    held.lock().unwrap().key = Some((key, now, now));
                }
                Action::Release(key) => {
                    let mut held = held.lock().unwrap();
                    if held.key.is_some_and(|(k, _, _)| k == key) {
                        held.key = None;
                    }
                }
            }
        }
    }
}

/// The character a key types on a US layout.
fn character(code: u16, shift: bool) -> Option<&'static str> {
    const KEYS: &[(u16, &str, &str)] = &[
        (2, "1", "!"), (3, "2", "@"), (4, "3", "#"), (5, "4", "$"), (6, "5", "%"), (7, "6", "^"), (8, "7", "&"), (9, "8", "*"), (10, "9", "("), (11, "0", ")"),
        (12, "-", "_"), (13, "=", "+"), (16, "q", "Q"), (17, "w", "W"), (18, "e", "E"), (19, "r", "R"), (20, "t", "T"), (21, "y", "Y"), (22, "u", "U"),
        (23, "i", "I"), (24, "o", "O"), (25, "p", "P"), (26, "[", "{"), (27, "]", "}"), (30, "a", "A"), (31, "s", "S"), (32, "d", "D"), (33, "f", "F"),
        (34, "g", "G"), (35, "h", "H"), (36, "j", "J"), (37, "k", "K"), (38, "l", "L"), (39, ";", ":"), (40, "'", "\""), (43, "\\", "|"), (44, "z", "Z"),
        (45, "x", "X"), (46, "c", "C"), (47, "v", "V"), (48, "b", "B"), (49, "n", "N"), (50, "m", "M"), (51, ",", "<"), (52, ".", ">"), (53, "/", "?"),
    ];
    KEYS.iter().find(|k| k.0 == code).map(|k| if shift { k.2 } else { k.1 })
}

/// Bit `bit` of a `B: KEY=` line of /proc/bus/input/devices (hex words, the highest word first).
fn key_bit(words: &str, bit: usize) -> bool {
    let list: Vec<&str> = words.split_whitespace().collect();
    let Some(word) = list.len().checked_sub(1 + bit / 64).and_then(|i| list.get(i)) else { return false };
    u64::from_str_radix(word, 16).is_ok_and(|w| w >> (bit % 64) & 1 == 1)
}

/// The event devices of gamepads in the content of /proc/bus/input/devices: those with a south
/// button or a d-pad.
pub fn gamepad_devices(proc_devices: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for block in proc_devices.split("\n\n") {
        let name = block.lines().find_map(|l| l.strip_prefix("N: Name=")).unwrap_or("").trim_matches('"');
        let event = block
            .lines()
            .find_map(|l| l.strip_prefix("H: Handlers="))
            .and_then(|h| h.split_whitespace().find(|w| w.starts_with("event")));
        let keys = block.lines().find_map(|l| l.strip_prefix("B: KEY=")).unwrap_or("");
        if let Some(event) = event {
            if key_bit(keys, BTN_SOUTH as usize) || key_bit(keys, BTN_DPAD_UP as usize) {
                found.push((event.to_string(), name.to_string()));
            }
        }
    }
    found
}

/// The event devices of keyboards and remotes: those with arrow keys and an Enter or OK key.
pub fn keyboard_devices(proc_devices: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for block in proc_devices.split("\n\n") {
        let name = block.lines().find_map(|l| l.strip_prefix("N: Name=")).unwrap_or("").trim_matches('"');
        let event = block.lines().find_map(|l| l.strip_prefix("H: Handlers=")).and_then(|h| h.split_whitespace().find(|w| w.starts_with("event")));
        let keys = block.lines().find_map(|l| l.strip_prefix("B: KEY=")).unwrap_or("");
        if let Some(event) = event {
            let arrows = key_bit(keys, KEY_UP as usize) && key_bit(keys, KEY_DOWN as usize);
            if arrows && (key_bit(keys, KEY_ENTER as usize) || key_bit(keys, KEY_OK as usize)) && !key_bit(keys, BTN_SOUTH as usize) {
                found.push((event.to_string(), name.to_string()));
            }
        }
    }
    found
}

/// Starts the watcher: every two seconds new gamepads are opened and each gets a reader thread,
/// and the held direction repeats from a third thread.
/// `keyboards` is off when the browser reads keyboards itself, which would press each key twice.
pub fn start(tx: broadcast::Sender<String>, layout: Layout, keyboards: bool) {
    let held = Arc::new(Mutex::new(Held::default()));
    {
        let (tx, held) = (tx.clone(), held.clone());
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_millis(15));
            let mut held = held.lock().unwrap();
            if let Some((key, since, last)) = held.key.as_mut() {
                let due = if *last == *since { REPEAT_DELAY } else { REPEAT_INTERVAL };
                if last.elapsed() >= due {
                    publish(&tx, key);
                    *last = Instant::now();
                }
            }
        });
    }
    std::thread::spawn(move || {
        let open: Arc<Mutex<HashSet<String>>> = Arc::default();
        loop {
            let listing = std::fs::read_to_string("/proc/bus/input/devices").unwrap_or_default();
            let devices = gamepad_devices(&listing).into_iter().map(|d| (d, false)).chain(keyboard_devices(&listing).into_iter().filter(|_| keyboards).map(|d| (d, true)));
            for ((event, name), is_keyboard) in devices {
                if !open.lock().unwrap().insert(event.clone()) {
                    continue;
                }
                let Ok(file) = std::fs::File::open(format!("/dev/input/{event}")) else {
                    open.lock().unwrap().remove(&event);
                    continue;
                };
                eprintln!("input: {name} on {event}");
                let (tx, held, open) = (tx.clone(), held.clone(), open.clone());
                std::thread::spawn(move || {
                    let mapper = if is_keyboard { Mapper::keyboard() } else { Mapper::new(layout) };
                    read_events(file, mapper, &tx, &held);
                    held.lock().unwrap().key = None;
                    open.lock().unwrap().remove(&event);
                    eprintln!("input: {event} gone");
                });
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(kind: u16, code: u16, value: i32) -> Event {
        Event { kind, code, value }
    }

    fn raw(kind: u16, code: u16, value: i32) -> [u8; EVENT_SIZE] {
        let mut b = [0u8; EVENT_SIZE];
        b[16..18].copy_from_slice(&kind.to_le_bytes());
        b[18..20].copy_from_slice(&code.to_le_bytes());
        b[20..24].copy_from_slice(&value.to_le_bytes());
        b
    }

    #[test]
    fn events_decode_from_the_kernel_layout() {
        assert_eq!(decode(&raw(1, 0x131, 1)), ev(1, 0x131, 1));
        assert_eq!(decode(&raw(3, 0, -32767)), ev(3, 0, -32767));
    }

    #[test]
    fn the_nintendo_layout_confirms_with_the_right_button_and_goes_back_with_the_bottom_one() {
        let mut m = Mapper::new(Layout::Nintendo);
        assert_eq!(m.map(ev(EV_KEY, BTN_EAST, 1)), vec![Action::Press("Enter")]);
        assert_eq!(m.map(ev(EV_KEY, BTN_SOUTH, 1)), vec![Action::Press("Escape")]);
        assert_eq!(m.map(ev(EV_KEY, BTN_EAST, 0)), vec![]);
        let mut x = Mapper::new(Layout::Xbox);
        assert_eq!(x.map(ev(EV_KEY, BTN_SOUTH, 1)), vec![Action::Press("Enter")]);
        assert_eq!(x.map(ev(EV_KEY, BTN_EAST, 1)), vec![Action::Press("Escape")]);
    }

    #[test]
    fn start_and_select_are_enter_and_escape() {
        let mut m = Mapper::new(Layout::Nintendo);
        assert_eq!(m.map(ev(EV_KEY, BTN_START, 1)), vec![Action::Press("Enter")]);
        assert_eq!(m.map(ev(EV_KEY, BTN_NORTH, 1)), vec![Action::Press("c")]);
        assert_eq!(m.map(ev(EV_KEY, BTN_WEST, 1)), vec![Action::Press("c")]);
        assert_eq!(m.map(ev(EV_KEY, BTN_SELECT, 1)), vec![Action::Press("Escape")]);
    }

    #[test]
    fn the_dpad_holds_and_releases_a_direction() {
        let mut m = Mapper::new(Layout::Nintendo);
        assert_eq!(m.map(ev(EV_KEY, BTN_DPAD_LEFT, 1)), vec![Action::Hold("ArrowLeft")]);
        assert_eq!(m.map(ev(EV_KEY, BTN_DPAD_LEFT, 2)), vec![]);
        assert_eq!(m.map(ev(EV_KEY, BTN_DPAD_LEFT, 0)), vec![Action::Release("ArrowLeft")]);
    }

    #[test]
    fn a_hat_switch_works_like_the_dpad() {
        let mut m = Mapper::new(Layout::Nintendo);
        assert_eq!(m.map(ev(EV_ABS, ABS_HAT0Y, 1)), vec![Action::Hold("ArrowDown")]);
        assert_eq!(m.map(ev(EV_ABS, ABS_HAT0Y, -1)), vec![Action::Release("ArrowDown"), Action::Hold("ArrowUp")]);
        assert_eq!(m.map(ev(EV_ABS, ABS_HAT0Y, 0)), vec![Action::Release("ArrowUp")]);
    }

    #[test]
    fn the_stick_needs_a_real_push_and_does_not_repeat_events_inside_one_direction() {
        let mut m = Mapper::new(Layout::Nintendo);
        assert_eq!(m.map(ev(EV_ABS, ABS_X, 9000)), vec![]);
        assert_eq!(m.map(ev(EV_ABS, ABS_X, 20000)), vec![Action::Hold("ArrowRight")]);
        assert_eq!(m.map(ev(EV_ABS, ABS_X, 30000)), vec![]);
        assert_eq!(m.map(ev(EV_ABS, ABS_X, -200)), vec![Action::Release("ArrowRight")]);
        assert_eq!(m.map(ev(EV_ABS, ABS_Y, -32000)), vec![Action::Hold("ArrowUp")]);
    }

    #[test]
    fn a_stream_of_events_reaches_the_channel_and_a_release_ends_the_hold() {
        let mut bytes = Vec::new();
        for (k, c, v) in [(EV_KEY, BTN_EAST, 1), (EV_KEY, BTN_DPAD_DOWN, 1), (EV_KEY, BTN_DPAD_DOWN, 0), (0, 0, 0)] {
            bytes.extend(raw(k, c, v));
        }
        let (tx, mut rx) = broadcast::channel(16);
        let held = Mutex::new(Held::default());
        read_events(std::io::Cursor::new(bytes), Mapper::new(Layout::Nintendo), &tx, &held);
        assert_eq!(rx.try_recv().unwrap(), "Enter");
        assert_eq!(rx.try_recv().unwrap(), "ArrowDown");
        assert!(rx.try_recv().is_err());
        assert!(held.lock().unwrap().key.is_none());
    }

    #[test]
    fn gamepads_are_found_by_their_buttons_in_the_proc_listing() {
        // a keyboard-like remote (no BTN_SOUTH, no d-pad) and a pad with BTN_SOUTH (bit 304: bit 48 of word 4)
        let remote = "N: Name=\"cec_input\"\nH: Handlers=kbd event0 \nB: EV=3\nB: KEY=10800000 0 1 10000 117840000000 1e168000000000 10008002\n\n";
        let pad = "N: Name=\"Pad\"\nH: Handlers=event7 \nB: KEY=1000000000000 0 0 0 0\n\n";
        assert_eq!(gamepad_devices(remote), vec![]);
        assert_eq!(gamepad_devices(&format!("{remote}{pad}")), vec![("event7".to_string(), "Pad".to_string())]);
    }

    #[test]
    fn the_key_bit_counts_from_the_last_word() {
        assert!(key_bit("1000000000000 0 0 0 0", 304));
        assert!(!key_bit("1000000000000 0 0 0 0", 305));
        assert!(key_bit("1 0", 64));
        assert!(!key_bit("1", 64));
    }

    #[test]
    fn a_keyboard_gives_arrows_enter_escape_and_characters_with_shift() {
        let mut m = Mapper::keyboard();
        let key = |m: &mut Mapper, code: u16, value: i32| m.map(ev(EV_KEY, code, value));
        assert_eq!(key(&mut m, KEY_DOWN, 1), vec![Action::Press("ArrowDown")]);
        assert_eq!(key(&mut m, KEY_DOWN, 2), vec![Action::Press("ArrowDown")], "the kernel's own repeat");
        assert_eq!(key(&mut m, KEY_DOWN, 0), vec![]);
        assert_eq!(key(&mut m, KEY_ENTER, 1), vec![Action::Press("Enter")]);
        assert_eq!(key(&mut m, KEY_OK, 1), vec![Action::Press("Enter")], "the OK key of a remote");
        assert_eq!(key(&mut m, KEY_BACK, 1), vec![Action::Press("Escape")]);
        assert_eq!(key(&mut m, KEY_BACKSPACE, 1), vec![Action::Press("Backspace")]);
        assert_eq!(key(&mut m, 30, 1), vec![Action::Press("a")]);
        key(&mut m, KEY_LEFTSHIFT, 1);
        assert_eq!(key(&mut m, 30, 1), vec![Action::Press("A")]);
        assert_eq!(key(&mut m, 3, 1), vec![Action::Press("@")]);
        key(&mut m, KEY_LEFTSHIFT, 0);
        assert_eq!(key(&mut m, 3, 1), vec![Action::Press("2")]);
        assert_eq!(key(&mut m, KEY_SPACE, 1), vec![Action::Press(" ")]);
        assert_eq!(key(&mut m, 52, 1), vec![Action::Press(".")]);
    }

    #[test]
    fn keyboards_and_remotes_are_found_by_their_arrow_and_enter_keys_and_gamepads_are_not() {
        // KEY bits: 28 (enter), 103 (up), 108 (down); the words are hex, highest first
        let keyboard = "N: Name=\"AT keyboard\"\nH: Handlers=sysrq kbd event3\nB: KEY=100000000000 8000000010000 0\n";
        let words = |bits: &[usize]| {
            let mut w = [0u64; 12];
            for b in bits {
                w[b / 64] |= 1 << (b % 64);
            }
            w.iter().rev().skip_while(|x| **x == 0).map(|x| format!("{x:x}")).collect::<Vec<_>>().join(" ")
        };
        let kbd = format!("N: Name=\"AT keyboard\"\nH: Handlers=sysrq kbd event3\nB: KEY={}\n", words(&[28, 103, 108]));
        let remote = format!("N: Name=\"meson-ir\"\nH: Handlers=kbd event2\nB: KEY={}\n", words(&[103, 108, 0x160]));
        let pad = format!("N: Name=\"Pro Controller\"\nH: Handlers=event6\nB: KEY={}\n", words(&[28, 103, 108, 0x130]));
        let _ = keyboard;
        let listing = format!("{kbd}\n{remote}\n{pad}");
        let found: Vec<String> = keyboard_devices(&listing).into_iter().map(|d| d.0).collect();
        assert_eq!(found, ["event3", "event2"]);
        assert_eq!(gamepad_devices(&listing).into_iter().map(|d| d.0).collect::<Vec<_>>(), ["event6"]);
    }
}
