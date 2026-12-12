//! Who may commit to the display. WPE takes one non-blocking commit at a time (a second one while a flip is outstanding is
//! refused, which the shell counts as a refused frame). WebKit never sends a frame before the last one flipped; the glass pass
//! adds commits of its own when a new video picture arrives while the page is still, and those must not meet a page frame.
//!
//! - `can_extra`: no flip is outstanding and no extra commit is running.
//! - While an extra commit runs, a page frame is deferred (`page_frame` returns false) and handed back by `extra_done`.

use std::time::{Duration, Instant};

/// How long the page must have been without a commit before a new video picture gets a commit of its own. While the page
/// commits more often than this, its frames carry the newest picture.
pub const PAGE_IDLE: Duration = Duration::from_millis(22);

/// Whether the last commit is old enough for an extra one.
pub fn page_is_idle(last_commit: Option<Instant>, now: Instant) -> bool {
    last_commit.is_none_or(|t| now.saturating_duration_since(t) >= PAGE_IDLE)
}

#[derive(Debug, Default)]
pub struct Gate {
    in_flight: bool,
    extra: bool,
    deferred: Option<usize>,
}

impl Gate {
    pub fn new() -> Gate {
        Gate::default()
    }

    /// A commit went to the display (a frame of the page, or the extra one after `begin_extra`).
    pub fn committed(&mut self) {
        self.in_flight = true;
    }

    /// The display flipped to the last commit of the page.
    pub fn flipped(&mut self) {
        if !self.extra {
            self.in_flight = false;
        }
    }

    /// No commit is outstanding: the display has flipped to the last one, so the GPU has finished the buffer of the page.
    pub fn idle(&self) -> bool {
        !self.in_flight && !self.extra
    }

    pub fn can_extra(&self) -> bool {
        !self.in_flight && !self.extra && self.deferred.is_none()
    }

    pub fn begin_extra(&mut self) {
        self.extra = true;
        self.in_flight = true;
    }

    pub fn extra_running(&self) -> bool {
        self.extra
    }

    /// A page frame arrives: true when it may be committed now, false when it waits for the extra commit (it is handed back by
    /// `extra_done`).
    pub fn page_frame(&mut self, buffer: usize) -> bool {
        if self.extra {
            self.deferred = Some(buffer);
            return false;
        }
        true
    }

    /// The extra commit flipped; the page frame that arrived meanwhile comes back.
    pub fn extra_done(&mut self) -> Option<usize> {
        self.extra = false;
        self.in_flight = false;
        self.deferred.take()
    }

    /// The commit was refused or the pass went away.
    pub fn reset(&mut self) {
        *self = Gate::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gate_is_idle_between_a_flip_and_the_next_commit() {
        let mut g = Gate::new();
        assert!(g.idle());
        g.committed();
        assert!(!g.idle());
        g.flipped();
        assert!(g.idle());
        g.begin_extra();
        g.flipped();
        assert!(!g.idle());
    }

    #[test]
    fn the_page_is_idle_after_22_ms_without_a_commit() {
        let t = Instant::now();
        assert!(page_is_idle(None, t));
        assert!(!page_is_idle(Some(t), t + Duration::from_millis(16)));
        assert!(page_is_idle(Some(t), t + Duration::from_millis(22)));
    }

    #[test]
    fn an_extra_commit_waits_for_the_flip_of_the_page() {
        let mut g = Gate::new();
        assert!(g.can_extra());
        g.committed();
        assert!(!g.can_extra());
        g.flipped();
        assert!(g.can_extra());
    }

    #[test]
    fn a_page_frame_during_an_extra_commit_is_deferred_and_comes_back_once() {
        let mut g = Gate::new();
        g.begin_extra();
        assert!(g.extra_running() && !g.can_extra());
        g.flipped();
        assert!(!g.can_extra(), "the flip of the extra commit is not the page's");
        assert!(!g.page_frame(7));
        assert!(!g.page_frame(8));
        assert_eq!(g.extra_done(), Some(8));
        assert_eq!(g.extra_done(), None);
        assert!(g.page_frame(9));
        assert!(g.can_extra());
    }

    #[test]
    fn a_deferred_frame_blocks_further_extra_commits_until_it_is_taken() {
        let mut g = Gate::new();
        g.begin_extra();
        g.page_frame(1);
        g.extra = false;
        assert!(!g.can_extra());
    }

    #[test]
    fn a_reset_forgets_everything() {
        let mut g = Gate::new();
        g.begin_extra();
        g.page_frame(1);
        g.reset();
        assert!(g.can_extra() && g.page_frame(2));
    }
}
