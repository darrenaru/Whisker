//! Springs: every animated value in Whisker's UI moves on one. Ported from
//! whisker-old (state.rs `Spring`): exact closed-form damped-oscillator steps,
//! so the motion is the same at any frame rate, and the same loose tuning
//! (damping ratio ≈ 0.64): every move passes its target by about 7% and comes
//! back, the soft bounce all through Whisker.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

/// The island's width and height (whisker-old: width_spring, height_spring).
pub const ISLAND: (f32, f32) = (440.0, 27.0);
/// Tabs, highlights and other small parts (whisker-old: tab_expand).
pub const PART: (f32, f32) = (520.0, 29.0);

/// Panels sliding inside a card (the player's lyrics): no bounce, a soft stop.
pub const PANEL: (f32, f32) = (144.0, 24.0);

/// The cat going from one place in the notch to another: with the island, but
/// it lands without a bounce.
pub const CAT: (f32, f32) = (440.0, 38.0);

#[derive(Debug, Clone, Copy)]
pub struct Spring {
    pub value: f32,
    pub target: f32,
    pub velocity: f32,
    pub stiffness: f32,
    pub damping: f32,
}

impl Spring {
    pub fn new(initial: f32, (stiffness, damping): (f32, f32)) -> Self {
        Self { value: initial, target: initial, velocity: 0.0, stiffness, damping }
    }

    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    pub fn snap(&mut self, v: f32) {
        self.value = v;
        self.target = v;
        self.velocity = 0.0;
    }

    /// Advances the spring by `dt` seconds with the exact damped-harmonic-
    /// oscillator solution: frame-rate independent and stable at any refresh
    /// rate. True while it still moves noticeably.
    pub fn step(&mut self, dt: f32) -> bool {
        let dt = dt.clamp(0.0, 0.05);
        if dt <= 0.0 {
            return self.is_moving();
        }
        let x0 = self.value - self.target;
        let v0 = self.velocity;
        if x0.abs() < 0.2 && v0.abs() < 0.5 {
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }
        let omega = self.stiffness.max(1.0).sqrt();
        let zeta = self.damping / (2.0 * omega);
        let (x, v) = if zeta < 0.9999 {
            // Underdamped
            let wd = omega * (1.0 - zeta * zeta).sqrt();
            let decay = (-zeta * omega * dt).exp();
            let (s, c) = (wd * dt).sin_cos();
            let a = x0;
            let b = (v0 + zeta * omega * x0) / wd;
            let x = decay * (a * c + b * s);
            let v = decay * ((-zeta * omega * a + wd * b) * c + (-zeta * omega * b - wd * a) * s);
            (x, v)
        } else if zeta > 1.0001 {
            // Overdamped
            let gamma = omega * (zeta * zeta - 1.0).sqrt();
            let r1 = -zeta * omega + gamma;
            let r2 = -zeta * omega - gamma;
            let c1 = (v0 - r2 * x0) / (2.0 * gamma);
            let c2 = x0 - c1;
            let (e1, e2) = ((r1 * dt).exp(), (r2 * dt).exp());
            (c1 * e1 + c2 * e2, c1 * r1 * e1 + c2 * r2 * e2)
        } else {
            // Critically damped
            let decay = (-omega * dt).exp();
            let a = x0;
            let b = v0 + omega * x0;
            (decay * (a + b * dt), decay * (b - omega * (a + b * dt)))
        };
        self.value = self.target + x;
        self.velocity = v;
        if x.abs() < 0.2 && v.abs() < 0.5 {
            self.value = self.target;
            self.velocity = 0.0;
            false
        } else {
            true
        }
    }

    pub fn is_moving(&self) -> bool {
        (self.target - self.value).abs() >= 0.2 || self.velocity.abs() >= 0.5
    }
}

/// Values from 0 to 1 (a hover, a fade) run on a 0–100 spring, as
/// whisker-old's tabs did, so its pixel-sized rest thresholds fit them.
const UNIT: f32 = 100.0;

