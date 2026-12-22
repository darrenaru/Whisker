//! The player's lyrics: every line rides its own spring. When the song moves
//! on, the lines rise one after another (the one leaving first, then the new
//! one, then those below), so the text flows upwards instead of jumping as a
//! block. The motion runs on the clock, not on the song's position, which the
//! player corrects now and then.

use super::*;

const SIZE: f32 = 12.5;
const LINE_H: f32 = 16.0;
const GAP: f32 = 10.0;
/// A line's rise: about half a second, without a bounce.
const RISE: (f32, f32) = (121.0, 21.0);
/// How much later each line below sets off.
const STAGGER: f32 = 0.045;
/// The move starts this much before the line is sung, to be there in time.
const LEAD: f64 = 0.18;
/// A jump in the song further than this glides in from here, faded.
const FAR: f32 = 80.0;
/// Not drawn for this long: it starts at rest in the right place.
const AWAY: f32 = 0.25;

struct Line {
    t: f64,
    text: Vec<String>,
    top: f32,
    h: f32,
    /// The scroll this line follows, and where it goes once `wait` is over.
    scroll: Spring,
    goal: f32,
    /// How much it is the line being sung, 0..100.
    glow: Spring,
    lit: bool,
    wait: f32,
}

pub(super) struct LyricFlow {
    pub of: Arc<Lyrics>,
    lines: Vec<Line>,
    cur: usize,
    /// The chip behind the line sung: its height, and its strength 0..100.
    chip_h: Spring,
    chip: Spring,
    /// Dips after a far jump, 0..100.
    clear: Spring,
    /// When it was last drawn (the island's clock).
    seen: f32,
}

