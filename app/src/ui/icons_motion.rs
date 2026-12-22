//! The activity icons at work: the pencil writes, the magnifier searches, the
//! globe turns. Each is a function of how long the activity has gone on, so it
//! starts from its still picture and needs no state. The check and the cross
//! draw themselves once and then rest.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use crate::core::activity::Kind;
use crate::core::geom::{Color, Path, PathBuilder, Segment};
use crate::ui::canvas::Canvas;
use crate::ui::icons::{svg_path, SVG_ACT_AGENT, SVG_ACT_ASK, SVG_ACT_BROWSER, SVG_ACT_COMPACT, SVG_ACT_LIMIT, SVG_ACT_PERMISSION, SVG_ACT_PLAN, SVG_ACT_READ, SVG_ACT_RUN, SVG_ACT_SEARCH, SVG_ACT_TOOL, SVG_ACT_WRITE};

const PENCIL: &str = "M19.11 9.07l-4.16-4.16M6.27 21.24c.47-.14.71-.2.92-.33s.39-.3.74-.65L20.98 7.41a5 5 0 0 0 1.19-1.4a2 2 0 0 0 0-1.5A5 5 0 0 0 21 3.12a5 5 0 0 0-1.4-1.18a2 2 0 0 0-1.48 0c-.38.15-.72.49-1.4 1.17l-13 12.94c-.34.35-.52.53-.65.74c-.12.21-.2.45-.34.92l-.46 1.5c-.48 1.58-.73 2.37-.3 2.8c.42.42 1.2.18 2.79-.3z";
const PENCIL_TIP: (f32, f32) = (2.0, 22.2);
const TERMINAL: &str = "M2.7 13.3v-2.6c0-3.78 0-5.66 1.17-6.83S6.92 2.7 10.7 2.7h2.6c3.78 0 5.66 0 6.83 1.17s1.17 3.05 1.17 6.83v2.6c0 3.78 0 5.66-1.17 6.83s-3.05 1.17-6.83 1.17h-2.6c-3.78 0-5.66 0-6.83-1.17S2.7 17.08 2.7 13.3M6.76 9.31c1.99 1.42 2.98 2.13 3.02 3.12v.14c-.04.98-1.03 1.7-3.02 3.12";

