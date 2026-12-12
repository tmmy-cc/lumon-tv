//! What the shell does with the messages of the page: keeps the panels, drives the engage state machine and says what the
//! caller has to do (set the glass pass up, take it down, run a script in the page). No GL and no WebKit here, so the logic
//! is tested without a display.

use crate::engage::{Action, Engager};
use crate::glass::{self, Incoming, Message};
use std::time::{Duration, Instant};

/// A snapshot that no page frame has served within this time is taken from the last page frame the shell presented.
pub const SNAPSHOT_WAIT: Duration = Duration::from_millis(100);

/// A snapshot that is not taken within this time is given up and the page is told.
pub const SNAPSHOT_GIVE_UP: Duration = Duration::from_millis(1500);

#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    /// Set the glass pass up and report the result with `engage_result`.
    Engage,
    /// Take the glass pass down.
    Disengage,
    /// Run this script in the page.
    Script(String),
}

/// Seconds since the epoch, for the log lines that are compared with captures of the display.
fn now_secs() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

pub struct Controller {
    engager: Engager,
    message: Option<Message>,
    /// What the page was told last.
    status: (bool, Option<String>),
    /// The snapshot the page asked for and when, and the id of the one the shell holds (0: none).
    requested: Option<(u64, Instant)>,
    snapshot: u64,
    /// The page has sent a message: the pass is up and stays up. Frames without a panel still go to the display as they are.
    warm: bool,
}

impl Default for Controller {
    fn default() -> Controller {
        Controller::new()
    }
}

impl Controller {
    pub fn new() -> Controller {
        Controller { engager: Engager::new(), message: None, status: (false, None), requested: None, snapshot: 0, warm: false }
    }

    /// The panels of the page, with the display size they are drawn at.
    pub fn scene(&self) -> Option<&Message> {
        self.message.as_ref().filter(|_| self.engager.active())
    }

    /// A message of the page. It is answered with the state of the glass, also when it is refused.
    pub fn message(&mut self, text: &str, screen: (i32, i32), now: Instant) -> Vec<Effect> {
        let mut effects = Vec::new();
        match glass::parse_incoming(text) {
            Ok(Incoming::Panels(message)) => {
                let count = glass::to_display(&message, screen, now).len();
                let before = self.message.as_ref().map_or(0, |m| glass::to_display(m, screen, now).len());
                if count != before {
                    eprintln!("lumon-shell: glass {} panels at {:.3} (was {before}), first {:?}", count, now_secs(), message.panels.first());
                }
                if message.source != glass::Source::Page && self.requested.is_none() {
                    // a glass that does not show the page lets go of the snapshot
                    self.snapshot = 0;
                }
                self.message = Some(message);
                self.reconsider(count, now, &mut effects);
            }
            Ok(Incoming::Snapshot(id)) => {
                if id == 0 {
                    self.requested = None;
                    self.snapshot = 0;
                } else {
                    self.requested = Some((id, now));
                }
                let count = self.message.as_ref().map_or(0, |m| glass::to_display(m, screen, now).len());
                self.reconsider(count, now, &mut effects);
            }
            Err(e) => eprintln!("lumon-shell: glass message refused: {e}"),
        }
        effects.push(self.status_script());
        effects
    }

    /// The glass is wanted while a panel is visible and while a snapshot is asked for or held.
    fn reconsider(&mut self, panels: usize, now: Instant, effects: &mut Vec<Effect>) {
        // the pass is set up for the first message of the page and stays until the page reloads: setting it up takes the better part of a
        // second, which a dialog or a panel must not wait for
        self.warm = true;
        let wanted = panels + usize::from(self.requested.is_some() || self.snapshot != 0 || self.warm);
        let actions = self.engager.panels(wanted, now);
        self.apply(actions, effects);
    }

    /// Whether the page was told that the shell holds a snapshot.
    pub fn snapshot_ready(&self) -> bool {
        self.snapshot != 0
    }

