//! Island open/close state machine — port of Coucou's island/fsm.ts
//! (IslandStateMachine.swift), MIT, see THIRD-PARTY-LICENSES.md.
//!
//! Timers are deadlines checked by `tick(now)`, so the UI loop drives them and
//! tests can move time by hand.

use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsmState {
    Hidden,
    /// Compact island.
    Petit,
    /// Open island.
    Home,
    /// The greeting at launch.
    Greeting,
}

#[derive(Debug, Default)]
struct Timers {
    petit_hide: Option<Instant>,
    home_collapse: Option<Instant>,
    greet_collapse: Option<Instant>,
    hover_open: Option<Instant>,
}

#[derive(Debug)]
pub struct IslandFsm {
    pub state: FsmState,
    /// home → petit after the pointer leaves (Settings → auto-close).
    pub home_to_petit: Duration,
    pub petit_to_hidden: Duration,
    pub greet_auto_collapse: Duration,
    pub greet_hover_collapse: Duration,
    /// An alert waiting for an answer stays open, even when the mouse leaves.
    pub pinned: bool,
    /// An agent works: the compact island stays, however long nothing is heard.
    pub busy: bool,
    /// Hovering opens the island all the way instead of peeking.
    pub open_on_hover: bool,
    pub hover_close: Duration,
    pub hover_open_delay: Duration,
    by_hover: bool,
    /// Where a hover-opened island goes back to when the pointer leaves.
    hover_from: FsmState,
    timers: Timers,
    transitions: Vec<(FsmState, FsmState)>,
}

impl Default for IslandFsm {
    fn default() -> Self {
        Self {
            state: FsmState::Hidden,
            home_to_petit: Duration::from_secs(15),
            petit_to_hidden: Duration::from_secs(60),
            greet_auto_collapse: Duration::from_millis(600),
            greet_hover_collapse: Duration::from_secs(10),
            pinned: false,
            busy: false,
            open_on_hover: false,
            hover_close: Duration::from_millis(600),
            hover_open_delay: Duration::from_millis(200),
            by_hover: false,
            hover_from: FsmState::Petit,
            timers: Timers::default(),
            transitions: vec![],
        }
    }
}

impl IslandFsm {
    /// Transitions since the last call, oldest first.
    pub fn take_transitions(&mut self) -> Vec<(FsmState, FsmState)> {
        std::mem::take(&mut self.transitions)
    }

    /// When the open island will fold, while that countdown runs.
    pub fn home_collapse_due(&self) -> Option<Instant> {
        self.timers.home_collapse
    }

    /// The next deadline, so the UI loop knows how long it may sleep.
    pub fn next_deadline(&self) -> Option<Instant> {
        [self.timers.petit_hide, self.timers.home_collapse, self.timers.greet_collapse, self.timers.hover_open]
            .into_iter()
            .flatten()
            .min()
    }

    pub fn set_home_to_petit(&mut self, d: Duration, now: Instant) {
        if d == self.home_to_petit {
            return;
        }
        self.home_to_petit = d;
        if self.state == FsmState::Home && self.timers.home_collapse.is_some() {
            self.schedule_home_collapse(now);
        }
    }

    // ── Inputs ──────────────────────────────────────────────────────────────

    pub fn launch(&mut self) {
        self.cancel_timers();
        self.transition(FsmState::Greeting);
    }

    pub fn mouse_entered(&mut self, now: Instant) {
        match self.state {
            FsmState::Hidden => {
                self.cancel_timers();
                if self.open_on_hover && !self.pinned {
                    // Opens straight down from the notch, without peeking sideways first.
                    self.timers.hover_open = Some(now + self.hover_open_delay);
                } else {
                    self.transition(FsmState::Petit);
                }
            }
            FsmState::Petit => {
                self.timers.petit_hide = None;
                if self.open_on_hover && !self.pinned {
                    self.timers.hover_open = Some(now + self.hover_open_delay);
                }
            }
            FsmState::Home => self.timers.home_collapse = None,
            FsmState::Greeting => self.timers.greet_collapse = Some(now + self.greet_hover_collapse),
        }
    }

    pub fn mouse_left(&mut self, now: Instant) {
        self.timers.hover_open = None;
        match self.state {
            FsmState::Hidden => {}
            FsmState::Petit => self.schedule_petit_hide(now),
            FsmState::Home => self.schedule_home_collapse(now),
            FsmState::Greeting => {
                self.timers.greet_collapse = None;
                self.transition(FsmState::Petit);
            }
        }
    }

    pub fn click(&mut self) {
        self.by_hover = false;
        if self.state != FsmState::Petit {
            return;
        }
        self.cancel_timers();
        self.transition(FsmState::Home);
    }

    /// The greeting animation finished.
    pub fn greet_complete(&mut self, now: Instant) {
        if self.state == FsmState::Greeting && self.timers.greet_collapse.is_none() {
            self.timers.greet_collapse = Some(now + self.greet_auto_collapse);
        }
    }

    /// A work event: show the compact island from hidden.
    pub fn reveal(&mut self, now: Instant) {
        if self.state != FsmState::Hidden {
            return;
        }
        self.cancel_timers();
        self.transition(FsmState::Petit);
        self.schedule_petit_hide(now);
    }

    /// A click inside: a hover-opened island now stays like any open island.
    pub fn user_interacted(&mut self, now: Instant) {
        if !self.by_hover {
            return;
        }
        self.by_hover = false;
        if self.state == FsmState::Home && self.timers.home_collapse.is_some() {
            self.schedule_home_collapse(now);
        }
    }

    /// Alert or explicit request: open straight away.
    pub fn force_home(&mut self) {
        self.by_hover = false;
        self.cancel_timers();
        self.transition(FsmState::Home);
    }

