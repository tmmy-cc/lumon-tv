//! The refreshes of the display, read from the DRM device.
//!
//! `DRM_IOCTL_WAIT_VBLANK` with a relative count of zero returns the number and the time of the latest refresh
//! without waiting. Any client may ask; the display stays with the process that drives it.

use crate::avsync::Refresh;
use std::fs::OpenOptions;
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

/// `union drm_wait_vblank` on a 64-bit target, in the layout of the reply.
#[repr(C)]
#[derive(Default)]
struct WaitVblank {
    type_: u32,
    sequence: u32,
    /// The signal in a request, the seconds of the refresh (CLOCK_MONOTONIC) in a reply.
    seconds: i64,
    microseconds: i64,
}

const DRM_VBLANK_RELATIVE: u32 = 1;
/// `_IO('d', 0x1f)`
const DRM_IOCTL_DROP_MASTER: u32 = 0x641F;
/// `_IOWR('d', 0x3a, union drm_wait_vblank)`
const DRM_IOCTL_WAIT_VBLANK: u32 = 0xC000_0000 | ((std::mem::size_of::<WaitVblank>() as u32) << 16) | 0x643A;

/// Refreshes after which the period is measured.
const MEASURE: u32 = 48;

pub struct Vblanks {
    file: Option<std::fs::File>,
    /// The latest refresh known, and the period: that of the mode until it is measured.
    refresh: Refresh,
    /// The refresh the measurement of the period starts at.
    first: Option<(u32, Instant)>,
}

/// The refresh rate in the name of a display mode (`2160p24hz`), 60 when there is none.
pub fn mode_rate(mode: &str) -> f64 {
    let digits = mode.trim().trim_end_matches("hz");
    let start = digits.rfind(|c: char| !c.is_ascii_digit()).map_or(0, |i| i + 1);
    digits[start..].parse().ok().filter(|rate| (20.0..=240.0).contains(rate)).unwrap_or(60.0)
}

impl Vblanks {
    /// Reads the refreshes of the display in `mode`. Without the device they are counted from now at the rate of the
    /// mode.
    pub fn open(mode: &str) -> Vblanks {
        let file = OpenOptions::new().read(true).write(true).open("/dev/dri/card0").ok();
        if let Some(file) = &file {
            // the first to open the device drives the display; that is the browser's role
            // SAFETY: the ioctl takes no argument.
            unsafe { libc::ioctl(file.as_raw_fd(), DRM_IOCTL_DROP_MASTER as _) };
        }
        let mut vblanks = Vblanks { file, refresh: Refresh { last: Instant::now(), period: Duration::from_secs_f64(1.0 / mode_rate(mode)) }, first: None };
        if vblanks.query().is_none() {
            eprintln!("player: the refreshes of the display cannot be read, they are estimated");
            vblanks.file = None;
        }
        vblanks
    }

    /// The number and the time of the latest refresh.
    fn query(&self) -> Option<(u32, Instant)> {
        let fd = self.file.as_ref()?.as_raw_fd();
        let mut vblank = WaitVblank { type_: DRM_VBLANK_RELATIVE, ..WaitVblank::default() };
        // SAFETY: the structure has the size and layout the request number states.
        if unsafe { libc::ioctl(fd, DRM_IOCTL_WAIT_VBLANK as _, &mut vblank) } != 0 {
            return None;
        }
        let mut now: libc::timespec = unsafe { std::mem::zeroed() };
        // SAFETY: `now` is a valid timespec to write to.
        if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) } != 0 {
            return None;
        }
        let instant = Instant::now();
        let age_us = (now.tv_sec as i64 - vblank.seconds) * 1_000_000 + now.tv_nsec as i64 / 1000 - vblank.microseconds;
        // a display that is off reports an old refresh
        let age = Duration::from_micros(u64::try_from(age_us).ok().filter(|age| *age < 1_000_000)?);
        Some((vblank.sequence, instant.checked_sub(age)?))
    }

    pub fn now(&mut self) -> Refresh {
        if let Some((number, at)) = self.query() {
            self.refresh.last = at;
            self.measure(number, at);
        }
        self.refresh
    }

    /// Takes the period from the time between two refreshes that are far apart.
    fn measure(&mut self, number: u32, at: Instant) {
        let (first, first_at) = *self.first.get_or_insert((number, at));
        let count = number.wrapping_sub(first);
        if count < MEASURE {
            return;
        }
        let period = at.saturating_duration_since(first_at).as_secs_f64() / count as f64;
        let nominal = self.refresh.period.as_secs_f64();
        if (period / nominal - 1.0).abs() < 0.02 {
            self.refresh.period = Duration::from_secs_f64(period);
        } else {
            // the counter or the mode changed: measure from here
            self.first = Some((number, at));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_request_matches_the_kernel_headers() {
        assert_eq!(std::mem::size_of::<WaitVblank>(), 24);
        assert_eq!(DRM_IOCTL_WAIT_VBLANK, 0xC018_643A);
    }

    #[test]
    fn the_rate_is_the_end_of_the_mode_name() {
        assert_eq!(mode_rate("2160p24hz\n"), 24.0);
        assert_eq!(mode_rate("1080p60hz"), 60.0);
        assert_eq!(mode_rate("smpte25hz"), 25.0);
        assert_eq!(mode_rate(""), 60.0);
        assert_eq!(mode_rate("panel"), 60.0);
    }

    #[test]
    fn the_period_is_measured_and_a_wrong_one_is_refused() {
        let t0 = Instant::now();
        let start = |hz: f64| Vblanks { file: None, refresh: Refresh { last: t0, period: Duration::from_secs_f64(1.0 / hz) }, first: None };
        let mut v = start(24.0);
        v.measure(100, t0);
        v.measure(1100, t0 + Duration::from_secs_f64(1000.0 * 1001.0 / 24000.0));
        assert!((v.refresh.period.as_secs_f64() - 1001.0 / 24000.0).abs() < 1e-7);
        let mut v = start(24.0);
        v.measure(100, t0);
        v.measure(1100, t0 + Duration::from_secs_f64(1000.0 / 60.0));
        assert!((v.refresh.period.as_secs_f64() - 1.0 / 24.0).abs() < 1e-7);
    }
}
