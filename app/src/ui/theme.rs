//! Colours. The island is always dark, like Coucou's; `Theme` only exists
//! because Whisker's cat (cat.rs) draws differently on a light background.

use crate::core::geom::Color;

/// Whisker's accent (whisker-old's ambient indigo).
pub const ACCENT_RGB: [u8; 3] = [88, 114, 248];

pub struct Theme {
    pub is_dark: bool,
}

pub const DARK: Theme = Theme { is_dark: true };

#[inline]
pub fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::from_rgba8(r, g, b, 255)
}

#[inline]
pub fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color::from_rgba8(r, g, b, a)
}

/// White at `a` (0..1) — most of the island's text and lines.
#[inline]
pub fn white(a: f32) -> Color {
    Color { r: 1.0, g: 1.0, b: 1.0, a: a.clamp(0.0, 1.0) }
}

/// `#RRGGBB` → rgb, black when it does not parse.
pub fn hex(s: &str) -> [u8; 3] {
    let s = s.trim_start_matches('#');
    if s.len() != 6 {
        return [0, 0, 0];
    }
    let p = |i: usize| u8::from_str_radix(&s[i..i + 2], 16).unwrap_or(0);
    [p(0), p(2), p(4)]
}

#[inline]
pub fn col(c: [u8; 3], a: f32) -> Color {
    Color::from_rgba8(c[0], c[1], c[2], (a.clamp(0.0, 1.0) * 255.0).round() as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hex_parses_and_rejects() {
        assert_eq!(hex("#3B9EFF"), [0x3B, 0x9E, 0xFF]);
        assert_eq!(hex("zz"), [0, 0, 0]);
    }
}