/// One spring per widget, for the immediate-mode views: they ask each frame
/// for a value and say where it should go. `scale` is UNIT for 0–1 values and
/// 1 for pixel values (scrolling).
#[derive(Default)]
pub struct Springs {
    map: HashMap<u64, (Spring, f32)>,
}

fn key_of(key: impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut h);
    h.finish()
}

impl Springs {
    fn get(&mut self, key: impl Hash, target: f32, scale: f32, tuning: (f32, f32)) -> f32 {
        let (s, _) = self.map.entry(key_of(key)).or_insert((Spring::new(target * scale, tuning), scale));
        s.set_target(target * scale);
        s.value / scale
    }

    /// A 0–1 value (hover, highlight, fade) now; it heads for `target`.
    /// A new one starts at its target.
    pub fn unit(&mut self, key: impl Hash, target: f32) -> f32 {
        self.get(key, target, UNIT, PART)
    }

    /// `unit`, on the calmer PANEL spring.
    pub fn panel(&mut self, key: impl Hash, target: f32) -> f32 {
        self.get(key, target, UNIT, PANEL)
    }

    pub fn is_moving(&self, key: impl Hash) -> bool {
        self.map.get(&key_of(key)).is_some_and(|(s, _)| s.is_moving())
    }

    /// A value in pixels or lines (a position, a scroll offset).
    pub fn px(&mut self, key: impl Hash, target: f32) -> f32 {
        self.get(key, target, 1.0, PART)
    }

    /// Puts a value straight at `x`, without moving there.
    pub fn snap(&mut self, key: impl Hash, x: f32) {
        if let Some((s, scale)) = self.map.get_mut(&key_of(key)) {
            s.snap(x * *scale);
        }
    }

    /// Moves them all on; true while any still moves.
    pub fn step(&mut self, dt: f32) -> bool {
        if self.map.len() > 400 {
            self.map.retain(|_, (s, _)| s.is_moving());
        }
        let mut moving = false;
        for (s, _) in self.map.values_mut() {
            moving |= s.step(dt);
        }
        moving
    }
}

/// A colour between `a` (t = 0) and `b` (t = 1).
pub fn mix(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    [m(a[0], b[0]), m(a[1], b[1]), m(a[2], b[2])]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// whisker-old's own checks: the soft ~7% bounce, and the same motion at
    /// 60, 120 and 240 Hz.
    #[test]
    fn the_island_spring_bounces_softly_at_any_frame_rate() {
        let mut s = Spring::new(168.0, ISLAND);
        s.set_target(640.0);
        let mut peak: f32 = 0.0;
        for _ in 0..240 {
            s.step(1.0 / 120.0);
            peak = peak.max(s.value);
        }
        let over = (peak - 640.0) / (640.0 - 168.0);
        assert!(over > 0.04 && over < 0.12, "overshoot {over}");
        assert_eq!(s.value, 640.0);

        let run = |hz: usize, frames: usize| {
            let mut s = Spring::new(248.0, (440.0, 37.0));
            s.set_target(660.0);
            for _ in 0..frames {
                s.step(1.0 / hz as f32);
            }
            s.value
        };
        let (a, b, c) = (run(60, 10), run(120, 20), run(240, 40));
        assert!((a - b).abs() < 0.01 && (b - c).abs() < 0.01, "{a} {b} {c}");
    }

    #[test]
    fn widget_springs_start_at_rest_and_arrive() {
        let mut s = Springs::default();
        assert_eq!(s.unit("a", 0.0), 0.0, "a new one starts at its target");
        s.unit("a", 1.0);
        let mut peak: f32 = 0.0;
        for _ in 0..90 {
            s.step(1.0 / 60.0);
            peak = peak.max(s.unit("a", 1.0));
        }
        assert!(peak > 1.0 && peak < 1.12, "the same soft bounce: {peak}");
        assert_eq!(s.unit("a", 1.0), 1.0);
        assert!(!s.step(1.0 / 60.0), "settled");
        assert_eq!(s.px("scroll", 40.0), 40.0);
    }
}
