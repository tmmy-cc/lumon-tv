//! What the shell does with the messages of the page: keeps the panels, drives the engage state machine and says what the
//! caller has to do (set the glass pass up, take it down, run a script in the page). No GL and no WebKit here, so the logic
//! is tested without a display.

use crate::engage::{Action, Engager};
use crate::glass::{self, Message};
use std::time::Instant;

#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    /// Set the glass pass up and report the result with `engage_result`.
    Engage,
    /// Take the glass pass down.
    Disengage,
    /// Run this script in the page.
    Script(String),
}

pub struct Controller {
    engager: Engager,
    message: Option<Message>,
    /// What the page was told last.
    status: (bool, Option<String>),
}

impl Default for Controller {
    fn default() -> Controller {
        Controller::new()
    }
}

impl Controller {
    pub fn new() -> Controller {
        Controller { engager: Engager::new(), message: None, status: (false, None) }
    }

    /// The panels of the page, with the display size they are drawn at.
    pub fn scene(&self) -> Option<&Message> {
        self.message.as_ref().filter(|_| self.engager.active())
    }

    /// A message of the page. It is answered with the state of the glass, also when it is refused.
    pub fn message(&mut self, text: &str, screen: (i32, i32), now: Instant) -> Vec<Effect> {
        let mut effects = Vec::new();
        match glass::parse(text) {
            Ok(message) => {
                let count = glass::to_display(&message, screen).len();
                self.message = Some(message);
                let actions = self.engager.panels(count, now);
                self.apply(actions, &mut effects);
            }
            Err(e) => eprintln!("lumon-shell: glass message refused: {e}"),
        }
        effects.push(self.status_script());
        effects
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
        let actions = self.engager.panels(0, now);
        let mut effects = Vec::new();
        self.apply(actions, &mut effects);
        effects
    }

    fn status_script(&self) -> Effect {
        Effect::Script(glass::status_script(self.status.0, self.status.1.as_deref()))
    }

    fn apply(&mut self, actions: Vec<Action>, effects: &mut Vec<Effect>) {
        for action in actions {
            match action {
                Action::Engage => effects.push(Effect::Engage),
                Action::Disengage => effects.push(Effect::Disengage),
                Action::Notify { active, reason } => {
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
    fn removing_the_panels_takes_the_pass_down_after_the_hold() {
        let t = Instant::now();
        let mut c = Controller::new();
        c.message(ONE, SCREEN, t);
        c.engage_result(Ok(()), t);
        c.message(NONE, SCREEN, t + Duration::from_secs(1));
        let effects = c.tick(t + Duration::from_millis(1600));
        assert_eq!(effects[0], Effect::Disengage);
        assert!(is_script(&effects[1], "active:false,reason:null"));
        assert!(c.scene().is_none());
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
