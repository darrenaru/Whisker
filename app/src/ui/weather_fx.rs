//! Weather drawn by hand: an animated sky behind a card (sun and its rays,
//! the moon and stars, drifting clouds, fog banks, rain, lightning) and
//! weather icons that move a little (rays turn, clouds bob, drops fall, the
//! bolt flickers). Everything is a function of the clock `t` (seconds), so
//! it needs no state and matches whatever BMKG says at the moment.

use std::f32::consts::{PI, TAU};

use crate::core::geom::{Path, PathBuilder};

use crate::core::weather::Sky;
use crate::ui::canvas::Canvas;
use crate::ui::spring::mix;
use crate::ui::theme::col;

const SUN_IN: [u8; 3] = [0xFF, 0xE0, 0x6A];
const SUN_OUT: [u8; 3] = [0xFF, 0xA9, 0x2E];
const MOON: [u8; 3] = [0xEE, 0xF1, 0xF8];
const MOON_SHADE: [u8; 3] = [0xC4, 0xCB, 0xDB];
const DROP: [u8; 3] = [0x6E, 0xC1, 0xFF];
const BOLT: [u8; 3] = [0xFF, 0xD2, 0x3F];

/// A stable pseudo-random number in 0..1 for (`i`, `salt`).
fn rnd(i: u32, salt: u32) -> f32 {
    let mut x = i.wrapping_mul(0x9E37_79B1) ^ salt.wrapping_mul(0x85EB_CA6B) ^ 0x2545_F491;
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    x = x.wrapping_mul(0x297A_2D39);
    x ^= x >> 15;
    x as f32 / u32::MAX as f32
}

// ── Shapes ─────────────────────────────────────────────────────────────────

/// A cloud `w` wide whose flat bottom sits at `cy + 0.24 w`.
fn cloud_path(cx: f32, cy: f32, w: f32) -> Option<Path> {
    let mut pb = PathBuilder::new();
    for (dx, dy, r) in [(-0.28, 0.04, 0.20), (-0.05, -0.10, 0.27), (0.25, 0.0, 0.21)] {
        pb.push_circle(cx + dx * w, cy + dy * w, r * w);
    }
    // The base: a capsule (flat bottom, round ends) level with the left
    // puff's bottom, so nothing bulges under it. All contours run clockwise
    // so the union stays solid.
    let (l, r, top, bot) = (cx - 0.48 * w, cx + 0.46 * w, cy, cy + 0.24 * w);
    let rad = (bot - top) / 2.0;
    pb.push_circle(l + rad, top + rad, rad);
    pb.push_circle(r - rad, top + rad, rad);
    pb.push_rect(l + rad, top, r - rad, bot);
    pb.finish()
}

/// A cloud shaded from `top` to `bottom`.
fn cloud(c: &mut Canvas, cx: f32, cy: f32, w: f32, top: [u8; 3], bottom: [u8; 3], a: f32) {
    if let Some(p) = cloud_path(cx, cy, w) {
        c.fill_path_vgradient(&p, cy - 0.37 * w, cy + 0.24 * w, &[(0.0, col(top, a)), (1.0, col(bottom, a))]);
    }
}

fn sun(c: &mut Canvas, cx: f32, cy: f32, r: f32, t: f32, motion: f32, glow: f32) {
    if glow > 0.0 {
        c.fill_radial_glow(cx, cy, r * 3.2, col([0xFF, 0xC8, 0x50], 0.35 * glow));
    }
    let spin = t * 0.35 * motion;
    let pulse = 1.0 + 0.06 * (t * 2.2).sin() * motion;
    for i in 0..8 {
        let a = spin + i as f32 * TAU / 8.0;
        let (r0, r1) = (r * 1.38, r * (1.72 + 0.08 * ((t * 2.0 + i as f32).sin() * motion)) * pulse);
        c.draw_line(cx + a.cos() * r0, cy + a.sin() * r0, cx + a.cos() * r1, cy + a.sin() * r1, (r * 0.2).max(1.2), col(SUN_OUT, 1.0));
    }
    let mut pb = PathBuilder::new();
    pb.push_circle(cx, cy, r);
    if let Some(p) = pb.finish() {
        c.fill_path_vgradient(&p, cy - r, cy + r, &[(0.0, col(SUN_IN, 1.0)), (1.0, col(SUN_OUT, 1.0))]);
    }
}

