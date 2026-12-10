//! The timing of the picture against the sound: pure logic, driven by the display loop of `player`.
//!
//! - [`AvClock`] knows which moment of the film leaves the sound card at any time. It is set from the measured
//!   position of the sound card when a playback starts or resumes and follows that position while it plays.
//! - [`Presenter`] chooses the refresh of the display at which a frame is handed to the video layer, so that the
//!   frame is on the HDMI link when its sound is heard.
//!
//! This is the scheme of CoreELEC's Kodi for passed-through sound: the sound is never altered once it is heard and
//! the picture follows it.

use std::time::{Duration, Instant};

/// Refreshes from the release of a frame until it is scanned out: the video layer takes it at the next refresh and
/// shows it one later (`PLANE_PRESENT_VSYNCS` in Kodi's RendererAML.cpp).
const PRESENT_REFRESHES: f64 = 2.0;
/// A cadence that is off by more than this many refreshes is corrected. The part above one half keeps timestamps
/// that fall between two refreshes from alternating between them.
const CADENCE_LIMIT: f64 = 0.65;
/// A frame this many refreshes late is skipped when the next one is due.
const LATE_LIMIT: f64 = 0.8;

/// How long the error between the clock and the sound is averaged.
const WINDOW: Duration = Duration::from_secs(1);
/// The shorter average that confirms a jump before the clock follows it: a long one can span the jump.
const CONFIRM_WINDOW: Duration = Duration::from_millis(100);
/// An error above this is a jump of the sound (an underrun) and is taken over at once.
const JUMP_US: i64 = 40_000;
/// The most the clock moves per window to follow a drift.
const MAX_SLEW_US: i64 = 10_000;

/// The moment of the film that leaves the sound card at `at`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub at: Instant,
    pub media_us: i64,
}

/// `t` moved by `us` microseconds.
pub fn shift(t: Instant, us: i64) -> Instant {
    let d = Duration::from_micros(us.unsigned_abs());
    if us >= 0 { t + d } else { t.checked_sub(d).unwrap_or(t) }
}

/// `a - b` in microseconds.
fn diff_us(a: Instant, b: Instant) -> i64 {
    match a.checked_duration_since(b) {
        Some(d) => d.as_micros() as i64,
        None => -(b.duration_since(a).as_micros() as i64),
    }
}

pub struct AvClock {
    reference: Position,
    /// How much later than the sound card the receiver plays the sound, against the delay of the display.
    receiver_delay_us: i64,
    window: Duration,
    window_start: Option<Instant>,
    sum_us: i64,
    count: i64,
}

impl AvClock {
    pub fn new(reference: Position, receiver_delay_us: i64) -> AvClock {
        AvClock { reference, receiver_delay_us, window: WINDOW, window_start: None, sum_us: 0, count: 0 }
    }

    /// When the picture of `media_us` belongs on the HDMI link.
    pub fn picture_at(&self, media_us: i64) -> Instant {
        shift(self.reference.at, media_us - self.reference.media_us + self.receiver_delay_us)
    }

    /// The position that leaves the sound card at `at`.
    fn media_at(&self, at: Instant) -> i64 {
        self.reference.media_us + diff_us(at, self.reference.at)
    }

    /// Takes a measured position of the sound card. Returns the correction of the clock in microseconds when one was
    /// made: a drift is followed in small moves, a confirmed jump at once.
    pub fn observe(&mut self, measured: Position) -> Option<i64> {
        let start = *self.window_start.get_or_insert(measured.at);
        self.sum_us += measured.media_us - self.media_at(measured.at);
        self.count += 1;
        if diff_us(measured.at, start) < self.window.as_micros() as i64 {
            return None;
        }
        let error = self.sum_us / self.count;
        let confirming = self.window == CONFIRM_WINDOW;
        self.window_start = None;
        self.sum_us = 0;
        self.count = 0;
        self.window = WINDOW;
        let correction = if error.abs() <= JUMP_US {
            (error / 2).clamp(-MAX_SLEW_US, MAX_SLEW_US)
        } else if confirming {
            error
        } else {
            self.window = CONFIRM_WINDOW;
            return None;
        };
        self.reference.media_us += correction;
        (correction != 0).then_some(correction)
    }
}

/// The refreshes of the display: the time of one of them and the time between two.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Refresh {
    pub last: Instant,
    pub period: Duration,
}

impl Refresh {
    fn period_us(&self) -> f64 {
        self.period.as_secs_f64() * 1e6
    }

    /// `t` as a number of refreshes since `last`.
    fn count_to(&self, t: Instant) -> f64 {
        diff_us(t, self.last) as f64 / self.period_us()
    }

    fn nth(&self, n: f64) -> Instant {
        shift(self.last, (n * self.period_us()).round() as i64)
    }

    /// The refresh at or before `t`.
    pub fn before(&self, t: Instant) -> Instant {
        // a hair of tolerance: `t` can be a refresh computed from another reading
        self.nth((self.count_to(t) + 0.01).floor())
    }