/// 0 → 1 with a soft start and end.
pub(super) fn ease(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

impl LyricFlow {
    /// Wrapping every line is slow: once per lyrics.
    fn new(c: &mut Canvas, of: &Arc<Lyrics>, lw: f32) -> Self {
        let wrapped = of.lines.iter().filter(|l| !l.text.trim().is_empty()).map(|l| (l.t, c.wrap_lines(l.text.trim(), lw, SIZE, W::SEMIBOLD, 3)));
        Self::from_lines(of.clone(), wrapped.collect())
    }

    fn from_lines(of: Arc<Lyrics>, wrapped: Vec<(f64, Vec<String>)>) -> Self {
        let mut top = 0.0;
        let mut lines = Vec::with_capacity(wrapped.len());
        for (t, text) in wrapped {
            let h = text.len() as f32 * LINE_H;
            lines.push(Line { t, text, top, h, scroll: Spring::new(0.0, RISE), goal: 0.0, glow: Spring::new(0.0, RISE), lit: false, wait: 0.0 });
            top += h + GAP;
        }
        Self {
            of,
            lines,
            cur: 0,
            chip_h: Spring::new(LINE_H + GAP, RISE),
            chip: Spring::new(0.0, RISE),
            clear: Spring::new(100.0, RISE),
            seen: f32::NEG_INFINITY,
        }
    }

    fn center(&self, i: usize) -> f32 {
        self.lines[i].top + self.lines[i].h / 2.0
    }

    /// Heads for the line sung at `pos`. `settle` moves a line's scroll by
    /// less than a pixel, so that its letters come to rest sharp.
    fn follow(&mut self, pos: f64, now: f32, settle: impl Fn(&Line, f32) -> f32) {
        let pos = pos + LEAD;
        let away = now - self.seen > AWAY;
        self.seen = now;
        let mut cur = self.lines.partition_point(|l| l.t <= pos).saturating_sub(1);
        // The player corrected the position a little: no going back for that.
        if !away && cur + 1 == self.cur && self.lines[self.cur].t - pos < 0.4 {
            cur = self.cur;
        }
        let lit = self.of.line_at(pos).is_some();
        let center = self.center(cur);
        if cur != self.cur {
            let moved = center - self.center(self.cur);
            let up = moved > 0.0;
            let far = moved.abs() > FAR;
            if far {
                self.clear.value = self.clear.value.min(25.0);
            }
            for (i, l) in self.lines.iter_mut().enumerate() {
                if far {
                    l.scroll.value = center - FAR * moved.signum();
                    l.scroll.velocity = 0.0;
                    l.wait = 0.0;
                    continue;
                }
                // Up: from the line leaving downwards. Back: the other way round.
                let rank = if up { (i + 1).saturating_sub(cur) } else { (cur + 1).saturating_sub(i) };
                let wait = rank.min(5) as f32 * STAGGER;
                l.wait = if l.wait > 0.0 { l.wait.min(wait) } else { wait };
            }
            self.cur = cur;
        }
        for (i, l) in self.lines.iter_mut().enumerate() {
            l.goal = settle(l, center);
            l.lit = lit && i == cur;
        }
        self.chip_h.set_target(self.lines[cur].h + GAP);
        self.chip.set_target(if lit { 100.0 } else { 0.0 });
        self.clear.set_target(100.0);
        if away {
            for l in &mut self.lines {
                l.wait = 0.0;
                l.scroll.snap(l.goal);
                l.glow.snap(if l.lit { 100.0 } else { 0.0 });
            }
            for s in [&mut self.chip_h, &mut self.chip, &mut self.clear] {
                s.snap(s.target);
            }
        }
    }

    pub fn step(&mut self, dt: f32) {
        for l in &mut self.lines {
            l.wait -= dt;
            if l.wait <= 0.0 {
                l.scroll.set_target(l.goal);
                l.glow.set_target(if l.lit { 100.0 } else { 0.0 });
            }
            l.scroll.step(dt);
            l.glow.step(dt);
        }
        for s in [&mut self.chip_h, &mut self.chip, &mut self.clear] {
            s.step(dt);
        }
    }

    pub fn is_moving(&self) -> bool {
        self.lines.iter().any(|l| l.wait > 0.0 || l.scroll.is_moving() || l.glow.is_moving())
            || [&self.chip_h, &self.chip, &self.clear].iter().any(|s| s.is_moving())
    }
}

impl Island {
    /// The lyrics between `top` and `bot`, the line sung now in the middle on
    /// a chip with a bar in `accent`, cut off at `right`. `pos`: None holds them still (the song
    /// changed and they are on their way out). `k`: the panel's way in, 0..1;
    /// the lines rise into place with it, the middle one first.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn lyrics_flow(&mut self, c: &mut Canvas, lyrics: &Arc<Lyrics>, pos: Option<f64>, (lx, lw): (f32, f32), (top, bot): (f32, f32), right: f32, k: f32, accent: [u8; 3]) {
        let mut flow = match self.lyric_flow.take() {
            Some(f) if Arc::ptr_eq(&f.of, lyrics) => f,
            _ => LyricFlow::new(c, lyrics, lw),
        };
        if flow.lines.is_empty() {
            self.lyric_flow = Some(flow);
            return;
        }
        let mid = (top + bot) / 2.0;
        let half = (bot - top) / 2.0;
        if let Some(pos) = pos {
            flow.follow(pos, self.t, |l, center| {
                let y = mid + l.top - center;
                center - (c.sharp_y(y, SIZE) - y)
            });
        }

        c.set_clip(Some((lx - 14.0, top, (lw + 18.0).min(right - lx + 14.0), bot - top, 0.0)));
        let clear = flow.clear.value / 100.0;
        // The lines pass through the chip, which stays in the middle.
        let chip = (flow.chip.value / 100.0).clamp(0.0, 1.0) * ease((k - 0.3) / 0.5);
        let ch = flow.chip_h.value;
        c.fill_rounded_rect(lx - 11.0, mid - ch / 2.0, lw + 11.0, ch, 11.0, white(0.075 * chip));
        c.fill_rounded_rect(lx - 11.0, mid - ch / 2.0 + 4.0, 3.5, ch - 8.0, 1.75, col(accent, chip));
        c.glide(true);
        for (i, l) in flow.lines.iter().enumerate() {
            let arrived = ease((k - 0.25 - 0.06 * i.abs_diff(flow.cur).min(4) as f32) / 0.5);
            let y = mid + l.top - l.scroll.value + 12.0 * (1.0 - arrived);
            if y + l.h < top || y > bot {
                continue;
            }
            // Fainter towards the ends, so the edges don't cut lines off hard.
            let dist = ((y + l.h / 2.0 - mid).abs() / half).min(1.0);
            let dim = 0.52 * (1.0 - ease((dist - 0.2) / 0.8));
            let glow = (l.glow.value / 100.0).clamp(0.0, 1.0);
            let ink = white((dim + (1.0 - dim) * glow) * arrived * clear);
            for (j, part) in l.text.iter().enumerate() {
                c.text(part, lx, y + j as f32 * LINE_H, SIZE, W::SEMIBOLD, ink);
            }
        }
        c.glide(false);
        self.restore_clip(c);
        self.lyric_flow = Some(flow);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::lyrics::parse_lrc;

    const DT: f32 = 1.0 / 165.0;

    fn flow() -> LyricFlow {
        let lrc: String = (0..20).map(|i| format!("[00:{:02}.00]Baris {i}\n", i * 3)).collect();
        let of = Arc::new(Lyrics { lines: parse_lrc(&lrc) });
        let lines = of.lines.iter().map(|l| (l.t, vec![l.text.clone()])).collect();
        LyricFlow::from_lines(of, lines)
    }

    /// Where line `i` stands from the middle.
    fn at(f: &LyricFlow, i: usize) -> f32 {
        f.center(i) - f.lines[i].scroll.value
    }

    #[test]
    fn lines_rise_one_after_another_without_jumps() {
        let mut f = flow();
        f.follow(7.0, 0.0, |_, c| c);
        assert_eq!((f.cur, at(&f, 2)), (2, 0.0), "at rest in the middle at once");
        let mut now = 0.0;
        let mut last: Vec<f32> = (0..20).map(|i| at(&f, i)).collect();
        let mut spread = 0.0f32;
        for _ in 0..200 {
            now += DT;
            f.follow(9.0 + now as f64, now, |_, c| c);
            f.step(DT);
            for (i, y) in last.iter_mut().enumerate() {
                let new = at(&f, i);
                assert!(new <= *y + 0.05, "line {i} only rises: {y} -> {new}");
                assert!(*y - new < 1.5, "line {i} jumps: {y} -> {new}");
                *y = new;
            }
            // The ones below follow later, so they never run into each other.
            assert!(at(&f, 4) - at(&f, 3) > 25.9);
            spread = spread.max(at(&f, 4) - at(&f, 3) - 26.0);
        }
        assert!(spread > 2.0, "one after another: {spread}");
        assert_eq!((f.cur, at(&f, 3)), (3, 0.0));
        assert_eq!((f.lines[2].glow.value, f.lines[3].glow.value), (0.0, 100.0));
        assert!(!f.is_moving());
    }

    #[test]
    fn a_small_correction_back_changes_nothing_but_a_seek_does() {
        let mut f = flow();
        f.follow(9.0, 0.0, |_, c| c);
        f.follow(8.7, 0.01, |_, c| c);
        assert_eq!(f.cur, 3);
        f.follow(40.0, 0.02, |_, c| c);
        assert_eq!(f.cur, 13);
        assert!(at(&f, 13) <= FAR + 0.1, "glides in from near: {}", at(&f, 13));
    }
}
