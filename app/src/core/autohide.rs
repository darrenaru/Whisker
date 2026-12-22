//! Smart auto-hide, ported from whisker-old's "yield to window": while the
//! active window reaches under the folded island (a maximized browser's tab
//! strip), the island stays put until the pointer comes near, then slides up
//! out of the way (its pixels go transparent, so clicks reach the window
//! under it). It comes back once the pointer moves away, or when the pointer
//! rests on the very top edge of the screen for a moment.

use std::time::{Duration, Instant};

/// Away this long after the pointer left before the island comes back.
const RETURN_AFTER: Duration = Duration::from_millis(350);
/// Resting on the top edge this long brings the island back (a peek).
const PEEK_AFTER: Duration = Duration::from_millis(600);
/// A peek ends this long after the pointer leaves the island.
const PEEK_END_AFTER: Duration = Duration::from_millis(400);

#[derive(Debug, Default)]
pub struct AutoHide {
    dodge: bool,
    dodge_leave: Option<Instant>,
    peek: bool,
    edge_dwell: Option<Instant>,
    peek_leave: Option<Instant>,
}

impl AutoHide {
    /// One frame. `active`: smart auto-hide is on, the island is folded and
    /// the active window needs the top. `cursor`: the pointer in window
    /// coordinates. `shown`: the island's (x, width, height) when it shows.
    /// Returns whether the island should be out of the way now.
    pub fn update(&mut self, now: Instant, active: bool, cursor: (f32, f32), shown: (f32, f32, f32)) -> bool {
        if !active {
            *self = Self::default();
            return false;
        }
        let (lx, ly) = cursor;
        let (x, w, h) = shown;
        // Getting in takes coming closer than getting out: no flicker at the border.
        let (pad_x, pad_y) = if self.dodge { (56.0, 64.0) } else { (28.0, 30.0) };
        let approaching = lx >= x - pad_x && lx <= x + w + pad_x && ly >= -4.0 && ly <= h + pad_y;
        if approaching {
            self.dodge = true;
            self.dodge_leave = None;
        } else if self.dodge && now.duration_since(*self.dodge_leave.get_or_insert(now)) >= RETURN_AFTER {
            *self = Self::default();
        }

        if !self.dodge {
            self.peek = false;
            self.edge_dwell = None;
            self.peek_leave = None;
        } else if self.peek {
            let inside = lx >= x - 8.0 && lx <= x + w + 8.0 && ly >= -4.0 && ly <= h + 14.0;
            if inside {
                self.peek_leave = None;
            } else if now.duration_since(*self.peek_leave.get_or_insert(now)) >= PEEK_END_AFTER {
                self.peek = false;
                self.peek_leave = None;
            }
        } else if ly <= 0.5 && lx >= x - 20.0 && lx <= x + w + 20.0 {
            if now.duration_since(*self.edge_dwell.get_or_insert(now)) >= PEEK_AFTER {
                self.peek = true;
                self.edge_dwell = None;
            }
        } else {
            self.edge_dwell = None;
        }
        self.dodge && !self.peek
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHOWN: (f32, f32, f32) = (276.0, 168.0, 38.0);
    const FAR: (f32, f32) = (40.0, 300.0);
    /// Just under the island, where a browser's tabs are.
    const TABS: (f32, f32) = (360.0, 50.0);

    fn ms(t0: Instant, n: u64) -> Instant {
        t0 + Duration::from_millis(n)
    }

    #[test]
    fn stays_while_the_pointer_is_elsewhere() {
        let mut a = AutoHide::default();
        let t0 = Instant::now();
        assert!(!a.update(t0, true, FAR, SHOWN));
    }

    #[test]
    fn steps_aside_when_the_pointer_comes_near_and_returns_after_it_leaves() {
        let mut a = AutoHide::default();
        let t0 = Instant::now();
        assert!(a.update(t0, true, TABS, SHOWN), "near: out of the way");
        // A little further down still counts while it is hidden (no flicker).
        assert!(a.update(ms(t0, 100), true, (360.0, 90.0), SHOWN));
        assert!(a.update(ms(t0, 200), true, FAR, SHOWN), "not back at once");
        assert!(!a.update(ms(t0, 600), true, FAR, SHOWN), "back after the pointer left");
    }

    #[test]
    fn never_hides_when_nothing_needs_the_top() {
        let mut a = AutoHide::default();
        let t0 = Instant::now();
        assert!(a.update(t0, true, TABS, SHOWN));
        assert!(!a.update(ms(t0, 16), false, TABS, SHOWN), "the browser closed: back at once");
        assert!(!a.update(ms(t0, 32), false, TABS, SHOWN));
    }

    #[test]
    fn resting_on_the_top_edge_brings_it_back_until_the_pointer_leaves() {
        let mut a = AutoHide::default();
        let t0 = Instant::now();
        let edge = (360.0, 0.0);
        assert!(a.update(t0, true, edge, SHOWN));
        assert!(a.update(ms(t0, 300), true, edge, SHOWN), "not yet");
        assert!(!a.update(ms(t0, 700), true, edge, SHOWN), "peeks after resting");
        assert!(!a.update(ms(t0, 800), true, (360.0, 20.0), SHOWN), "inside the island: stays");
        let below = (360.0, 70.0);
        assert!(!a.update(ms(t0, 900), true, below, SHOWN), "just left: a moment more");
        assert!(a.update(ms(t0, 1400), true, below, SHOWN), "gone again over the page");
    }
}