    /// The time a first frame needs from the decision to show it until it is on the link, the wait for a refresh
    /// and some room for the thread included.
    pub fn lead(&self) -> Duration {
        self.period.mul_f64(PRESENT_REFRESHES + 1.0) + Duration::from_millis(10)
    }
}

/// Chooses the refresh each frame is released at and keeps an even cadence.
#[derive(Default)]
pub struct Presenter {
    /// The refresh the latest frame was released at and the timestamp of the frame.
    last: Option<(Instant, i64)>,
}

impl Presenter {
    /// The refresh after which the frame `pts_us`, which belongs on the link at `picture_at`, is released.
    pub fn release_at(&self, picture_at: Instant, pts_us: i64, refresh: &Refresh) -> Instant {
        let ideal = refresh.count_to(picture_at) - PRESENT_REFRESHES;
        let Some((edge, last_pts)) = self.last else { return refresh.nth(ideal.round()) };
        let last = refresh.count_to(edge).round();
        let steps = ((pts_us - last_pts) as f64 / refresh.period_us()).round();
        let even = last + steps;
        let chosen = if (even - ideal).abs() <= CADENCE_LIMIT { even } else { ideal.round() };
        // two frames in one refresh: the video layer would show the second only
        refresh.nth(chosen.max(last + 1.0))
    }

    /// Whether a frame that belongs on the link at `picture_at` is so late at the refresh `edge` that it gives way
    /// to its successor.
    pub fn is_late(&self, picture_at: Instant, edge: Instant, refresh: &Refresh) -> bool {
        refresh.count_to(edge) - (refresh.count_to(picture_at) - PRESENT_REFRESHES) >= LATE_LIMIT
    }

    /// Whether the successor of a late frame, due on the link at `next_picture_at`, can take the refresh `edge`.
    pub fn is_due(&self, next_picture_at: Instant, edge: Instant, refresh: &Refresh) -> bool {
        refresh.count_to(next_picture_at) - PRESENT_REFRESHES <= refresh.count_to(edge) + 1.0 - LATE_LIMIT
    }

