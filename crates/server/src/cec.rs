//! HDMI-CEC control over Amlogic's `/dev/aocec` character device.
//!
//! Claims a Playback Device logical address (`4`, `8`, or `11`), answers standard bus queries
//! (`<Give Physical Address>`, `<Give OSD Name>`, `<Give Device Power Status>`, `<Get CEC Version>`),
//! and sends System Audio Control volume commands (`VolumeUp`, `VolumeDown`, `Mute`) to the AVR
//! (logical address `5`) or TV (`0`). Optional One-Touch Play, Standby, and Volume OSD reporting
//! (`<Give Audio Status>` / `<Report Audio Status>`) are controlled via settings.

use crate::settings::Settings;
use std::sync::{mpsc, Arc, RwLock};
use tokio::sync::broadcast;

/// Prefix of a volume status message on the input broadcast channel.
pub const VOLUME_PREFIX: &str = "volume:";

pub const LA_TV: u8 = 0x0;
pub const LA_PLAYBACK_1: u8 = 0x4;
pub const LA_AUDIO_SYSTEM: u8 = 0x5;
pub const LA_PLAYBACK_2: u8 = 0x8;
pub const LA_PLAYBACK_3: u8 = 0xB;
pub const LA_BROADCAST: u8 = 0xF;

const DEV_TYPE_PLAYBACK: u8 = 0x04;
const OSD_NAME: &[u8] = b"Lumon TV";

const OP_IMAGE_VIEW_ON: u8 = 0x04;
const OP_STANDBY: u8 = 0x36;
const OP_USER_CONTROL_PRESSED: u8 = 0x44;
const OP_USER_CONTROL_RELEASED: u8 = 0x45;
const OP_GIVE_OSD_NAME: u8 = 0x46;
const OP_SET_OSD_NAME: u8 = 0x47;
const OP_GIVE_AUDIO_STATUS: u8 = 0x71;
const OP_REPORT_AUDIO_STATUS: u8 = 0x7A;
const OP_ACTIVE_SOURCE: u8 = 0x82;
const OP_GIVE_PHYSICAL_ADDR: u8 = 0x83;
const OP_REPORT_PHYSICAL_ADDR: u8 = 0x84;
const OP_REQUEST_ACTIVE_SOURCE: u8 = 0x85;
const OP_DEVICE_VENDOR_ID: u8 = 0x87;
const OP_GIVE_DEVICE_VENDOR_ID: u8 = 0x8C;
const OP_GIVE_DEVICE_POWER_STATUS: u8 = 0x8F;
const OP_REPORT_POWER_STATUS: u8 = 0x90;
const OP_CEC_VERSION: u8 = 0x9E;
const OP_GET_CEC_VERSION: u8 = 0x9F;

const UI_VOLUME_UP: u8 = 0x41;
const UI_VOLUME_DOWN: u8 = 0x42;
const UI_MUTE: u8 = 0x43;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VolumeKey {
    Up,
    Down,
    Mute,
}

impl VolumeKey {
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "VolumeUp" | "AudioVolumeUp" => Some(Self::Up),
            "VolumeDown" | "AudioVolumeDown" => Some(Self::Down),
            "VolumeMute" | "AudioVolumeMute" => Some(Self::Mute),
            _ => None,
        }
    }

    fn ui_code(self) -> u8 {
        match self {
            Self::Up => UI_VOLUME_UP,
            Self::Down => UI_VOLUME_DOWN,
            Self::Mute => UI_MUTE,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioStatus {
    pub level: u8,
    pub muted: bool,
}

enum Command {
    Volume(VolumeKey),
    OneTouchPlay,
    Standby,
}

/// Cloneable handle to the background HDMI-CEC worker (no-op when `/dev/aocec` is absent).
#[derive(Clone, Default)]
pub struct CecHandle {
    tx: Option<mpsc::Sender<Command>>,
}

impl CecHandle {
    pub fn noop() -> Self {
        Self { tx: None }
    }

    pub fn volume(&self, key: VolumeKey) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command::Volume(key));
        }
    }

    pub fn one_touch_play(&self) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command::OneTouchPlay);
        }
    }

    pub fn standby(&self) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command::Standby);
        }
    }
}

fn header(src: u8, dst: u8) -> u8 {
    ((src & 0xF) << 4) | (dst & 0xF)
}

pub fn build_user_control_pressed(src: u8, dst: u8, key: VolumeKey) -> [u8; 3] {
    [header(src, dst), OP_USER_CONTROL_PRESSED, key.ui_code()]
}