    /// The id of the snapshot that waits for a page frame.
    pub fn snapshot_wanted(&self) -> Option<u64> {
        self.requested.filter(|_| self.engager.active()).map(|(id, _)| id)
    }

    /// The id of a snapshot that no page frame has served within `SNAPSHOT_WAIT`: it is taken from the last frame presented.
    pub fn snapshot_due(&self, now: Instant) -> Option<u64> {
        self.requested.filter(|(_, since)| self.engager.active() && now.duration_since(*since) >= SNAPSHOT_WAIT).map(|(id, _)| id)
    }

    /// Gives up a snapshot that has waited for `SNAPSHOT_GIVE_UP`; the page is told and keeps its own glass.
    pub fn snapshot_expire(&mut self, now: Instant) -> Vec<Effect> {
        match self.requested {
            Some((_, since)) if now.duration_since(since) >= SNAPSHOT_GIVE_UP => self.snapshot_failed("no page frame to copy"),
            _ => vec![],
        }
    }

    /// The shell holds the snapshot `id` now; the page is told.
    pub fn snapshot_taken(&mut self, id: u64) -> Vec<Effect> {
        if self.requested.map(|(r, _)| r) != Some(id) {
            return vec![];
        }
        self.requested = None;
        self.snapshot = id;
        vec![self.status_script()]
    }

    /// The snapshot could not be taken; the page is told, and keeps its own glass.
    pub fn snapshot_failed(&mut self, reason: &str) -> Vec<Effect> {
        self.requested = None;
        self.snapshot = 0;
        self.status = (self.engager.active(), Some(reason.to_string()));
        vec![self.status_script()]
    }

    /// Time passes (the caller calls this a few times a second while the glass is offered).
    pub fn tick(&mut self, now: Instant) -> Vec<Effect> {
        let mut effects = Vec::new();
        let actions = self.engager.tick(now);
        self.apply(actions, &mut effects);
        effects
    }

    /// The result of an `Effect::Engage`.
    pub fn engage_result(&mut self, result: Result<(), String>, now: Instant) -> Vec<Effect> {
        let actions = match result {
            Ok(()) => self.engager.engaged(now),
            Err(reason) => self.engager.failed(&reason, now),
        };
        let mut effects = Vec::new();
        self.apply(actions, &mut effects);
        effects
    }

    /// A frame of the running glass pass failed.
    pub fn pass_failed(&mut self, reason: &str, now: Instant) -> Vec<Effect> {
        let actions = self.engager.failed(reason, now);
        let mut effects = Vec::new();
        self.apply(actions, &mut effects);
        effects
    }

    /// The page was loaded again (or the view made again): the panels it had are gone.
    pub fn page_reset(&mut self, now: Instant) -> Vec<Effect> {
        self.message = None;
        self.requested = None;
        self.snapshot = 0;
        self.warm = false;
        let actions = self.engager.panels(0, now);
        let mut effects = Vec::new();
        self.apply(actions, &mut effects);
        effects
    }

    fn status_script(&self) -> Effect {
        Effect::Script(glass::status_script(self.status.0, self.status.1.as_deref(), self.snapshot))
    }