    pub fn force_petit(&mut self) {
        self.by_hover = false;
        self.cancel_timers();
        self.transition(FsmState::Petit);
    }

    pub fn force_hidden(&mut self) {
        self.by_hover = false;
        self.cancel_timers();
        self.transition(FsmState::Hidden);
    }

    /// Fires every timer that is due.
    pub fn tick(&mut self, now: Instant) {
        let due = |t: Option<Instant>| t.is_some_and(|t| t <= now);
        if due(self.timers.hover_open) {
            self.timers.hover_open = None;
            if matches!(self.state, FsmState::Petit | FsmState::Hidden) && !self.pinned && self.open_on_hover {
                self.cancel_timers();
                self.by_hover = true;
                self.hover_from = self.state;
                self.transition(FsmState::Home);
            }
        }
        if due(self.timers.petit_hide) {
            self.timers.petit_hide = None;
            if self.state == FsmState::Petit && self.busy {
                self.schedule_petit_hide(now);
            } else if self.state == FsmState::Petit && !self.pinned {
                self.transition(FsmState::Hidden);
            }
        }
        if due(self.timers.home_collapse) {
            self.timers.home_collapse = None;
            if self.state == FsmState::Home && !self.pinned {
                // Opened by a hover from the closed notch: folds back up into it.
                let back = if self.by_hover && self.hover_from == FsmState::Hidden && !self.busy { FsmState::Hidden } else { FsmState::Petit };
                self.by_hover = false;
                self.transition(back);
            }
        }
        if due(self.timers.greet_collapse) {
            self.timers.greet_collapse = None;
            if self.state == FsmState::Greeting {
                self.transition(FsmState::Petit);
            }
        }
    }

    // ── Timers ──────────────────────────────────────────────────────────────

    fn schedule_petit_hide(&mut self, now: Instant) {
        // A card folded away while it waits keeps the compact island on screen.
        self.timers.petit_hide = (!self.pinned).then(|| now + self.petit_to_hidden);
    }

    fn schedule_home_collapse(&mut self, now: Instant) {
        if self.pinned {
            self.timers.home_collapse = None;
            return;
        }
        let d = if self.by_hover { self.hover_close } else { self.home_to_petit };
        self.timers.home_collapse = Some(now + d);
    }

    pub fn cancel_timers(&mut self) {
        self.timers = Timers::default();
    }

    fn transition(&mut self, next: FsmState) {
        if next == self.state {
            return;
        }
        self.transitions.push((self.state, next));
        self.state = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(s: f32) -> Duration {
        Duration::from_secs_f32(s)
    }

    #[test]
    fn hover_peeks_click_opens_leaving_folds() {
        let t0 = Instant::now();
        let mut f = IslandFsm { open_on_hover: false, ..Default::default() };
        f.mouse_entered(t0);
        assert_eq!(f.state, FsmState::Petit);
        f.click();
        assert_eq!(f.state, FsmState::Home);
        f.mouse_left(t0);
        f.tick(t0 + secs(14.0));
        assert_eq!(f.state, FsmState::Home);
        f.tick(t0 + secs(15.1));
        assert_eq!(f.state, FsmState::Petit);
        f.mouse_left(t0 + secs(15.1));
        f.tick(t0 + secs(80.0));
        assert_eq!(f.state, FsmState::Hidden);
        assert_eq!(f.take_transitions().len(), 4);
    }

    #[test]
    fn a_pinned_card_never_folds_or_hides() {
        let t0 = Instant::now();
        let mut f = IslandFsm { pinned: true, ..Default::default() };
        f.force_home();
        f.mouse_left(t0);
        f.tick(t0 + secs(500.0));
        assert_eq!(f.state, FsmState::Home);
        f.force_petit();
        f.mouse_left(t0);
        f.tick(t0 + secs(500.0));
        assert_eq!(f.state, FsmState::Petit);
    }

    #[test]
    fn open_on_hover_opens_after_a_rest_and_folds_fast() {
        let t0 = Instant::now();
        let mut f = IslandFsm { open_on_hover: true, ..Default::default() };
        // From the closed notch: no sideways peek, it opens straight down.
        f.mouse_entered(t0);
        assert_eq!(f.state, FsmState::Hidden);
        f.tick(t0 + secs(0.3));
        assert_eq!(f.state, FsmState::Home);
        assert!(f.by_hover);
        f.mouse_left(t0 + secs(1.0));
        f.tick(t0 + secs(1.7));
        assert_eq!(f.state, FsmState::Hidden, "folds back up into the notch");
        // A pointer that only brushes past opens nothing.
        f.mouse_entered(t0 + secs(2.0));
        f.mouse_left(t0 + secs(2.1));
        f.tick(t0 + secs(3.0));
        assert_eq!(f.state, FsmState::Hidden);
        // From the compact island it goes back to compact.
        f.force_petit();
        f.mouse_entered(t0 + secs(4.0));
        f.tick(t0 + secs(4.3));
        assert_eq!(f.state, FsmState::Home);
        f.mouse_left(t0 + secs(5.0));
        f.tick(t0 + secs(5.7));
        assert_eq!(f.state, FsmState::Petit);
    }

    #[test]
    fn reveal_only_from_hidden_and_greeting_ends() {
        let t0 = Instant::now();
        let mut f = IslandFsm::default();
        f.launch();
        f.greet_complete(t0);
        f.tick(t0 + secs(1.0));
        assert_eq!(f.state, FsmState::Petit);
        f.force_hidden();
        f.reveal(t0);
        assert_eq!(f.state, FsmState::Petit);
        f.tick(t0 + secs(61.0));
        assert_eq!(f.state, FsmState::Hidden);
    }
}