pub fn build_user_control_released(src: u8, dst: u8) -> [u8; 2] {
    [header(src, dst), OP_USER_CONTROL_RELEASED]
}

pub fn build_give_audio_status(src: u8, dst: u8) -> [u8; 2] {
    [header(src, dst), OP_GIVE_AUDIO_STATUS]
}

pub fn build_report_physical_addr(src: u8, phys: u16) -> [u8; 5] {
    [header(src, LA_BROADCAST), OP_REPORT_PHYSICAL_ADDR, (phys >> 8) as u8, (phys & 0xFF) as u8, DEV_TYPE_PLAYBACK]
}

pub fn build_set_osd_name(src: u8, dst: u8) -> Vec<u8> {
    let mut frame = Vec::with_capacity(2 + OSD_NAME.len());
    frame.push(header(src, dst));
    frame.push(OP_SET_OSD_NAME);
    frame.extend_from_slice(OSD_NAME);
    frame
}

pub fn build_image_view_on(src: u8) -> [u8; 2] {
    [header(src, LA_TV), OP_IMAGE_VIEW_ON]
}

pub fn build_active_source(src: u8, phys: u16) -> [u8; 4] {
    [header(src, LA_BROADCAST), OP_ACTIVE_SOURCE, (phys >> 8) as u8, (phys & 0xFF) as u8]
}

pub fn build_standby(src: u8) -> [u8; 2] {
    [header(src, LA_BROADCAST), OP_STANDBY]
}

/// Decodes a `<Report Audio Status>` (`0x7A`) CEC frame into `(level 0..=100, muted)`.
pub fn parse_audio_status(frame: &[u8]) -> Option<AudioStatus> {
    if frame.len() < 3 || frame[1] != OP_REPORT_AUDIO_STATUS {
        return None;
    }
    let raw = frame[2];
    let muted = (raw & 0x80) != 0;
    let level = raw & 0x7F;
    if level > 100 {
        return None;
    }
    Some(AudioStatus { level, muted })
}

pub fn format_volume_event(status: AudioStatus) -> String {
    format!("{VOLUME_PREFIX}{{\"level\":{},\"muted\":{}}}", status.level, status.muted)
}

#[cfg(target_os = "linux")]
pub fn start(input: broadcast::Sender<String>, settings: Arc<RwLock<Settings>>) -> CecHandle {
    let Ok(fd) = open_aocec() else {
        return CecHandle::noop();
    };
    let (tx, rx) = mpsc::channel();
    let handle = CecHandle { tx: Some(tx) };
    let initial_otp = settings.read().unwrap().cec_one_touch_play;
    if initial_otp {
        handle.one_touch_play();
    }
    std::thread::Builder::new()
        .name("lumon-cec".into())
        .spawn(move || run_loop(fd, rx, input, settings))
        .ok();
    handle
}