const SHEET: &str = "M3.8 14.28V9.19c0-3.16 0-4.74.84-5.82a4 4 0 0 1 .7-.7c1.09-.85 2.67-.85 5.83-.85c1.37 0 2.06 0 2.69.22l.46.19c.6.3 1.08.78 2.05 1.75l.85.84l.58.56c1.19 1.17 1.79 1.75 2.1 2.5c.32.74.32 1.57.32 3.24v3.16c0 3.77 0 5.65-1.18 6.82c-1.17 1.18-3.05 1.18-6.82 1.18h-.42c-3.77 0-5.65 0-6.83-1.18c-1.17-1.17-1.17-3.05-1.17-6.82 M13.22 2.3v2.46c0 1.89 0 2.83.58 3.42c.59.58 1.53.58 3.42.58h2.47";
const LIST: &str = "M21.19 6H2.8M11.57 12H2.81M11.57 18H2.81";
const LIST_CHECK: &str = "M14.83 15.13l.6.72c.71.87 1.07 1.3 1.54 1.3c.48 0 .83-.43 1.55-1.3l2.98-3.65";
const SHIELD: &str = "M9.09 3.18c-1 .65-2.16 1.3-3.4 1.86C4.1 5.74 3.33 6.1 3 6.68c-.32.58-.23 1.23-.06 2.52c.61 4.58 2.68 9.3 7.29 12.4c.77.52 1.16.78 1.77.78s1-.26 1.77-.79c4.61-3.1 6.68-7.8 7.29-12.39c.17-1.3.26-1.94-.07-2.52c-.32-.58-1.1-.93-2.68-1.64a25 25 0 0 1-3.4-1.86c-1.55-1-2.32-1.5-2.91-1.5s-1.37.5-2.91 1.5";
const BANG: &str = "M12 13.1V7.45 M12.42 16.34a.42.42 0 1 1-.83 0a.42.42 0 0 1 .83 0";
const GAUGE: &str = "M3.38 20.03a10.34 10.34 0 1 1 17.24 0";
const POINTER: &str = "M9.02 18.4L5.6 8.11c-.55-1.63-.82-2.45-.39-2.89c.44-.43 1.26-.17 2.9.36l10.3 3.32c1.37.44 2.05.65 2.24 1.06q.13.31.05.66c-.1.43-.74.76-2.01 1.43c-.78.4-1.17.6-1.31.93a1 1 0 0 0-.08.52c.04.35.35.66.97 1.28l2.97 2.97c.67.67 1 1 1 1.42s-.33.74-1 1.41l-.62.62c-.66.67-1 1-1.41 1c-.42 0-.75-.33-1.42-1l-2.98-2.99c-.6-.6-.9-.9-1.24-.95a1 1 0 0 0-.56.09c-.3.14-.5.52-.9 1.28c-.63 1.22-.95 1.83-1.36 1.95a1 1 0 0 1-.7-.05c-.4-.19-.6-.84-1.04-2.15";
const SPARKS: [[(f32, f32); 2]; 4] = [[(12.17, 3.8), (13.55, 2.43)], [(3.77, 12.23), (2.38, 13.62)], [(9.02, 3.12), (9.02, 1.38)], [(3.08, 9.08), (1.33, 9.08)]];
const STAR: &str = "M1.6 13.84c4.27 0 8.85-4.6 8.85-8.84m8.84 8.84c-4.25 0-8.84-4.6-8.84-8.84M1.6 13.84c4.24 0 8.85 4.68 8.85 8.85m8.84-8.85c-4.2 0-8.84 4.62-8.84 8.85";
const SMALL_STAR: &str = "M14.62 5.43c1.9 0 3.94-2.05 3.94-3.94m3.94 3.94c-1.89 0-3.94-2.05-3.94-3.94m-3.94 3.94c1.9 0 3.94 2.09 3.94 3.94m3.94-3.94c-1.86 0-3.94 2.06-3.94 3.94";
const ROUTE: &str = "M7.43 18.84h10.1a2.53 2.53 0 0 0 .4-5.04L5.7 11.83a2.45 2.45 0 0 1 .4-4.88H14";
const ROUTE_CHECK: &str = "M17.48 7.33l.04.06c.74 1.02 1.11 1.52 1.62 1.52c.5 0 .88-.5 1.61-1.52l1.9-2.61";

/// 0 → 1 between `from` and `to`, softly.
fn ease(t: f32, from: f32, to: f32) -> f32 {
    let k = ((t - from) / (to - from)).clamp(0.0, 1.0);
    k * k * (3.0 - 2.0 * k)
}

fn moved(path: Path, f: impl Fn(f32, f32) -> (f32, f32)) -> Path {
    let p = |(x, y): (f32, f32)| f(x, y);
    let segments = path.segments.into_iter().map(|s| match s {
        Segment::Move(x, y) => { let (x, y) = f(x, y); Segment::Move(x, y) }
        Segment::Line(x, y) => { let (x, y) = f(x, y); Segment::Line(x, y) }
        Segment::Quad(a, b) => Segment::Quad(p(a), p(b)),
        Segment::Cubic(a, b, c) => Segment::Cubic(p(a), p(b), p(c)),
        Segment::Close => Segment::Close,
    });
    Path { segments: segments.collect() }
}

/// One open line of path data as points, close enough for its size here.
fn flat(d: &str) -> Vec<(f32, f32)> {
    let mut pts: Vec<(f32, f32)> = vec![];
    for s in svg_path((24.0, d), 12.0, 12.0, 24.0).map(|p| p.segments).unwrap_or_default() {
        match s {
            Segment::Move(x, y) | Segment::Line(x, y) => pts.push((x, y)),
            Segment::Cubic(a, b, c) => {
                let o = pts.last().copied().unwrap_or(a);
                for i in 1..=6 {
                    let t = i as f32 / 6.0;
                    let u = 1.0 - t;
                    let at = |o: f32, a: f32, b: f32, c: f32| u * u * u * o + 3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t * c;
                    pts.push((at(o.0, a.0, b.0, c.0), at(o.1, a.1, b.1, c.1)));
                }
            }
            Segment::Quad(..) | Segment::Close => {}
        }
    }
    pts
}