/// A crescent moon: the lit limb on the right (clear of a cloud on its
/// lower left), the terminator an ellipse.
fn moon(c: &mut Canvas, cx: f32, cy: f32, r: f32, glow: f32) {
    if glow > 0.0 {
        c.fill_radial_glow(cx, cy, r * 3.0, col([0xB8, 0xC8, 0xFF], 0.22 * glow));
    }
    let tilt = 0.35f32;
    let rot = |x: f32, y: f32| (cx + x * tilt.cos() - y * tilt.sin(), cy + x * tilt.sin() + y * tilt.cos());
    let mut pb = PathBuilder::new();
    let n = 28;
    for i in 0..=n {
        let a = -PI / 2.0 + PI * i as f32 / n as f32;
        let (x, y) = rot(r * a.cos(), r * a.sin());
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    for i in 0..=n {
        let s = PI * i as f32 / n as f32;
        let (x, y) = rot(0.38 * r * s.sin(), r * s.cos());
        pb.line_to(x, y);
    }
    pb.close();
    if let Some(p) = pb.finish() {
        c.fill_path_vgradient(&p, cy - r, cy + r, &[(0.0, col(MOON, 1.0)), (1.0, col(MOON_SHADE, 1.0))]);
    }
}

fn bolt(c: &mut Canvas, cx: f32, cy: f32, s: f32, a: f32) {
    let pts = [(0.10, -0.50), (-0.28, 0.08), (-0.02, 0.08), (-0.14, 0.50), (0.30, -0.12), (0.04, -0.12), (0.18, -0.50)];
    let mut pb = PathBuilder::new();
    for (i, (x, y)) in pts.iter().enumerate() {
        let (px, py) = (cx + x * s, cy + y * s);
        if i == 0 {
            pb.move_to(px, py);
        } else {
            pb.line_to(px, py);
        }
    }
    pb.close();
    if let Some(p) = pb.finish() {
        c.fill_path(&p, col(BOLT, a));
    }
}

/// Short slanted drops under a cloud; they fall and fade when `motion` is 1.
#[allow(clippy::too_many_arguments)]
fn drops(c: &mut Canvas, cx: f32, top: f32, s: f32, n: usize, t: f32, motion: f32, len: f32) {
    let span = s * 0.5;
    for i in 0..n {
        let x = cx - span / 2.0 + span * (i as f32 + 0.5) / n as f32;
        let phase = if motion > 0.0 { (t * 1.5 + i as f32 * 0.37).fract() } else { 0.35 };
        let y = top + phase * s * 0.2 + (i % 2) as f32 * s * 0.05;
        let a = 1.0 - phase * 0.8;
        let l = s * len;
        c.draw_line(x, y, x - l * 0.3, y + l, (s * 0.065).max(1.3), col(DROP, a));
    }
}

fn fog_lines(c: &mut Canvas, cx: f32, cy: f32, s: f32, t: f32, motion: f32, tint: [u8; 3]) {
    for i in 0..3 {
        let dx = (t * 0.9 + i as f32 * 1.7).sin() * s * 0.06 * motion;
        let w = s * (0.62 - 0.1 * (i % 2) as f32);
        let y = cy + i as f32 * s * 0.13;
        c.fill_rounded_rect(cx - w / 2.0 + dx, y, w, s * 0.065, s * 0.033, col(tint, 0.9 - i as f32 * 0.15));
    }
}

// ── Icons ──────────────────────────────────────────────────────────────────

/// A weather icon about `s` across, centred on (`cx`, `cy`). `motion` 0 holds
/// it still, 1 animates it.
#[allow(clippy::too_many_arguments)]
pub fn icon(c: &mut Canvas, sky: Sky, night: bool, cx: f32, cy: f32, s: f32, t: f32, motion: f32) {
    let bob = (t * 0.9).sin() * s * 0.025 * motion;
    let white = ([0xFF, 0xFF, 0xFF], [0xC9, 0xD3, 0xE3]);
    let grey = ([0xB9, 0xC1, 0xCE], [0x8A, 0x94, 0xA5]);
    let dark = ([0x84, 0x8C, 0x9C], [0x56, 0x5D, 0x6C]);
    let storm = ([0x6A, 0x70, 0x80], [0x3C, 0x41, 0x4E]);
    let body = |c: &mut Canvas, night: bool, x: f32, y: f32, r: f32, glow: f32| {
        if night {
            moon(c, x, y, r, glow);
        } else {
            sun(c, x, y, r, t, motion, glow);
        }
    };
    match sky {
        Sky::Clear => body(c, night, cx, cy, s * 0.26, 1.0),
        Sky::PartlyCloudy => {
            // At night the moon sits higher and the cloud is moonlit grey, so they read apart.
            let (mx, my, mr) = if night { (cx + s * 0.2, cy - s * 0.17, s * 0.22) } else { (cx + s * 0.14, cy - s * 0.13, s * 0.19) };
            body(c, night, mx, my, mr, 0.6);
            let shade = if night { ([0xD4, 0xDB, 0xE8], [0x8E, 0x99, 0xAE]) } else { white };
            cloud(c, cx - s * 0.06 + bob, cy + s * 0.1, s * 0.74, shade.0, shade.1, 1.0);
        }
        Sky::Cloudy => {
            cloud(c, cx + s * 0.16 - bob, cy - s * 0.1, s * 0.58, grey.0, grey.1, 1.0);
            cloud(c, cx - s * 0.06 + bob, cy + s * 0.08, s * 0.74, white.0, white.1, 1.0);
        }
        Sky::Overcast => {
            cloud(c, cx + s * 0.16 - bob, cy - s * 0.1, s * 0.58, dark.0, dark.1, 1.0);
            cloud(c, cx - s * 0.06 + bob, cy + s * 0.08, s * 0.74, grey.0, grey.1, 1.0);
        }
        Sky::Haze | Sky::Smoke => {
            let tint = if sky == Sky::Smoke { [0xC9, 0xBC, 0xA8] } else { [0xE3, 0xD6, 0xB8] };
            body(c, night, cx, cy - s * 0.1, s * 0.2, 0.4);
            fog_lines(c, cx, cy + s * 0.08, s, t, motion, tint);
        }
        Sky::Fog => {
            cloud(c, cx + bob, cy - s * 0.1, s * 0.66, grey.0, grey.1, 1.0);
            fog_lines(c, cx, cy + s * 0.12, s, t, motion, [0xD5, 0xDB, 0xE5]);
        }
        Sky::LightRain | Sky::Rain | Sky::HeavyRain => {
            let (shade, n, len) = match sky {
                Sky::LightRain => (white, 2, 0.13),
                Sky::Rain => (grey, 3, 0.16),
                _ => (dark, 4, 0.2),
            };
            if sky == Sky::LightRain {
                body(c, night, cx + s * 0.16, cy - s * 0.2, s * 0.15, 0.4);
            }
            cloud(c, cx + bob, cy - s * 0.14, s * 0.74, shade.0, shade.1, 1.0);
            drops(c, cx, cy + s * 0.14, s, n, t, motion, len);
        }
        Sky::Thunder => {
            cloud(c, cx + bob, cy - s * 0.16, s * 0.74, storm.0, storm.1, 1.0);
            let flicker = if motion > 0.0 { 0.75 + 0.25 * ((t * 9.0).sin() * (t * 3.1).cos()).abs() } else { 1.0 };
            bolt(c, cx + s * 0.02, cy + s * 0.22, s * 0.42, flicker);
            drops(c, cx - s * 0.18, cy + s * 0.12, s * 0.5, 1, t, motion, 0.3);
            drops(c, cx + s * 0.3, cy + s * 0.12, s * 0.5, 1, t + 0.4, motion, 0.3);
        }
    }
}

// ── The sky behind a card ──────────────────────────────────────────────────

/// Top and bottom colours of the sky.
fn palette(sky: Sky, night: bool) -> ([u8; 3], [u8; 3]) {
    match (sky, night) {
        (Sky::Clear, false) => ([0x1C, 0x4E, 0xA0], [0x4F, 0x8C, 0xD0]),
        (Sky::PartlyCloudy, false) => ([0x24, 0x4C, 0x86], [0x5A, 0x82, 0xB0]),
        (Sky::Cloudy, false) => ([0x37, 0x47, 0x5E], [0x62, 0x72, 0x88]),
        (Sky::Overcast, false) => ([0x2C, 0x32, 0x3C], [0x4A, 0x51, 0x5C]),
        (Sky::Haze, false) => ([0x5A, 0x5A, 0x58], [0x8E, 0x84, 0x70]),
        (Sky::Smoke, false) => ([0x4A, 0x44, 0x3E], [0x7A, 0x6C, 0x5C]),
        (Sky::Fog, false) => ([0x4C, 0x54, 0x5E], [0x76, 0x7E, 0x88]),
        (Sky::LightRain, false) => ([0x2A, 0x38, 0x4A], [0x4C, 0x5C, 0x70]),
        (Sky::Rain, false) => ([0x1F, 0x29, 0x36], [0x3A, 0x46, 0x55]),
        (Sky::HeavyRain, false) => ([0x16, 0x1D, 0x27], [0x2E, 0x38, 0x45]),
        (Sky::Thunder, _) => ([0x12, 0x12, 0x1E], [0x2A, 0x26, 0x3A]),
        (Sky::Clear, true) => ([0x07, 0x0D, 0x26], [0x1A, 0x26, 0x50]),
        (Sky::PartlyCloudy, true) => ([0x0A, 0x10, 0x26], [0x20, 0x2A, 0x4A]),
        (Sky::Haze | Sky::Smoke | Sky::Fog, true) => ([0x15, 0x18, 0x20], [0x2E, 0x32, 0x3C]),
        (_, true) => ([0x0E, 0x12, 0x1B], [0x24, 0x2A, 0x36]),
    }
}

/// An animated sky filling the rounded rectangle (`x`, `y`, `w`, `h`, `r`).
/// `sun_at` is where the sun or moon hangs; `twilight` (0..1) warms the
/// horizon around sunrise and sunset. Leaves the clip set to the card.
#[allow(clippy::too_many_arguments)]
pub fn sky(c: &mut Canvas, sky: Sky, night: bool, twilight: f32, x: f32, y: f32, w: f32, h: f32, r: f32, sun_at: (f32, f32), t: f32) {
    c.set_clip(Some((x, y, w, h, r)));
    let (top, bottom) = palette(sky, night);
    c.fill_rounded_rect_vgradient(x, y, w, h, r, col(top, 1.0), col(bottom, 1.0));
    if twilight > 0.01 {
        let warm = if night { [0xC8, 0x5A, 0x3C] } else { [0xFF, 0x96, 0x4A] };
        c.fill_radial_glow(x + w * 0.62, y + h * 1.05, w * 0.55, col(warm, 0.55 * twilight));
    }

    // Stars, where the sky is clear enough to see them.
    let starry = match sky {
        Sky::Clear => 1.0,
        Sky::PartlyCloudy => 0.7,
        Sky::Cloudy | Sky::Haze => 0.3,
        _ => 0.0,
    };
    if night && starry > 0.0 {
        for i in 0..46 {
            let sx = x + rnd(i, 1) * w;
            let sy = y + rnd(i, 2) * h * 0.85;
            let tw = 0.5 + 0.5 * (t * (0.8 + rnd(i, 3) * 2.2) + rnd(i, 4) * TAU).sin();
            let size = 0.6 + rnd(i, 5) * 1.0;
            c.fill_circle(sx, sy, size, col([0xFF, 0xFF, 0xFF], starry * (0.25 + 0.6 * tw)));
        }
        // Now and then a shooting star on a clear night.
        if sky == Sky::Clear {
            let k = (t / 9.0).floor() as u32;
            let p = (t / 9.0).fract() * 9.0;
            if p < 0.8 {
                let q = p / 0.8;
                let (sx, sy) = (x + w * (0.2 + 0.5 * rnd(k, 6)), y + h * (0.08 + 0.2 * rnd(k, 7)));
                let (ex, ey) = (sx + q * w * 0.18, sy + q * h * 0.18);
                let a = (1.0 - q) * 0.8;
                c.draw_line(ex - w * 0.05, ey - h * 0.05, ex, ey, 1.4, col([0xFF, 0xFF, 0xFF], a));
            }
        }
    }

    // The sun or the moon, dimmer behind thicker clouds.
    let body = match sky {
        Sky::Clear => 1.0,
        Sky::PartlyCloudy => 0.9,
        Sky::Haze | Sky::Smoke => 0.55,
        Sky::Cloudy => 0.4,
        Sky::LightRain | Sky::Fog => 0.18,
        _ => 0.0,
    };
    if body > 0.0 {
        let (bx, by) = sun_at;
        let rr = h * 0.11;
        if night {
            c.fill_radial_glow(bx, by, rr * 4.0, col([0xB8, 0xC8, 0xFF], 0.25 * body));
            moon(c, bx, by, rr, 0.0);
        } else {
            c.fill_radial_glow(bx, by, rr * 6.0, col([0xFF, 0xD0, 0x70], 0.45 * body));
            // Slow, wide light beams turning around the sun.
            for i in 0..6 {
                let a = t * 0.05 + i as f32 * TAU / 6.0;
                let len = rr * (5.0 + 1.2 * (t * 0.6 + i as f32).sin());
                c.draw_line(bx, by, bx + a.cos() * len, by + a.sin() * len, rr * 0.9, col([0xFF, 0xE6, 0xA0], 0.05 * body));
            }
            c.fill_circle(bx, by, rr * 1.35, col([0xFF, 0xD8, 0x70], 0.3 * body));
            c.fill_circle(bx, by, rr, col([0xFF, 0xE4, 0x8A], 0.95 * body));
        }
    }

    // Clouds: how many, how dark, how fast, by the sky.
    let (count, cover, shade_top, shade_bottom) = match (sky, night) {
        (Sky::Clear, _) => (1, 0.25, [0xFF, 0xFF, 0xFF], [0xDD, 0xE6, 0xF2]),
        (Sky::PartlyCloudy, false) => (4, 0.75, [0xFF, 0xFF, 0xFF], [0xC8, 0xD4, 0xE6]),
        (Sky::Cloudy, false) => (6, 0.8, [0xD8, 0xDF, 0xEA], [0x9A, 0xA6, 0xB8]),
        (Sky::Overcast, false) => (8, 0.85, [0x9C, 0xA4, 0xB2], [0x5E, 0x66, 0x74]),
        (Sky::LightRain, false) => (7, 0.85, [0x9E, 0xA8, 0xB8], [0x62, 0x6C, 0x7C]),
        (Sky::Rain | Sky::HeavyRain, false) => (8, 0.9, [0x76, 0x80, 0x90], [0x40, 0x48, 0x56]),
        (Sky::Thunder, _) => (9, 0.92, [0x52, 0x56, 0x66], [0x26, 0x28, 0x34]),
        (Sky::Haze | Sky::Smoke | Sky::Fog, false) => (3, 0.5, [0xE0, 0xE0, 0xDC], [0xB4, 0xB0, 0xA8]),
        (Sky::PartlyCloudy, true) => (4, 0.45, [0x8A, 0x96, 0xB4], [0x4A, 0x54, 0x70]),
        (_, true) => (7, 0.7, [0x5A, 0x62, 0x74], [0x2C, 0x32, 0x40]),
    };
    let windy = if sky == Sky::Thunder || sky == Sky::HeavyRain { 1.8 } else { 1.0 };
    for i in 0..count {
        let i = i as u32;
        let depth = rnd(i, 11); // 0 far … 1 near
        let cw = h * (0.38 + 0.4 * depth);
        let speed = (5.0 + 12.0 * depth) * windy;
        let span = w + cw * 1.2;
        let cx = x - cw * 0.6 + (rnd(i, 12) * span + t * speed).rem_euclid(span);
        let cy = y + h * (0.02 + 0.4 * rnd(i, 13)) + (t * 0.4 + i as f32).sin() * 2.0;
        let a = cover * (0.3 + 0.45 * depth);
        let near = mix(shade_bottom, shade_top, 0.3 + 0.7 * depth);
        cloud(c, cx, cy, cw, mix(near, shade_top, 0.5), mix(shade_bottom, near, 0.4), a);
    }

    // Fog and haze: soft banks drifting across.
    let bank = match sky {
        Sky::Fog => Some(([0xE6, 0xEA, 0xF0], 0.16)),
        Sky::Haze => Some(([0xE8, 0xD8, 0xB8], 0.13)),
        Sky::Smoke => Some(([0xC8, 0xB8, 0xA0], 0.15)),
        Sky::Overcast | Sky::HeavyRain => Some(([0xB0, 0xB8, 0xC4], 0.05)),
        _ => None,
    };
    if let Some((tint, a)) = bank {
        for i in 0..6u32 {
            let bw = w * (1.1 + 0.4 * rnd(i, 21));
            let bh = h * (0.12 + 0.08 * rnd(i, 22));
            let dir = if i % 2 == 0 { 1.0 } else { -1.0 };
            let bx = x - w * 0.3 + (t * (4.0 + 6.0 * rnd(i, 23)) * dir + rnd(i, 24) * w).rem_euclid(w * 0.6) - w * 0.3;
            let by = y + h * (0.25 + 0.7 * rnd(i, 25)) + (t * 0.3 + i as f32).sin() * 3.0;
            c.fill_rounded_rect(bx, by, bw, bh, bh / 2.0, col(tint, a * (0.6 + 0.4 * rnd(i, 26))));
        }
    }

    // Rain, heavier and faster with the sky.
    let rain = match sky {
        Sky::LightRain => Some((34u32, 420.0, 0.35, 10.0)),
        Sky::Rain => Some((70, 560.0, 0.45, 14.0)),
        Sky::HeavyRain => Some((130, 720.0, 0.5, 18.0)),
        Sky::Thunder => Some((100, 680.0, 0.45, 16.0)),
        _ => None,
    };
    if let Some((n, speed, alpha, len)) = rain {
        let slant = 0.22 * windy;
        for i in 0..n {
            let v = speed * (0.8 + 0.4 * rnd(i, 31));
            let l = len * (0.7 + 0.6 * rnd(i, 32));
            let travel = h + l + slant * h;
            let p = (rnd(i, 33) * travel + t * v).rem_euclid(travel);
            let dx = rnd(i, 34) * (w + slant * h) - slant * h * 0.2;
            let (px, py) = (x + dx - p * slant, y - l + p);
            c.draw_line(px, py, px - l * slant, py + l, 1.1, col([0xC8, 0xDC, 0xFF], alpha * (0.5 + 0.5 * rnd(i, 35))));
        }
        // Splashes along the bottom edge.
        let splashes = n / 6;
        for i in 0..splashes {
            let p = (t * 1.8 + rnd(i, 41)).fract();
            let sx = x + rnd(i + (t * 1.8 + rnd(i, 41)).floor() as u32 * 97, 42) * w;
            c.stroke_ellipse(sx, y + h - 6.0, 2.0 + p * 7.0, 0.8 + p * 2.0, 1.0, col([0xC8, 0xDC, 0xFF], 0.4 * (1.0 - p)));
        }
    }

    // Lightning: a double flash and a forked bolt every few seconds.
    if sky == Sky::Thunder {
        let period = 4.6;
        let k = (t / period).floor() as u32;
        let p = t - k as f32 * period;
        let delay = rnd(k, 51) * 1.5;
        let q = p - delay;
        if (0.0..0.6).contains(&q) {
            let f = (-q * 14.0).exp() + 0.7 * (-((q - 0.16).max(0.0)) * 12.0).exp() * f32::from(q > 0.16);
            let f = f.clamp(0.0, 1.0);
            c.fill_rect(x, y, w, h, col([0xE6, 0xE8, 0xFF], 0.32 * f));
            let mut bx = x + w * (0.3 + 0.45 * rnd(k, 52));
            let mut by = y;
            let mut pts = vec![(bx, by)];
            for j in 0..7u32 {
                bx += (rnd(k * 7 + j, 53) - 0.5) * w * 0.07;
                by += h * 0.11;
                pts.push((bx, by));
            }
            let fork = pts[3];
            let branch = [fork, (fork.0 + w * 0.05, fork.1 + h * 0.1), (fork.0 + w * 0.08, fork.1 + h * 0.2)];
            for (line, width) in [(&pts[..], 1.0), (&branch[..], 0.6)] {
                for seg in line.windows(2) {
                    let ((x1, y1), (x2, y2)) = (seg[0], seg[1]);
                    c.draw_line(x1, y1, x2, y2, 7.0 * width, col([0xB8, 0xA8, 0xFF], 0.25 * f));
                    c.draw_line(x1, y1, x2, y2, 2.0 * width, col([0xFF, 0xFF, 0xFF], 0.95 * f));
                }
            }
        }
    }

    // Darker on the left, where the text goes.
    c.fill_rounded_rect_hgradient(
        x,
        y,
        w,
        h,
        r,
        &[(0.0, col([0, 0, 0], 0.42)), (0.5, col([0, 0, 0], 0.12)), (1.0, col([0, 0, 0], 0.05))],
    );
}