#[cfg(not(target_os = "linux"))]
pub fn start(_input: broadcast::Sender<String>, _settings: Arc<RwLock<Settings>>) -> CecHandle {
    CecHandle::noop()
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::ffi::CString;
    use std::os::unix::io::RawFd;
    use std::time::{Duration, Instant};

    // Exact Amlogic common_drivers/drivers/media/cec/hdmi_ao_cec.h ioctls.
    const CEC_IOC_GET_PHYSICAL_ADDR: libc::c_ulong = 0x8002_4300;
    const CEC_IOC_SET_OPTION_ENALBE_CEC: libc::c_ulong = 0x4004_4307;
    const CEC_IOC_SET_OPTION_SYS_CTRL: libc::c_ulong = 0x4004_4308;
    const CEC_IOC_ADD_LOGICAL_ADDR: libc::c_ulong = 0x4004_430B;
    const CEC_IOC_CLR_LOGICAL_ADDR: libc::c_ulong = 0x4004_430C;
    const CEC_IOC_SET_DEV_TYPE: libc::c_ulong = 0x4004_430D;

    pub(super) fn open_aocec() -> Result<RawFd, std::io::Error> {
        let path = CString::new("/dev/aocec").unwrap();
        let fd = unsafe { libc::open(path.as_ptr(), libc::O_RDWR | libc::O_NONBLOCK | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(fd)
    }

    fn ioctl_val(fd: RawFd, req: libc::c_ulong, val: libc::c_ulong) {
        unsafe {
            libc::ioctl(fd, req as _, val);
        }
    }

    fn get_physical_addr(fd: RawFd) -> u16 {
        let mut phys: u16 = 0xFFFF;
        let rc = unsafe { libc::ioctl(fd, CEC_IOC_GET_PHYSICAL_ADDR as _, &mut phys as *mut u16) };
        if rc == 0 { phys } else { 0xFFFF }
    }

    fn tx(fd: RawFd, frame: &[u8]) -> bool {
        let written = unsafe { libc::write(fd, frame.as_ptr() as *const libc::c_void, frame.len()) };
        written == frame.len() as isize
    }

    fn poll_addr(fd: RawFd, src: u8, dst: u8) -> bool {
        tx(fd, &[header(src, dst)])
    }

    fn claim_logical_addr(fd: RawFd) -> u8 {
        ioctl_val(fd, CEC_IOC_SET_DEV_TYPE, DEV_TYPE_PLAYBACK as libc::c_ulong);
        ioctl_val(fd, CEC_IOC_SET_OPTION_ENALBE_CEC, 1);
        ioctl_val(fd, CEC_IOC_SET_OPTION_SYS_CTRL, 1);
        ioctl_val(fd, CEC_IOC_CLR_LOGICAL_ADDR, 0);
        for candidate in [LA_PLAYBACK_1, LA_PLAYBACK_2, LA_PLAYBACK_3] {
            if !poll_addr(fd, candidate, candidate) {
                ioctl_val(fd, CEC_IOC_ADD_LOGICAL_ADDR, candidate as libc::c_ulong);
                return candidate;
            }
        }
        ioctl_val(fd, CEC_IOC_ADD_LOGICAL_ADDR, LA_PLAYBACK_1 as libc::c_ulong);
        LA_PLAYBACK_1
    }

    fn announce(fd: RawFd, la: u8, phys: u16) {
        if phys != 0xFFFF && phys != 0x0000 {
            let _ = tx(fd, &build_report_physical_addr(la, phys));
        }
        let _ = tx(fd, &build_set_osd_name(la, LA_TV));
    }

    fn detect_volume_target(fd: RawFd, la: u8) -> u8 {
        if poll_addr(fd, la, LA_AUDIO_SYSTEM) { LA_AUDIO_SYSTEM } else { LA_TV }
    }

    pub(super) fn run_loop(
        fd: RawFd,
        rx: mpsc::Receiver<Command>,
        input: broadcast::Sender<String>,
        settings: Arc<RwLock<Settings>>,
    ) {
        let la = claim_logical_addr(fd);
        let mut phys = get_physical_addr(fd);
        announce(fd, la, phys);
        let mut target = detect_volume_target(fd, la);
        let mut last_target_check = Instant::now();
        eprintln!("cec: /dev/aocec ready (la={la}, phys={phys:#06x}, target={target})");

        let mut pending_audio_query: Option<Instant> = None;
        let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        let mut buf = [0u8; 16];

        loop {
            // Drain pending outgoing commands first for snappy volume response.
            loop {
                match rx.try_recv() {
                    Ok(Command::Volume(key)) => {
                        // While the volume goes to the TV, look for the audio system again: it may have woken up
                        // or had CEC switched on since, and the TV acknowledges the keys either way.
                        let recheck = if target == LA_TV { Duration::from_secs(3) } else { Duration::from_secs(30) };
                        if last_target_check.elapsed() > recheck {
                            target = detect_volume_target(fd, la);
                            last_target_check = Instant::now();
                        }
                        if !tx(fd, &build_user_control_pressed(la, target, key)) {
                            // Re-probe target if the previous one NACKed (e.g. AVR turned off/on).
                            target = detect_volume_target(fd, la);
                            last_target_check = Instant::now();
                            let _ = tx(fd, &build_user_control_pressed(la, target, key));
                        }
                        std::thread::sleep(Duration::from_millis(35));
                        let _ = tx(fd, &build_user_control_released(la, target));
                        if settings.read().unwrap().cec_volume_osd {
                            pending_audio_query = Some(Instant::now() + Duration::from_millis(80));
                        }
                    }
                    Ok(Command::OneTouchPlay) => {
                        phys = get_physical_addr(fd);
                        let _ = tx(fd, &build_image_view_on(la));
                        if phys != 0xFFFF && phys != 0x0000 {
                            std::thread::sleep(Duration::from_millis(50));
                            let _ = tx(fd, &build_active_source(la, phys));
                        }
                    }
                    Ok(Command::Standby) => {
                        let _ = tx(fd, &build_standby(la));
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        unsafe { libc::close(fd) };
                        return;
                    }
                }
            }

            if let Some(at) = pending_audio_query {
                if Instant::now() >= at {
                    pending_audio_query = None;
                    let _ = tx(fd, &build_give_audio_status(la, target));
                }
            }

            pfd.revents = 0;
            let rc = unsafe { libc::poll(&mut pfd, 1, 25) };
            if rc > 0 && (pfd.revents & libc::POLLIN) != 0 {
                let n = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
                if n >= 2 {
                    let frame = &buf[..n as usize];
                    let src = (frame[0] >> 4) & 0xF;
                    let dst = frame[0] & 0xF;
                    let op = frame[1];
                    if dst == la || dst == LA_BROADCAST {
                        match op {
                            OP_GIVE_PHYSICAL_ADDR if dst == la => {
                                phys = get_physical_addr(fd);
                                if phys != 0xFFFF && phys != 0x0000 {
                                    let _ = tx(fd, &build_report_physical_addr(la, phys));
                                }
                            }
                            OP_GIVE_OSD_NAME if dst == la => {
                                let _ = tx(fd, &build_set_osd_name(la, src));
                            }
                            OP_GIVE_DEVICE_POWER_STATUS if dst == la => {
                                let _ = tx(fd, &[header(la, src), OP_REPORT_POWER_STATUS, 0x00]);
                            }
                            OP_GET_CEC_VERSION if dst == la => {
                                let _ = tx(fd, &[header(la, src), OP_CEC_VERSION, 0x05]);
                            }
                            OP_GIVE_DEVICE_VENDOR_ID if dst == la => {
                                let _ = tx(fd, &[header(la, LA_BROADCAST), OP_DEVICE_VENDOR_ID, 0x00, 0x00, 0x00]);
                            }
                            OP_REQUEST_ACTIVE_SOURCE => {
                                phys = get_physical_addr(fd);
                                if phys != 0xFFFF && phys != 0x0000 {
                                    let _ = tx(fd, &build_active_source(la, phys));
                                }
                            }
                            OP_REPORT_AUDIO_STATUS => {
                                if settings.read().unwrap().cec_volume_osd {
                                    if let Some(status) = parse_audio_status(frame) {
                                        let _ = input.send(format_volume_event(status));
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }
}

#[cfg(target_os = "linux")]
use linux::{open_aocec, run_loop};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_key_names_map_to_cec_ui_codes() {
        assert_eq!(VolumeKey::from_key("VolumeUp"), Some(VolumeKey::Up));
        assert_eq!(VolumeKey::from_key("AudioVolumeDown"), Some(VolumeKey::Down));
        assert_eq!(VolumeKey::from_key("VolumeMute"), Some(VolumeKey::Mute));
        assert_eq!(VolumeKey::from_key("Enter"), None);
        assert_eq!(build_user_control_pressed(LA_PLAYBACK_1, LA_AUDIO_SYSTEM, VolumeKey::Up), [0x45, 0x44, 0x41]);
        assert_eq!(build_user_control_pressed(LA_PLAYBACK_1, LA_TV, VolumeKey::Down), [0x40, 0x44, 0x42]);
        assert_eq!(build_user_control_pressed(LA_PLAYBACK_1, LA_AUDIO_SYSTEM, VolumeKey::Mute), [0x45, 0x44, 0x43]);
        assert_eq!(build_user_control_released(LA_PLAYBACK_1, LA_AUDIO_SYSTEM), [0x45, 0x45]);
    }

    #[test]
    fn standard_cec_frames_encode_physical_address_and_osd_name() {
        assert_eq!(build_report_physical_addr(LA_PLAYBACK_1, 0x1200), [0x4F, 0x84, 0x12, 0x00, 0x04]);
        assert_eq!(build_active_source(LA_PLAYBACK_1, 0x1200), [0x4F, 0x82, 0x12, 0x00]);
        assert_eq!(build_image_view_on(LA_PLAYBACK_1), [0x40, 0x04]);
        assert_eq!(build_standby(LA_PLAYBACK_1), [0x4F, 0x36]);
        let osd = build_set_osd_name(LA_PLAYBACK_1, LA_TV);
        assert_eq!(&osd[..2], &[0x40, 0x47]);
        assert_eq!(&osd[2..], b"Lumon TV");
    }

    #[test]
    fn audio_status_parses_volume_and_mute_bit() {
        assert_eq!(parse_audio_status(&[0x54, 0x7A, 42]), Some(AudioStatus { level: 42, muted: false }));
        assert_eq!(parse_audio_status(&[0x54, 0x7A, 0x80 | 35]), Some(AudioStatus { level: 35, muted: true }));
        assert_eq!(parse_audio_status(&[0x54, 0x7A, 0x7F]), None);
        assert_eq!(parse_audio_status(&[0x54, 0x71, 10]), None);
        assert_eq!(format_volume_event(AudioStatus { level: 50, muted: true }), r#"volume:{"level":50,"muted":true}"#);
    }
}
