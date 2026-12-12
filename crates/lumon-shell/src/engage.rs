//! When the glass pass runs. The shell composes its own frames only while a panel is visible; with no panel the page
//! buffers go to the display as they are. The state machine here decides, from the panels the page reports and from the
//! results of the glass pass, when to start it, when to stop it and when to try again after a failure.
//!
//! - A panel list that is not empty starts the pass (`Action::Engage`); the caller answers with `engaged` or `failed`.
//! - An empty list stops it after `HOLD`, so that a page that removes one panel and adds another does not switch back and
//!   forth.
//! - A failure stops the pass at once (the page buffers go to the display again) and the next try waits `backoff(n)`;
//!   after `MAX_FAILURES` failures in a row the glass stays off until the shell restarts. A pass that ran for `STABLE`
//!   without a failure clears the count.

use std::time::{Duration, Instant};

pub const HOLD: Duration = Duration::from_millis(500);
pub const STABLE: Duration = Duration::from_secs(10);
pub const MAX_FAILURES: u32 = 3;

/// The wait before the next try after the `failures`-th failure in a row.
pub fn backoff(failures: u32) -> Duration {
    Duration::from_secs(1 << failures.saturating_sub(1).min(6))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    /// Set up the glass pass and answer with `engaged` or `failed`.
    Engage,
    /// Take the glass pass down; the page buffers go to the display as they are.
    Disengage,
    /// Tell the page whether the shell draws the glass.
    Notify { active: bool, reason: Option<String> },
}

#[derive(Debug, PartialEq, Eq)]
enum Phase {
    Off,
    /// `Engage` is out and the answer is not in.
    Starting,
    Active { since: Instant },
    /// The next try is not before `until`.
    Waiting { until: Instant },
    Disabled,
}

#[derive(Debug)]
pub struct Engager {
    phase: Phase,
    failures: u32,
    wanted: bool,
    /// Since when no panel is wanted, while the pass runs.
    unwanted_since: Option<Instant>,
}

impl Default for Engager {
    fn default() -> Engager {
        Engager::new()
    }
}

impl Engager {
    pub fn new() -> Engager {
        Engager { phase: Phase::Off, failures: 0, wanted: false, unwanted_since: None }
    }

    /// Whether the glass pass is up (the shell composes the frames).
    pub fn active(&self) -> bool {
        matches!(self.phase, Phase::Active { .. })
    }

    /// The page reports `count` panels on the display.
    pub fn panels(&mut self, count: usize, now: Instant) -> Vec<Action> {
        self.wanted = count > 0;
        if self.wanted {
            self.unwanted_since = None;
        } else if self.unwanted_since.is_none() {
            self.unwanted_since = Some(now);
        }
        self.tick(now)
    }

    /// Time passes: ends the hold, ends a wait after a failure.
    pub fn tick(&mut self, now: Instant) -> Vec<Action> {
        match self.phase {
            Phase::Off if self.wanted => {
                self.phase = Phase::Starting;
                vec![Action::Engage]
            }
            Phase::Waiting { until } if now >= until => {
                if self.wanted {
                    self.phase = Phase::Starting;
                    vec![Action::Engage]
                } else {
                    self.phase = Phase::Off;
                    vec![]
                }
            }
            Phase::Active { since } => {
                if !self.wanted && self.unwanted_since.is_some_and(|t| now.duration_since(t) >= HOLD) {
                    self.phase = Phase::Off;
                    self.unwanted_since = None;
                    return vec![Action::Disengage, Action::Notify { active: false, reason: None }];
                }
                if self.failures > 0 && now.duration_since(since) >= STABLE {
                    self.failures = 0;
                }
                vec![]
            }
            _ => vec![],
        }
    }

    /// The glass pass is up.
    pub fn engaged(&mut self, now: Instant) -> Vec<Action> {
        if self.phase != Phase::Starting {
            return vec![];
        }
        self.phase = Phase::Active { since: now };
        let mut actions = vec![Action::Notify { active: true, reason: None }];
        if !self.wanted && self.unwanted_since.is_some_and(|t| now.duration_since(t) >= HOLD) {
            actions.extend(self.tick(now));
        }
        actions
    }