/// Draws in the icons' 24-unit square.
struct Pen<'a> {
    c: &'a mut Canvas,
    cx: f32,
    cy: f32,
    k: f32,
    color: Color,
}

impl Pen<'_> {
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        (self.cx + (x - 12.0) * self.k, self.cy + (y - 12.0) * self.k)
    }

    fn faint(&self, a: f32) -> Color {
        Color { a: self.color.a * a, ..self.color }
    }

    fn path(&self, d: &str, f: impl Fn(f32, f32) -> (f32, f32)) -> Option<Path> {
        let units = svg_path((24.0, d), 12.0, 12.0, 24.0)?;
        Some(moved(units, |x, y| { let (x, y) = f(x, y); self.at(x, y) }))
    }

    fn width(&self, w: f32) -> f32 {
        (w * self.k).max(1.1)
    }

    fn stroke(&mut self, d: &str, w: f32, f: impl Fn(f32, f32) -> (f32, f32)) {
        if let Some(p) = self.path(d, f) {
            self.c.stroke_path(&p, self.width(w), self.color);
        }
    }

    fn fill(&mut self, d: &str, f: impl Fn(f32, f32) -> (f32, f32)) {
        if let Some(p) = self.path(d, f) {
            self.c.fill_path(&p, self.faint(0.2));
        }
    }

    /// A line through `pts`, only its first `part` (0..1).
    fn line(&mut self, pts: &[(f32, f32)], part: f32, w: f32, a: f32) {
        let len = |a: (f32, f32), b: (f32, f32)| (b.0 - a.0).hypot(b.1 - a.1);
        let mut left = pts.windows(2).map(|p| len(p[0], p[1])).sum::<f32>() * part.clamp(0.0, 1.0);
        if left <= 0.01 {
            return;
        }
        let mut pb = PathBuilder::new();
        let (x, y) = self.at(pts[0].0, pts[0].1);
        pb.move_to(x, y);
        for p in pts.windows(2) {
            let l = len(p[0], p[1]);
            let k = (left / l).min(1.0);
            let (x, y) = self.at(p[0].0 + (p[1].0 - p[0].0) * k, p[0].1 + (p[1].1 - p[0].1) * k);
            pb.line_to(x, y);
            left -= l;
            if left <= 0.0 {
                break;
            }
        }
        if let Some(path) = pb.finish() {
            self.c.stroke_path(&path, self.width(w), self.faint(a));
        }
    }

    fn dot(&mut self, x: f32, y: f32, r: f32, a: f32) {
        let (px, py) = self.at(x, y);
        self.c.fill_circle(px, py, r * self.k, self.faint(a));
    }
}

