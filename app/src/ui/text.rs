//! DirectWrite: the embedded Inter fonts, and laid-out text that also answers
//! where the caret goes, what a click hits and what a selection covers.
//! Text positions are UTF-16 units, DirectWrite's own.

use std::cell::RefCell;
use std::rc::Rc;

use windows::core::{Interface, BOOL, Result, HSTRING};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteFactory5, IDWriteFontCollection, IDWriteRenderingParams, IDWriteTextFormat, IDWriteTextLayout,
    IDWriteTextLayout3, IDWriteTypography, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FEATURE,
    DWRITE_FONT_FEATURE_TAG_CONTEXTUAL_ALTERNATES, DWRITE_FONT_FEATURE_TAG_KERNING, DWRITE_FONT_METRICS, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE, DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_GRID_FIT_MODE_DISABLED,
    DWRITE_HIT_TEST_METRICS, DWRITE_LINE_METRICS, DWRITE_LINE_SPACING, DWRITE_LINE_SPACING_METHOD_PROPORTIONAL,
    DWRITE_LINE_SPACING_METHOD_UNIFORM, DWRITE_PIXEL_GEOMETRY_FLAT, DWRITE_RENDERING_MODE1_NATURAL_SYMMETRIC,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS,
    DWRITE_TEXT_RANGE, DWRITE_WORD_WRAPPING_EMERGENCY_BREAK, DWRITE_WORD_WRAPPING_NO_WRAP,
};