    fn apply(&mut self, actions: Vec<Action>, effects: &mut Vec<Effect>) {
        for action in actions {
            match action {
                Action::Engage => effects.push(Effect::Engage),
                Action::Disengage => {
                    // the snapshot lived in the pass
                    self.requested = None;
                    self.snapshot = 0;
                    effects.push(Effect::Disengage);
                }
                Action::Notify { active, reason } => {
                    eprintln!("lumon-shell: glass active={active} reason={reason:?} at {:.3}", now_secs());
                    self.status = (active, reason);
                    effects.push(self.status_script());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const SCREEN: (i32, i32) = (1920, 1080);
    const ONE: &str = r#"{"v":1,"page":{"w":1920,"h":1080},"source":"video","panels":[{"x":100,"y":100,"w":400,"h":200,"r":20}]}"#;
    const NONE: &str = r#"{"v":1,"page":{"w":1920,"h":1080},"panels":[]}"#;

    fn is_script(e: &Effect, part: &str) -> bool {
        matches!(e, Effect::Script(s) if s.contains(part))
    }

    #[test]
    fn a_message_with_a_panel_asks_for_the_pass_and_is_answered_with_the_state() {
        let t = Instant::now();
        let mut c = Controller::new();
        let effects = c.message(ONE, SCREEN, t);
        assert_eq!(effects.len(), 2);
        assert_eq!(effects[0], Effect::Engage);
        assert!(is_script(&effects[1], "active:false"));
        assert!(c.scene().is_none());
        let effects = c.engage_result(Ok(()), t);
        assert_eq!(effects.len(), 1);
        assert!(is_script(&effects[0], "active:true"));
        assert_eq!(c.scene().map(|m| m.panels.len()), Some(1));
    }

    const SNAP: &str = r#"{"v":1,"op":"snapshot","id":5}"#;
    const PAGE: &str = r#"{"v":1,"page":{"w":1920,"h":1080},"source":"page","panels":[{"x":100,"y":100,"w":400,"h":200}]}"#;

    #[test]
    fn a_snapshot_request_starts_the_pass_and_is_answered_once_it_is_taken() {
        let t = Instant::now();
        let mut c = Controller::new();
        let effects = c.message(SNAP, SCREEN, t);
        assert_eq!(effects[0], Effect::Engage);
        assert_eq!(c.snapshot_wanted(), None, "the pass is not up yet");
        c.engage_result(Ok(()), t);
        assert_eq!(c.snapshot_wanted(), Some(5));
        assert_eq!(c.snapshot_due(t + Duration::from_millis(99)), None);
        assert_eq!(c.snapshot_due(t + Duration::from_millis(100)), Some(5));
        let effects = c.snapshot_taken(5);
        assert!(is_script(&effects[0], "snapshot:5"));
        assert_eq!(c.snapshot_wanted(), None);
        assert!(c.snapshot_taken(9).is_empty());
    }

    #[test]
    fn the_pass_stays_up_while_a_snapshot_is_held_and_drops_it_on_request() {
        let t = Instant::now();
        let mut c = Controller::new();
        c.message(SNAP, SCREEN, t);
        c.engage_result(Ok(()), t);
        c.snapshot_taken(5);
        assert_eq!(c.tick(t + Duration::from_secs(5)), vec![]);
        c.message(PAGE, SCREEN, t + Duration::from_secs(6));
        assert_eq!(c.tick(t + Duration::from_secs(9)), vec![]);
        let effects = c.message(r#"{"v":1,"op":"snapshot","id":0}"#, SCREEN, t + Duration::from_secs(10));
        assert!(is_script(effects.last().unwrap(), "snapshot:0"));
        c.message(NONE, SCREEN, t + Duration::from_secs(11));
        // the page has had panels: the pass stays up for the next one
        assert_eq!(c.tick(t + Duration::from_secs(12)), vec![]);
        assert!(c.scene().is_some());
    }

    #[test]
    fn a_glass_that_shows_the_video_lets_go_of_the_snapshot() {
        let t = Instant::now();
        let mut c = Controller::new();
        c.message(SNAP, SCREEN, t);
        c.engage_result(Ok(()), t);
        c.snapshot_taken(5);
        let effects = c.message(ONE, SCREEN, t);
        assert!(is_script(effects.last().unwrap(), "snapshot:0"));
    }

    #[test]
    fn a_snapshot_that_is_not_taken_is_given_up_after_a_second_and_a_half() {
        let t = Instant::now();
        let mut c = Controller::new();
        c.message(SNAP, SCREEN, t);
        c.engage_result(Ok(()), t);
        assert!(c.snapshot_expire(t + Duration::from_millis(1499)).is_empty());
        let effects = c.snapshot_expire(t + SNAPSHOT_GIVE_UP);
        assert!(is_script(&effects[0], "no page frame to copy"));
        assert_eq!(c.snapshot_wanted(), None);
    }

    #[test]
    fn a_failed_snapshot_is_reported_with_the_reason() {
        let t = Instant::now();
        let mut c = Controller::new();
        c.message(SNAP, SCREEN, t);
        c.engage_result(Ok(()), t);
        let effects = c.snapshot_failed("no copy");
        assert!(is_script(&effects[0], "reason:\"no copy\",snapshot:0"));
        assert_eq!(c.snapshot_wanted(), None);
    }

    #[test]
    fn a_refused_message_keeps_the_panels_and_is_still_answered() {
        let t = Instant::now();
        let mut c = Controller::new();
        c.message(ONE, SCREEN, t);
        c.engage_result(Ok(()), t);
        let effects = c.message("{", SCREEN, t);
        assert_eq!(effects.len(), 1);
        assert!(is_script(&effects[0], "active:true"));
        assert_eq!(c.scene().map(|m| m.panels.len()), Some(1));
    }

    #[test]
    fn a_failed_setup_tells_the_page_why_and_the_pass_comes_back_after_the_backoff() {
        let t = Instant::now();
        let mut c = Controller::new();
        c.message(ONE, SCREEN, t);
        let effects = c.engage_result(Err("no EGL".into()), t);
        assert_eq!(effects[0], Effect::Disengage);
        assert!(is_script(&effects[1], "active:false,reason:\"no EGL\""));
        assert_eq!(c.tick(t + Duration::from_millis(900)), vec![]);
        assert_eq!(c.tick(t + Duration::from_secs(1)), vec![Effect::Engage]);
    }

    #[test]
    fn the_pass_stays_up_when_the_panels_go_and_comes_down_with_the_page() {
        let t = Instant::now();
        let mut c = Controller::new();
        c.message(ONE, SCREEN, t);
        c.engage_result(Ok(()), t);
        c.message(NONE, SCREEN, t + Duration::from_secs(1));
        assert_eq!(c.tick(t + Duration::from_secs(60)), vec![]);
        assert!(c.scene().is_some());
        assert_eq!(c.page_reset(t + Duration::from_secs(61)), vec![]);
        let effects = c.tick(t + Duration::from_secs(62));
        assert_eq!(effects[0], Effect::Disengage);
        assert!(is_script(&effects[1], "active:false,reason:null"));
        assert!(c.scene().is_none());
    }

    #[test]
    fn the_first_message_of_the_page_starts_the_pass_whether_it_has_a_panel_or_not() {
        let t = Instant::now();
        let mut c = Controller::new();
        assert!(c.message(NONE, SCREEN, t).contains(&Effect::Engage));
        assert_eq!(c.tick(t + Duration::from_secs(5)), vec![]);
        c.engage_result(Ok(()), t);
        assert_eq!(c.tick(t + Duration::from_secs(60)), vec![]);
        assert!(c.scene().is_some());
    }


    #[test]
    fn a_page_that_reloads_loses_its_panels() {
        let t = Instant::now();
        let mut c = Controller::new();
        c.message(ONE, SCREEN, t);
        c.engage_result(Ok(()), t);
        assert_eq!(c.page_reset(t + Duration::from_secs(1)), vec![]);
        let effects = c.tick(t + Duration::from_secs(2));
        assert_eq!(effects[0], Effect::Disengage);
        assert!(c.scene().is_none());
    }

    #[test]
    fn a_failing_frame_stops_the_pass_at_once() {
        let t = Instant::now();
        let mut c = Controller::new();
        c.message(ONE, SCREEN, t);
        c.engage_result(Ok(()), t);
        let effects = c.pass_failed("eglSwapBuffers failed", t + Duration::from_secs(1));
        assert_eq!(effects[0], Effect::Disengage);
        assert!(is_script(&effects[1], "eglSwapBuffers failed"));
    }
}