    /// Setting the pass up failed, or a frame of it did.
    pub fn failed(&mut self, reason: &str, now: Instant) -> Vec<Action> {
        if !matches!(self.phase, Phase::Starting | Phase::Active { .. }) {
            return vec![];
        }
        self.failures += 1;
        let mut actions = vec![Action::Disengage];
        if self.failures >= MAX_FAILURES {
            self.phase = Phase::Disabled;
            actions.push(Action::Notify { active: false, reason: Some(format!("{reason}; the glass stays off")) });
        } else {
            self.phase = Phase::Waiting { until: now + backoff(self.failures) };
            actions.push(Action::Notify { active: false, reason: Some(reason.to_string()) });
        }
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notify(active: bool, reason: Option<&str>) -> Action {
        Action::Notify { active, reason: reason.map(String::from) }
    }

    #[test]
    fn panels_start_the_pass_and_the_answer_makes_it_active() {
        let t = Instant::now();
        let mut e = Engager::new();
        assert_eq!(e.panels(0, t), vec![]);
        assert_eq!(e.panels(2, t), vec![Action::Engage]);
        assert!(!e.active());
        assert_eq!(e.panels(3, t), vec![]);
        assert_eq!(e.engaged(t), vec![notify(true, None)]);
        assert!(e.active());
        assert_eq!(e.engaged(t), vec![]);
    }

    #[test]
    fn an_empty_list_stops_the_pass_after_the_hold_and_a_new_panel_cancels_it() {
        let t = Instant::now();
        let mut e = Engager::new();
        e.panels(1, t);
        e.engaged(t);
        assert_eq!(e.panels(0, t + Duration::from_secs(1)), vec![]);
        assert_eq!(e.tick(t + Duration::from_millis(1400)), vec![]);
        assert_eq!(e.panels(1, t + Duration::from_millis(1450)), vec![]);
        assert_eq!(e.tick(t + Duration::from_secs(5)), vec![]);
        assert!(e.active());
        assert_eq!(e.panels(0, t + Duration::from_secs(6)), vec![]);
        assert_eq!(e.tick(t + Duration::from_millis(6500)), vec![Action::Disengage, notify(false, None)]);
        assert!(!e.active());
        assert_eq!(e.panels(1, t + Duration::from_secs(7)), vec![Action::Engage]);
    }

    #[test]
    fn a_failure_stops_the_pass_and_the_next_try_waits_for_the_backoff() {
        let t = Instant::now();
        let mut e = Engager::new();
        e.panels(1, t);
        assert_eq!(e.failed("no EGL", t), vec![Action::Disengage, notify(false, Some("no EGL"))]);
        assert_eq!(e.panels(1, t + Duration::from_millis(500)), vec![]);
        assert_eq!(e.tick(t + Duration::from_secs(1)), vec![Action::Engage]);
        assert_eq!(e.failed("no EGL", t + Duration::from_secs(1)), vec![Action::Disengage, notify(false, Some("no EGL"))]);
        assert_eq!(e.tick(t + Duration::from_millis(2900)), vec![]);
        assert_eq!(e.tick(t + Duration::from_secs(3)), vec![Action::Engage]);
    }

    #[test]
    fn three_failures_in_a_row_switch_the_glass_off_for_good() {
        let t = Instant::now();
        let mut e = Engager::new();
        e.panels(1, t);
        e.failed("a", t);
        e.tick(t + Duration::from_secs(1));
        e.failed("b", t + Duration::from_secs(1));
        e.tick(t + Duration::from_secs(3));
        let last = e.failed("c", t + Duration::from_secs(3));
        assert_eq!(last, vec![Action::Disengage, notify(false, Some("c; the glass stays off"))]);
        assert_eq!(e.panels(1, t + Duration::from_secs(600)), vec![]);
        assert_eq!(e.tick(t + Duration::from_secs(900)), vec![]);
        assert!(!e.active());
    }

    #[test]
    fn a_pass_that_ran_long_enough_clears_the_failures() {
        let t = Instant::now();
        let mut e = Engager::new();
        e.panels(1, t);
        e.failed("a", t);
        e.tick(t + Duration::from_secs(1));
        e.engaged(t + Duration::from_secs(1));
        e.tick(t + Duration::from_secs(12));
        // two more failures do not reach the limit now
        e.failed("b", t + Duration::from_secs(13));
        e.tick(t + Duration::from_secs(14));
        let actions = e.failed("c", t + Duration::from_secs(14));
        assert_eq!(actions, vec![Action::Disengage, notify(false, Some("c"))]);
    }

    #[test]
    fn a_failure_during_the_wait_without_panels_goes_back_to_off() {
        let t = Instant::now();
        let mut e = Engager::new();
        e.panels(1, t);
        e.failed("a", t);
        e.panels(0, t + Duration::from_millis(100));
        assert_eq!(e.tick(t + Duration::from_secs(2)), vec![]);
        assert_eq!(e.panels(1, t + Duration::from_secs(3)), vec![Action::Engage]);
    }

    #[test]
    fn the_backoff_doubles_up_to_a_minute() {
        let waits: Vec<u64> = (1..9).map(|n| backoff(n).as_secs()).collect();
        assert_eq!(waits, vec![1, 2, 4, 8, 16, 32, 64, 64]);
    }
}