const INTER: [&[u8]; 4] = [
    include_bytes!("../../../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../../../assets/fonts/Inter-Medium.ttf"),
    include_bytes!("../../../assets/fonts/Inter-SemiBold.ttf"),
    include_bytes!("../../../assets/fonts/Inter-Bold.ttf"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FontWeight(pub u16);

impl FontWeight {
    pub const NORMAL: Self = Self(400);
    pub const MEDIUM: Self = Self(500);
    pub const SEMIBOLD: Self = Self(600);
    pub const BOLD: Self = Self(700);
}

/// Line height of one-line text and of rich text, as multiples of the size.
const LINE: f32 = 1.3;
pub const RICH_LINE: f32 = 1.45;

pub struct Fonts {
    factory: IDWriteFactory5,
    inter: IDWriteFontCollection,
    inter_metrics: (f32, f32),
    typography: IDWriteTypography,
    /// Plain grayscale coverage: no gamma, contrast or hinting on top.
    pub rendering: IDWriteRenderingParams,
}

thread_local! {
    static SHARED: RefCell<Option<Rc<Fonts>>> = const { RefCell::new(None) };
}

/// This thread's fonts, loaded on first use.
pub fn shared() -> Result<Rc<Fonts>> {
    SHARED.with(|s| {
        if let Some(f) = &*s.borrow() {
            return Ok(f.clone());
        }
        let f = Rc::new(Fonts::load()?);
        *s.borrow_mut() = Some(f.clone());
        Ok(f)
    })
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl Fonts {
    fn load() -> Result<Self> {
        unsafe {
            let factory: IDWriteFactory5 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let loader = factory.CreateInMemoryFontFileLoader()?;
            factory.RegisterFontFileLoader(&loader)?;
            let set = factory.CreateFontSetBuilder()?;
            for data in INTER {
                // The bytes live in the exe; naming an owner keeps DirectWrite from copying them.
                let file = loader.CreateInMemoryFontFileReference(&factory, data.as_ptr().cast(), data.len() as u32, &factory)?;
                set.AddFontFile(&file)?;
            }
            let inter = factory.CreateFontCollectionFromFontSet(&set.CreateFontSet()?)?.cast()?;
            let rendering = factory
                .CreateCustomRenderingParams(1.0, 0.0, 0.0, 0.0, DWRITE_PIXEL_GEOMETRY_FLAT, DWRITE_RENDERING_MODE1_NATURAL_SYMMETRIC, DWRITE_GRID_FIT_MODE_DISABLED)?
                .cast()?;
            let typography = factory.CreateTypography()?;
            // Naming any feature drops kerning unless it is named too.
            for (tag, on) in [(DWRITE_FONT_FEATURE_TAG_KERNING, 1), (DWRITE_FONT_FEATURE_TAG_CONTEXTUAL_ALTERNATES, 0)] {
                typography.AddFontFeature(DWRITE_FONT_FEATURE { nameTag: tag, parameter: on })?;
            }
            let mut fonts = Self { factory, inter, inter_metrics: (0.0, 0.0), typography, rendering };
            fonts.inter_metrics = fonts.ascent_descent("Inter")?;
            Ok(fonts)
        }
    }

    /// Inter is embedded; every other family is the system's.
    fn collection(&self, family: &str) -> Option<&IDWriteFontCollection> {
        (family == "Inter").then_some(&self.inter)
    }

    fn format(&self, family: &str, size: f32, weight: FontWeight) -> Result<IDWriteTextFormat> {
        unsafe {
            self.factory.CreateTextFormat(
                &HSTRING::from(family),
                self.collection(family),
                DWRITE_FONT_WEIGHT(weight.0 as i32),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                windows::core::w!("en-us"),
            )
        }
    }

    /// A family's ascent and descent, as multiples of the size.
    fn ascent_descent(&self, family: &str) -> Result<(f32, f32)> {
        unsafe {
            let mut system = None;
            let collection = match self.collection(family) {
                Some(c) => c.clone(),
                None => {
                    self.factory.cast::<IDWriteFactory>()?.GetSystemFontCollection(&mut system, false)?;
                    system.expect("GetSystemFontCollection succeeded")
                }
            };
            let (mut index, mut exists) = (0, BOOL(0));
            collection.FindFamilyName(&HSTRING::from(family), &mut index, &mut exists)?;
            let font = collection.GetFontFamily(index)?.GetFirstMatchingFont(DWRITE_FONT_WEIGHT(400), DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL)?;
            let mut m = DWRITE_FONT_METRICS::default();
            font.GetMetrics(&mut m);
            let em = m.designUnitsPerEm as f32;
            Ok((m.ascent as f32 / em, m.descent as f32 / em))
        }
    }

    /// Kerning, but no contextual alternates: Inter would show "->" as an arrow.
    fn features(&self, layout: &IDWriteTextLayout, len: usize) -> Result<()> {
        let all = DWRITE_TEXT_RANGE { startPosition: 0, length: len as u32 };
        unsafe {
            layout.SetTypography(&self.typography, all)
        }
    }

    /// One line of Inter (more with line breaks in `text`), and its width.
    pub fn line(&self, text: &str, size: f32, weight: FontWeight) -> Result<(IDWriteTextLayout, f32)> {
        unsafe {
            let format = self.format("Inter", size, weight)?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let (up, down) = self.inter_metrics;
            format.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, size * LINE, size * baseline(LINE, up, down))?;
            let s = utf16(text);
            let layout = self.factory.CreateTextLayout(&s, &format, 0.0, 0.0)?;
            self.features(&layout, s.len())?;
            let mut m = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut m)?;
            Ok((layout, m.widthIncludingTrailingWhitespace))
        }
    }

    /// How far under a line's top its letters stand.
    pub fn baseline(&self, size: f32) -> f32 {
        let (up, down) = self.inter_metrics;
        size * baseline(LINE, up, down)
    }

    /// One paragraph of styled spans, wrapped to `wrap_w` and aligned.
    /// `empty_size` is the line's size when there is no text. Colours are set
    /// by the canvas (they are its brushes).
    pub fn paragraph(&self, spans: &[RichSpan], wrap_w: f32, align: RichAlign, empty_size: f32) -> Result<RichLayout> {
        unsafe {
            let (family, size) = spans.first().map_or(("Inter", empty_size), |s| (s.family, s.size));
            let format = self.format(family, size, FontWeight::NORMAL)?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)?;
            format.SetTextAlignment(match align {
                RichAlign::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                RichAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                RichAlign::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            let text: Vec<u16> = spans.iter().flat_map(|s| s.text.encode_utf16()).collect();
            let layout = self.factory.CreateTextLayout(&text, &format, wrap_w, 0.0)?;
            self.features(&layout, text.len())?;
            let mut at = 0;
            for s in spans {
                let r = DWRITE_TEXT_RANGE { startPosition: at, length: s.text.encode_utf16().count() as u32 };
                at += r.length;
                layout.SetFontFamilyName(&HSTRING::from(s.family), r)?;
                layout.SetFontCollection(self.collection(s.family), r)?;
                layout.SetFontSize(s.size, r)?;
                layout.SetFontWeight(DWRITE_FONT_WEIGHT(s.weight.0 as i32), r)?;
                let style: DWRITE_FONT_STYLE = if s.italic { DWRITE_FONT_STYLE_ITALIC } else { DWRITE_FONT_STYLE_NORMAL };
                layout.SetFontStyle(style, r)?;
                layout.SetUnderline(s.underline, r)?;
                layout.SetStrikethrough(s.strike, r)?;
            }
            let (up, down) = self.ascent_descent(family)?;
            if spans.iter().all(|s| s.size == size) {
                // The same height on every line, whatever fallback font an emoji brings.
                layout.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, size * RICH_LINE, size * baseline(RICH_LINE, up, down))?;
            } else {
                // Each line as tall as its largest text needs.
                layout.cast::<IDWriteTextLayout3>()?.SetLineSpacing(&DWRITE_LINE_SPACING {
                    method: DWRITE_LINE_SPACING_METHOD_PROPORTIONAL,
                    height: RICH_LINE / (up + down),
                    baseline: baseline(RICH_LINE, up, down) / up,
                    ..Default::default()
                })?;
            }
            let mut n = 0;
            let _ = layout.GetLineMetrics(None, &mut n);
            let mut metrics = vec![DWRITE_LINE_METRICS::default(); n as usize];
            layout.GetLineMetrics(Some(&mut metrics), &mut n)?;
            let (mut top, mut start) = (0.0, 0);
            let lines = metrics
                .iter()
                .map(|m| {
                    let line = RichLine { top, height: m.height, start, end: start + m.length as usize };
                    top += m.height;
                    start = line.end;
                    line
                })
                .collect();
            Ok(RichLayout { height: top, lines, layout })
        }
    }
}

/// Where the baseline sits when a font is centred in a line `line` tall.
fn baseline(line: f32, up: f32, down: f32) -> f32 {
    (line - up - down) / 2.0 + up
}

/// A piece of a paragraph that looks the same throughout.
pub struct RichSpan<'a> {
    pub text: &'a str,
    pub size: f32,
    pub weight: FontWeight,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub family: &'a str,
    pub color: [u8; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RichAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug)]