/// The icon of `kind`, `t` seconds after it began.
pub fn draw(c: &mut Canvas, kind: Kind, t: f32, cx: f32, cy: f32, size: f32, color: Color) {
    let mut p = Pen { c, cx, cy, k: size / 24.0, color };
    match kind {
        // A wave runs through the three dots.
        Kind::Thinking => {
            for i in 0..3 {
                let beat = (t - i as f32 * 0.18).max(0.0) % 1.4;
                let up = if beat < 0.6 { (beat / 0.6 * PI).sin() } else { 0.0 };
                p.dot(4.5 + 7.5 * i as f32, 12.0 - 4.0 * up, 2.1, 0.6 + 0.4 * up);
            }
        }
        // The magnifier goes over the page in a lying eight.
        Kind::Search => {
            let a = t * TAU / 2.4;
            let (dx, dy) = (2.8 * a.sin(), 1.8 * (2.0 * a).sin());
            let f = |x: f32, y: f32| (12.0 + (x - 12.0) * 0.86 + dx, 12.0 + (y - 12.0) * 0.86 + dy);
            p.fill(SVG_ACT_SEARCH.3, f);
            p.stroke(SVG_ACT_SEARCH.2, 1.5, f);
        }
        // The pencil writes a line, lifts and starts the next.
        Kind::Edit => {
            let beat = t % 1.9;
            let wrote = (beat / 1.2).min(1.0);
            let back = ease(beat, 1.45, 1.85);
            let along = 9.0 * wrote * (1.0 - back);
            let hand = if wrote < 1.0 { 1.1 * (beat * TAU * 3.33).sin().abs() } else { 2.5 * (back * PI).sin() };
            let f = |x: f32, y: f32| (PENCIL_TIP.0 + along + (x - PENCIL_TIP.0) * 0.68, PENCIL_TIP.1 - 1.2 - hand + (y - PENCIL_TIP.1) * 0.74);
            p.stroke(PENCIL, 1.5, f);
            p.line(&[(2.3, 22.2), (2.3 + 9.0 * wrote, 22.2)], 1.0, 1.5, 1.0 - back);
        }
        // Something is typed after the prompt, then the cursor blinks.
        Kind::Run => {
            let beat = t % 2.4;
            p.fill(SVG_ACT_RUN.3, |x, y| (x, y));
            p.stroke(TERMINAL, 1.5, |x, y| (x, y));
            let shown = beat < 1.0 || ((beat - 1.0) / 0.35) as i32 % 2 == 1;
            if shown {
                let typed = (beat / 0.7 * 4.0).floor().min(4.0) / 4.0;
                p.line(&[(11.4, 17.2), (17.3, 17.2)], 0.25 + 0.75 * typed, 1.5, 1.0);
            }
        }
        // The globe turns: its meridians go round from left to right.
        Kind::Web => {
            const R: f32 = 10.28;
            let (x, y) = p.at(12.0, 12.0);
            let (r, w) = (R * p.k, p.width(1.5));
            p.c.fill_circle(x, y, r, p.faint(0.2));
            p.c.stroke_circle(x, y, r, w, p.color);
            p.line(&[(1.72, 12.0), (22.28, 12.0)], 1.0, 1.5, 1.0);
            for i in 0..2 {
                let phi = (t * 0.9 + 0.44 + i as f32 * FRAC_PI_2) % PI - FRAC_PI_2;
                let bulge = R * phi.sin();
                let arc: Vec<(f32, f32)> = (0..=14).map(|j| (j as f32 / 14.0 * PI).sin_cos()).map(|(s, c)| (12.0 + bulge * s, 12.0 - R * c)).collect();
                // Fades where it meets the rim, so none jumps from one side to the other.
                p.line(&arc, 1.0, 1.5, (phi.cos() * 2.5).min(1.0));
            }
        }
        // The eye reads a line in three glances, goes back and blinks.
        Kind::Read => {
            let beat = t % 2.6;
            let read = ease(beat, 0.6, 0.75) + ease(beat, 1.05, 1.2) + ease(beat, 1.5, 1.65);
            let look = 2.8 * (read * 2.0 / 3.0 - ease(beat, 0.1, 0.35) - ease(beat, 1.95, 2.15));
            let open = 1.0 - 0.9 * (ease(beat, 2.1, 2.4) * PI).sin();
            // Only the iris, near the middle, looks around.
            let f = |x: f32, y: f32| {
                let iris = (x - 12.0).hypot(y - 12.0) < 5.5;
                (if iris { x + look } else { x }, 12.0 + (y - 12.0) * open)
            };
            p.fill(SVG_ACT_READ.3, f);
            p.stroke(SVG_ACT_READ.2, 1.5, f);
        }
        // The pointer clicks, and the click sparks.
        Kind::Browser => {
            let beat = t % 1.6;
            let away = 2.2 * (1.0 - ease(beat, 0.2, 0.45) + ease(beat, 0.9, 1.4));
            let spark = ease(beat, 0.4, 0.6);
            let gone = ease(beat, 0.75, 1.1);
            let f = |x: f32, y: f32| (x + away, y + away);
            p.fill(SVG_ACT_BROWSER.3, f);
            p.stroke(POINTER, 1.5, f);
            for [a, b] in SPARKS {
                p.line(&[a, b], spark, 1.5, 1.0 - gone);
            }
        }
        // The two stars twinkle in turn.
        Kind::Skill => {
            let a = t * TAU / 1.6;
            for (d, (x0, y0), k) in [(STAR, (10.45, 13.84), 0.86 + 0.14 * a.cos()), (SMALL_STAR, (18.56, 5.43), 0.75 - 0.25 * a.cos())] {
                p.stroke(d, 1.5, |x, y| (x0 + (x - x0) * k, y0 + (y - y0) * k));
            }
        }
        // The way is drawn from its start to the check, stays, and is drawn again.
        Kind::Plan => {
            let beat = t % 2.8;
            let seen = 1.0 - ease(beat, 2.4, 2.75);
            p.fill(SVG_ACT_PLAN.3, |x, y| (x, y));
            let (x, y) = p.at(4.56, 18.84);
            let (r, w) = (2.89 * p.k, p.width(1.5));
            p.c.stroke_circle(x, y, r, w, p.color);
            p.line(&flat(ROUTE), ease(beat, 0.0, 1.1), 1.5, seen);
            p.line(&flat(ROUTE_CHECK), ease(beat, 1.1, 1.5), 1.5, seen);
        }
        // Work is handed out: a spark goes up each branch and its head lights up.
        Kind::Subagent => {
            p.fill(SVG_ACT_AGENT.3, |x, y| (x, y));
            p.stroke(SVG_ACT_AGENT.2, 1.5, |x, y| (x, y));
            let beat = t % 1.7;
            let go = ease(beat, 0.0, 0.8) * 12.0;
            let lit = ease(beat, 0.7, 0.9) * (1.0 - ease(beat, 1.0, 1.6));
            for side in [-1.0, 1.0] {
                p.dot(12.03 + side * 5.77, 5.63, 3.07, 0.8 * lit);
                if beat < 0.8 {
                    // Up the stem, out along the bar, up to the head.
                    let (up, out, end) = (go.min(3.5), (go - 3.5).clamp(0.0, 5.75), (go - 9.25).clamp(0.0, 2.75));
                    p.dot(12.0 + side * out, 15.25 - up - end, 2.0, 1.0);
                }
            }
        }
        // The box makes a quarter turn, waits, and turns on.
        Kind::Other => {
            let turn = ease(t % 2.0, 0.3, 1.3) * FRAC_PI_2;
            if turn <= 0.0 || turn >= FRAC_PI_2 {
                p.fill(SVG_ACT_TOOL.3, |x, y| (x, y));
                p.stroke(SVG_ACT_TOOL.2, 1.5, |x, y| (x, y));
                return;
            }
            // Which corner is in front changes half way.
            let turn = if turn > FRAC_PI_2 / 2.0 { turn - FRAC_PI_2 } else { turn };
            let corner = |i: f32, y: f32| { let (s, c) = (turn + i * FRAC_PI_2).sin_cos(); (12.0 - 9.3 * s, y + 5.2 * c) };
            let (top, bottom) = (7.2, 16.8);
            let ring: Vec<_> = (0..=4).map(|i| corner(i as f32, top)).collect();
            let low = [corner(1.0, top), corner(1.0, bottom), corner(0.0, bottom), corner(-1.0, bottom), corner(-1.0, top)];
            p.line(&ring, 1.0, 1.5, 1.0);
            p.line(&low, 1.0, 1.5, 1.0);
            p.line(&[corner(0.0, top), corner(0.0, bottom)], 1.0, 1.5, 1.0);
        }
        // The plus is written on the new sheet.
        Kind::Write => {
            let beat = t % 2.0;
            let seen = 1.0 - ease(beat, 1.6, 1.9);
            p.fill(SVG_ACT_WRITE.3, |x, y| (x, y));
            p.stroke(SHEET, 1.5, |x, y| (x, y));
            p.line(&[(12.0, 11.77), (12.0, 18.82)], ease(beat, 0.15, 0.45), 1.5, seen);
            p.line(&[(8.48, 15.29), (15.52, 15.29)], ease(beat, 0.45, 0.75), 1.5, seen);
        }
        // The last entry is ticked off.
        Kind::Todo => {
            let beat = t % 2.2;
            p.stroke(LIST, 1.5, |x, y| (x, y));
            p.line(&flat(LIST_CHECK), ease(beat, 0.2, 0.7), 1.5, 1.0 - ease(beat, 1.8, 2.1));
        }
        // The sign on the shield shakes for you, again and again.
        Kind::Permission => {
            let beat = t % 2.2;
            let a = if beat < 0.9 { 0.4 * (beat * TAU / 0.3).sin() * (1.0 - beat / 0.9) } else { 0.0 };
            let (s, c) = a.sin_cos();
            p.fill(SVG_ACT_PERMISSION.3, |x, y| (x, y));
            p.stroke(SHIELD, 1.5, |x, y| (x, y));
            p.stroke(BANG, 1.5, |x, y| { let (x, y) = (x - 12.0, y - 16.3); (12.0 + x * c - y * s, 16.3 + x * s + y * c) });
        }
        // The arrows press on the line between them.
        Kind::Compact => {
            let beat = t % 1.6;
            let press = 1.9 * (ease(beat, 0.15, 0.45) - ease(beat, 0.8, 1.2));
            p.stroke(SVG_ACT_COMPACT.2, 1.5, |x, y| (x, if y < 11.0 { y + press } else if y > 13.0 { y - press } else { y }));
        }
        // The needle climbs to the end once.
        Kind::Limit => {
            p.fill(SVG_ACT_LIMIT.3, |x, y| (x, y));
            p.stroke(GAUGE, 1.5, |x, y| (x, y));
            let (from, to) = (-PI, (-5.21f32).atan2(4.49));
            let (s, c) = (from + (to - from) * ease(t, 0.15, 0.58)).sin_cos();
            p.line(&[(11.88, 15.15), (11.88 + 6.88 * c, 15.15 + 6.88 * s)], 1.0, 1.5, 1.0);
        }
        // It waves for you, again and again.
        Kind::NeedsYou => {
            let beat = t % 2.2;
            let a = if beat < 0.9 { 0.38 * (beat * TAU / 0.3).sin() * (1.0 - beat / 0.9) } else { 0.0 };
            let (s, c) = a.sin_cos();
            // It swings on its foot.
            p.stroke(SVG_ACT_ASK.2, 2.2, |x, y| { let (x, y) = (x - 12.0, y - 20.0); (12.0 + x * c - y * s, 20.0 + x * s + y * c) });
        }
        Kind::Done => {
            let part = ease(t, 0.15, 0.55);
            p.line(&[(4.1, 13.1), (9.4, 18.4), (19.9, 7.1)], part, 2.25, 1.0);
        }
        Kind::Failed => {
            p.line(&[(5.2, 5.2), (18.8, 18.8)], ease(t, 0.15, 0.35), 1.8, 1.0);
            p.line(&[(18.8, 5.2), (5.2, 18.8)], ease(t, 0.32, 0.52), 1.8, 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(kind: Kind, t: f32) -> Vec<u8> {
        let mut c = Canvas::new(24, 24, 2.0);
        c.clear();
        draw(&mut c, kind, t, 12.0, 12.0, 16.0, crate::ui::theme::white(1.0));
        c.pixmap().data().to_vec()
    }

    #[test]
    fn work_moves_and_an_ending_rests() {
        use Kind::*;
        for kind in [Thinking, Read, Search, Edit, Run, Web, Browser, Subagent, Skill, Plan, Write, Todo, Compact, Other, NeedsYou, Permission] {
            // Long after it began, too.
            for from in [0.0, 600.0] {
                let first = frame(kind, from);
                assert!((1..30).any(|i| frame(kind, from + i as f32 * 0.1) != first), "{kind:?} moves");
            }
        }
        for kind in [Done, Failed, Limit] {
            assert_ne!(frame(kind, 0.3), frame(kind, 0.6), "{kind:?} draws itself");
            assert_eq!(frame(kind, 0.6), frame(kind, 5.0), "{kind:?} rests");
        }
    }
}