    pub fn released(&mut self, edge: Instant, pts_us: i64) {
        self.last = Some((edge, pts_us));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: i64 = 1000;

    fn refresh(start: Instant, hz: f64) -> Refresh {
        Refresh { last: start, period: Duration::from_secs_f64(1.0 / hz) }
    }

    /// A base far enough from the start of the machine that times before it exist.
    fn base() -> Instant {
        Instant::now() + Duration::from_secs(10)
    }

    /// Feeds a position every 32 ms for `ms`, the sound `error_us` ahead of the film position `t`, and returns the sum
    /// of the corrections.
    fn play(clock: &mut AvClock, t0: Instant, from_ms: i64, ms: i64, error_us: impl Fn(i64) -> i64) -> i64 {
        (from_ms..from_ms + ms)
            .step_by(32)
            .filter_map(|t| clock.observe(Position { at: shift(t0, t * MS), media_us: t * MS + error_us(t) }))
            .sum()
    }

    #[test]
    fn a_picture_is_due_when_its_sound_leaves_the_card_plus_the_receiver_delay() {
        let t0 = base();
        let at = |delay| AvClock::new(Position { at: t0, media_us: 5_000_000 }, delay).picture_at(5_100_000);
        assert_eq!(at(0), shift(t0, 100 * MS));
        assert_eq!(at(50 * MS), shift(t0, 150 * MS));
        assert_eq!(at(-300 * MS), shift(t0, -200 * MS));
    }

    #[test]
    fn the_jitter_of_the_measurement_does_not_move_the_clock() {
        let t0 = base();
        let mut clock = AvClock::new(Position { at: t0, media_us: 0 }, 0);
        let moved = play(&mut clock, t0, 0, 60_000, |t| if (t / 32) % 2 == 0 { 900 } else { -900 });
        assert!(moved.abs() < 200, "{moved}");
    }

    #[test]
    fn a_sound_card_that_runs_fast_is_followed_in_small_moves() {
        let t0 = base();
        let mut clock = AvClock::new(Position { at: t0, media_us: 0 }, 0);
        // 200 ppm: 120 ms in ten minutes
        for t in (0..600_000i64).step_by(32) {
            if let Some(step) = clock.observe(Position { at: shift(t0, t * MS), media_us: t * MS + t / 5 }) {
                assert!(step.abs() <= MAX_SLEW_US);
            }
        }
        let error = clock.media_at(shift(t0, 600_000 * MS)) - (600_000 * MS + 120_000);
        assert!(error.abs() < 1000, "{error} us");
    }

    #[test]
    fn an_underrun_is_followed_at_once_and_exactly() {
        let t0 = base();
        let mut clock = AvClock::new(Position { at: t0, media_us: 0 }, 0);
        // the sound stands still for 250 ms at 3.5 s
        let moved = play(&mut clock, t0, 0, 8_000, |t| if t < 3_500 { 0 } else { -250_000 });
        assert!((moved + 250_000).abs() < 500, "{moved}");
        assert_eq!(play(&mut clock, t0, 8_000, 3_000, |_| -250_000).abs() / 1000, 0, "and stays there");
    }

    #[test]
    fn a_single_wild_measurement_is_no_jump() {
        let t0 = base();
        let mut clock = AvClock::new(Position { at: t0, media_us: 0 }, 0);
        let moved = play(&mut clock, t0, 0, 10_000, |t| if t == 3_200 { -5_000_000 } else { 0 });
        assert!(moved.abs() <= 2 * MAX_SLEW_US, "{moved}");
    }

    #[test]
    fn a_frame_is_released_two_refreshes_before_it_belongs_on_the_link() {
        let t0 = base();
        let r = refresh(t0, 50.0);
        let p = Presenter::default();
        assert_eq!(p.release_at(shift(t0, 100 * MS), 0, &r), shift(t0, 60 * MS));
        assert_eq!(p.release_at(shift(t0, 109 * MS), 0, &r), shift(t0, 60 * MS), "the nearest refresh");
        assert_eq!(p.release_at(shift(t0, 111 * MS), 0, &r), shift(t0, 80 * MS));
    }

    /// Releases `frames` frames and returns the refreshes between them.
    fn cadence(hz: f64, fps: f64, frames: i64, phase_us: i64, jitter: impl Fn(i64) -> i64) -> Vec<i64> {
        let t0 = base();
        let r = refresh(t0, hz);
        let mut p = Presenter::default();
        let edges: Vec<i64> = (0..frames)
            .map(|n| {
                // Matroska timestamps are whole milliseconds
                let pts = (n as f64 * 1000.0 / fps).round() as i64 * MS;
                let edge = p.release_at(shift(t0, 200 * MS + phase_us + pts + jitter(n)), pts, &r);
                p.released(edge, pts);
                r.count_to(edge).round() as i64
            })
            .collect();
        edges.windows(2).map(|w| w[1] - w[0]).collect()
    }

    #[test]
    fn a_film_at_its_own_refresh_rate_shows_each_frame_once_at_every_phase() {
        for phase in (0..42_000).step_by(500) {
            let steps = cadence(24.0, 24.0, 2_000, phase, |n| if n % 2 == 0 { 1500 } else { -1500 });
            // a start at the border between two refreshes may settle once
            assert!(steps.iter().filter(|&&s| s != 1).count() <= 1, "phase {phase}");
        }
    }

    #[test]
    fn a_slow_drift_repeats_one_frame_per_refresh_of_drift() {
        // 23.976 fps on 24.000 Hz: one refresh in 41.7 s; 100 s make two or three
        let steps = cadence(24.0, 24_000.0 / 1001.0, 2_400, 0, |_| 0);
        assert!(steps.iter().all(|&s| s == 1 || s == 2), "{steps:?}");
        assert!((2..=3).contains(&steps.iter().filter(|&&s| s == 2).count()));
    }

    #[test]
    fn a_film_on_sixty_hertz_alternates_between_two_and_three_refreshes() {
        let steps = cadence(60.0, 24.0, 500, 3_000, |_| 0);
        assert!(steps.iter().all(|&s| s == 2 || s == 3));
        assert!(steps.windows(2).all(|w| w[0] + w[1] == 5), "{steps:?}");
    }

    #[test]
    fn no_two_frames_share_a_refresh() {
        let t0 = base();
        let r = refresh(t0, 24.0);
        let mut p = Presenter::default();
        p.released(t0, 0);
        // the next frame should have been out long ago
        assert_eq!(r.count_to(p.release_at(shift(t0, -500 * MS), 41 * MS, &r)).round(), 1.0);
    }

    #[test]
    fn a_frame_gives_way_when_it_is_a_refresh_late_and_its_successor_is_due() {
        let t0 = base();
        let r = refresh(t0, 25.0);
        let p = Presenter::default();
        let on_time = shift(t0, 80 * MS);
        assert!(!p.is_late(on_time, t0, &r));
        assert!(!p.is_late(shift(on_time, -26 * MS), t0, &r), "within the tolerance of the cadence");
        assert!(p.is_late(shift(on_time, -40 * MS), t0, &r));
        assert!(p.is_due(on_time, t0, &r), "the successor belongs to this refresh");
        assert!(!p.is_due(shift(on_time, 40 * MS), t0, &r), "a late frame at a low frame rate is still shown");
    }

    #[test]
    fn the_refresh_before_a_time() {
        let t0 = base();
        let r = refresh(t0, 50.0);
        assert_eq!(r.before(shift(t0, 39 * MS)), shift(t0, 20 * MS));
        assert_eq!(r.before(shift(t0, 40 * MS)), shift(t0, 40 * MS));
        assert_eq!(r.before(shift(t0, -1 * MS)), shift(t0, -20 * MS));
    }
}