pub struct RichLine {
    pub top: f32,
    pub height: f32,
    /// The text it shows, the space it broke at included.
    pub start: usize,
    pub end: usize,
}

/// A paragraph laid out by `Fonts::paragraph`; x and y are from its top left.
pub struct RichLayout {
    pub height: f32,
    /// At least one.
    pub lines: Vec<RichLine>,
    pub layout: IDWriteTextLayout,
}

impl RichLayout {
    /// The line the caret before position `at` stands on, and its x.
    pub fn caret(&self, at: usize) -> (usize, f32) {
        let line = self.lines.iter().rposition(|l| l.start <= at).unwrap_or(0);
        let (mut x, mut y, mut m) = (0.0, 0.0, DWRITE_HIT_TEST_METRICS::default());
        let _ = unsafe { self.layout.HitTestTextPosition(at as u32, false, &mut x, &mut y, &mut m) };
        (line, x)
    }

    /// The position nearest `x` on a line. Never the end of a wrapped line:
    /// there the caret would show at the start of the next one.
    pub fn hit(&self, line: usize, x: f32) -> usize {
        let l = self.lines[line];
        let (mut trailing, mut inside, mut m) = (BOOL(0), BOOL(0), DWRITE_HIT_TEST_METRICS::default());
        if unsafe { self.layout.HitTestPoint(x, l.top + l.height / 2.0, &mut trailing, &mut inside, &mut m) }.is_err() {
            return l.start;
        }
        let at = (m.textPosition + if trailing.as_bool() { m.length } else { 0 }) as usize;
        if at >= l.end && line + 1 < self.lines.len() {
            return m.textPosition as usize;
        }
        at
    }

    /// What selecting `from..to` covers: line, left and right, one per line.
    pub fn selection(&self, from: usize, to: usize) -> Vec<(usize, f32, f32)> {
        if to <= from {
            return vec![];
        }
        let mut n = 0;
        let mut found = vec![DWRITE_HIT_TEST_METRICS::default(); self.lines.len()];
        unsafe {
            let ask = |found: &mut Vec<DWRITE_HIT_TEST_METRICS>, n: &mut u32| self.layout.HitTestTextRange(from as u32, (to - from) as u32, 0.0, 0.0, Some(found), n);
            if ask(&mut found, &mut n).is_err() {
                // More pieces than lines (mixed directions).
                found.resize(n as usize, Default::default());
                if ask(&mut found, &mut n).is_err() {
                    return vec![];
                }
            }
        }
        let mut out: Vec<(usize, f32, f32)> = vec![];
        for m in &found[..n as usize] {
            let line = self.lines.iter().rposition(|l| l.start <= m.textPosition as usize).unwrap_or(0);
            let (a, b) = (m.left, m.left + m.width);
            match out.last_mut().filter(|o| o.0 == line) {
                Some(o) => *o = (line, o.1.min(a), o.2.max(b)),
                None => out.push((line, a, b)),
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kerning_is_on_and_arrows_stay_as_typed() {
        let f = shared().unwrap();
        let w = |s: &str| f.line(s, 100.0, FontWeight::NORMAL).unwrap().1;
        assert!(w("AV") < w("A") + w("V") - 1.0, "kerned");
        let arrow = f.line("->", 100.0, FontWeight::NORMAL).unwrap().0;
        let mut n = 0;
        let _ = unsafe { arrow.GetClusterMetrics(None, &mut n) };
        assert_eq!(n, 2, "two characters, not one arrow");
    }
}
