//! Notes: a small word processor in the island. Each note is a list of
//! paragraphs (normal text, a heading or a list item, aligned left, centre or
//! right); every character carries its own style (bold, italic, underline,
//! strikethrough, colour, size, font). Notes live in
//! %LOCALAPPDATA%\Whisker\notes, one JSON file each, saved a moment after the
//! last change. Undo and redo are kept per note while Whisker runs.
//!
//! Drawing and the mouse are the island's (ui/island.rs); this file only
//! keeps the text right.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::core::textfield::TextField;

/// Fonts offered in the toolbar (the first is the default, bundled one).
pub const FONTS: &[&str] = &["Inter", "Segoe UI", "Georgia", "Consolas"];
/// Text sizes offered in the toolbar, in logical pixels.
pub const SIZES: &[u8] = &[10, 11, 12, 13, 14, 16, 18, 20, 24];
pub const DEFAULT_SIZE: u8 = 12;
/// Text colours (the first is the default ink).
pub const COLORS: &[([u8; 3], &str)] = &[
    ([0xF5, 0xF6, 0xF8], "Default"),
    ([0xF4, 0x72, 0x7E], "Red"),
    ([0xF5, 0xA5, 0x24], "Orange"),
    ([0xFA, 0xD2, 0x4B], "Yellow"),
    ([0x4A, 0xDE, 0x80], "Green"),
    ([0x60, 0xA5, 0xFA], "Blue"),
    ([0xB3, 0x9D, 0xFF], "Purple"),
];
/// How long after the last change a note is written to disk.
const SAVE_AFTER: Duration = Duration::from_millis(700);
/// Typing within this long of the last keystroke is undone in one step.
const UNDO_GROUP: Duration = Duration::from_millis(1200);
const UNDO_MAX: usize = 300;

fn is_false(b: &bool) -> bool {
    !*b
}
fn is_zero(n: &u8) -> bool {
    *n == 0
}

/// One character's look.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Style {
    #[serde(default, skip_serializing_if = "is_false")]
    pub b: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub i: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub u: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub s: bool,
    /// Index into COLORS; 0 = the default ink.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub color: u8,
    /// Size in logical pixels; 0 = the paragraph's own.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub size: u8,
    /// Index into FONTS; 0 = Inter.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub font: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Attr {
    Bold,
    Italic,
    Underline,
    Strike,
}

impl Style {
    fn get(&self, a: Attr) -> bool {
        match a {
            Attr::Bold => self.b,
            Attr::Italic => self.i,
            Attr::Underline => self.u,
            Attr::Strike => self.s,
        }
    }
    fn set(&mut self, a: Attr, on: bool) {
        match a {
            Attr::Bold => self.b = on,
            Attr::Italic => self.i = on,
            Attr::Underline => self.u = on,
            Attr::Strike => self.s = on,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Block {
    #[default]
    Normal,
    H1,
    H2,
    H3,
    Bullet,
    Number,
}

impl Block {
    pub fn is_list(self) -> bool {
        matches!(self, Block::Bullet | Block::Number)
    }
    pub fn is_heading(self) -> bool {
        matches!(self, Block::H1 | Block::H2 | Block::H3)
    }
    /// The text size a paragraph of this kind has unless a character says otherwise.
    pub fn size(self) -> f32 {
        match self {
            Block::H1 => 20.0,
            Block::H2 => 16.0,
            Block::H3 => 14.0,
            _ => DEFAULT_SIZE as f32,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Block::Normal | Block::Bullet | Block::Number => "Normal text",
            Block::H1 => "Heading 1",
            Block::H2 => "Heading 2",
            Block::H3 => "Heading 3",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

/// A paragraph: its characters and each one's style (same length).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "ParaDisk", into = "ParaDisk")]
pub struct Para {
    pub block: Block,
    pub align: Align,
    pub text: Vec<char>,
    pub styles: Vec<Style>,
}

/// On disk a paragraph is a list of runs of equally styled text.
#[derive(Serialize, Deserialize)]
struct ParaDisk {
    #[serde(default, skip_serializing_if = "is_normal")]
    block: Block,
    #[serde(default, skip_serializing_if = "is_left")]
    align: Align,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    runs: Vec<RunDisk>,
}
fn is_normal(b: &Block) -> bool {
    *b == Block::Normal
}
fn is_left(a: &Align) -> bool {
    *a == Align::Left
}

#[derive(Serialize, Deserialize)]
struct RunDisk {
    t: String,
    #[serde(flatten)]
    style: Style,
}

impl From<ParaDisk> for Para {
    fn from(d: ParaDisk) -> Self {
        let mut p = Para { block: d.block, align: d.align, ..Default::default() };
        for r in d.runs {
            for ch in r.t.chars().filter(|c| *c != '\n' && *c != '\r') {
                p.text.push(ch);
                p.styles.push(r.style);
            }
        }
        p
    }
}

impl From<Para> for ParaDisk {
    fn from(p: Para) -> Self {
        let runs = p.runs().into_iter().map(|(t, style)| RunDisk { t, style }).collect();
        ParaDisk { block: p.block, align: p.align, runs }
    }
}

impl Para {
    pub fn new(block: Block, align: Align) -> Self {
        Self { block, align, text: vec![], styles: vec![] }
    }

    pub fn len(&self) -> usize {
        self.text.len()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn string(&self) -> String {
        self.text.iter().collect()
    }

    /// Runs of equally styled text, in order.
    pub fn runs(&self) -> Vec<(String, Style)> {
        let mut out: Vec<(String, Style)> = vec![];
        for (ch, st) in self.text.iter().zip(&self.styles) {
            match out.last_mut() {
                Some((t, s)) if s == st => t.push(*ch),
                _ => out.push((ch.to_string(), *st)),
            }
        }
        out
    }
}

/// A place in a note: paragraph, then character within it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Pos {
    pub p: usize,
    pub c: usize,
}

impl Pos {
    pub fn new(p: usize, c: usize) -> Self {
        Self { p, c }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Doc {
    pub id: u64,
    /// The name given by the user; empty: the first line names the note.
    #[serde(default)]
    pub title: String,
    pub created_ms: u64,
    pub modified_ms: u64,
    #[serde(default)]
    pub pinned: bool,
    /// When it went to the trash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trashed_ms: Option<u64>,
    pub paras: Vec<Para>,
}

impl Doc {
    pub fn new(id: u64, now_ms: u64) -> Self {
        Self { id, title: String::new(), created_ms: now_ms, modified_ms: now_ms, pinned: false, trashed_ms: None, paras: vec![Para::default()] }
    }

    /// The name shown on tabs and in the list (None: untitled and empty).
    pub fn name(&self) -> Option<String> {
        let t = self.title.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
        let first = self.paras.iter().map(|p| p.string()).find(|s| !s.trim().is_empty())?;
        Some(first.trim().chars().take(80).collect())
    }

    pub fn plain_text(&self) -> String {
        let mut n = 0;
        self.paras
            .iter()
            .map(|p| {
                let prefix = match p.block {
                    Block::Bullet => "• ".to_string(),
                    Block::Number => {
                        n += 1;
                        format!("{n}. ")
                    }
                    _ => String::new(),
                };
                if p.block != Block::Number {
                    n = 0;
                }
                prefix + &p.string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn words(&self) -> usize {
        self.paras.iter().map(|p| p.string().split_whitespace().count()).sum()
    }

    /// Does the note mention `q` (lower case) in its name or text?
    pub fn matches(&self, q: &str) -> bool {
        q.is_empty() || self.name().unwrap_or_default().to_lowercase().contains(q) || self.paras.iter().any(|p| p.string().to_lowercase().contains(q))
    }

    /// The number a numbered paragraph shows (1, 2, 3… restarting after any other paragraph).
    pub fn number_of(&self, p: usize) -> usize {
        let mut n = 0;
        for q in (0..=p).rev() {
            if self.paras[q].block != Block::Number {
                break;
            }
            n += 1;
        }
        n
    }
}

/// How a note was. Paragraphs that did not change are shared with the step
/// before, so a long history of a long note stays small.
#[derive(Clone)]
struct Snap {
    paras: Vec<Arc<Para>>,
    caret: Pos,
    anchor: Pos,
}

impl Snap {
    fn take(paras: &[Para], caret: Pos, anchor: Pos, before: Option<&Snap>) -> Self {
        let old = before.map_or(&[][..], |s| &s.paras);
        let share = |(i, p): (usize, &Para)| {
            // At the same place counted from the start, or from the end.
            let from_end = (i + old.len()).checked_sub(paras.len());
            let same = [Some(i), from_end].into_iter().flatten().filter_map(|j| old.get(j)).find(|q| ***q == *p);
            same.cloned().unwrap_or_else(|| Arc::new(p.clone()))
        };
        Self { paras: paras.iter().enumerate().map(share).collect(), caret, anchor }
    }

    fn put_back(self, paras: &mut Vec<Para>) -> (Pos, Pos) {
        *paras = self.paras.into_iter().map(Arc::unwrap_or_clone).collect();
        (self.caret, self.anchor)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum EditKind {
    Typing,
    Deleting,
    Other,
}

/// The caret, the selection and the undo history of one open note.
#[derive(Clone, Default)]
pub struct Editor {
    pub caret: Pos,
    /// The other end of the selection (== caret: nothing selected).
    pub anchor: Pos,
    /// What the next typed character looks like.
    pub typing: Style,
    /// The x the caret aims for going up and down (logical pixels).
    pub goal_x: Option<f32>,
    undo: Vec<Snap>,
    redo: Vec<Snap>,
    last: Option<(EditKind, Instant)>,
}

impl Editor {
    pub fn sel(&self) -> (Pos, Pos) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    pub fn has_sel(&self) -> bool {
        self.caret != self.anchor
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Before a change: remember how things were (typing in a row is one step).
    fn checkpoint(&mut self, paras: &[Para], kind: EditKind, now: Instant) {
        let grouped = kind != EditKind::Other
            && !self.has_sel()
            && self.last.is_some_and(|(k, at)| k == kind && now.duration_since(at) < UNDO_GROUP);
        self.last = Some((kind, now));
        self.redo.clear();
        if grouped {
            return;
        }
        self.undo.push(Snap::take(paras, self.caret, self.anchor, self.undo.last()));
        if self.undo.len() > UNDO_MAX {
            self.undo.remove(0);
        }
    }

    pub fn undo(&mut self, paras: &mut Vec<Para>) -> bool {
        let Some(s) = self.undo.pop() else { return false };
        self.redo.push(Snap::take(paras, self.caret, self.anchor, Some(&s)));
        (self.caret, self.anchor) = s.put_back(paras);
        self.last = None;
        self.clamp(paras);
        self.pick_up_style(paras);
        true
    }

    pub fn redo(&mut self, paras: &mut Vec<Para>) -> bool {
        let Some(s) = self.redo.pop() else { return false };
        self.undo.push(Snap::take(paras, self.caret, self.anchor, Some(&s)));
        (self.caret, self.anchor) = s.put_back(paras);
        self.last = None;
        self.clamp(paras);
        self.pick_up_style(paras);
        true
    }

    fn clamp(&mut self, paras: &[Para]) {
        let fix = |pos: Pos| {
            let p = pos.p.min(paras.len() - 1);
            Pos::new(p, pos.c.min(paras[p].len()))
        };
        self.caret = fix(self.caret);
        self.anchor = fix(self.anchor);
    }

    /// The typing style follows the character before the caret.
    pub fn pick_up_style(&mut self, paras: &[Para]) {
        let para = &paras[self.caret.p];
        let at = if self.caret.c > 0 { Some(self.caret.c - 1) } else if !para.is_empty() { Some(0) } else { None };
        if let Some(i) = at {
            self.typing = para.styles[i];
        }
    }

    /// The style the toolbar shows: the selection's first character, or the typing style.
    pub fn shown_style(&self, paras: &[Para]) -> Style {
        if self.has_sel() {
            let (a, _) = self.sel();
            if let Some(s) = paras[a.p].styles.get(a.c) {
                return *s;
            }
        }
        self.typing
    }

    // ── Moving ──────────────────────────────────────────────────────────────

    /// Puts the caret at `pos`; `extend` keeps the selection's other end.
    pub fn move_to(&mut self, paras: &[Para], pos: Pos, extend: bool) {
        self.caret = pos;
        if !extend {
            self.anchor = pos;
        }
        self.clamp(paras);
        self.last = None;
        self.pick_up_style(paras);
    }

    pub fn left(&mut self, paras: &[Para], word: bool, extend: bool) {
        self.goal_x = None;
        if self.has_sel() && !extend {
            let (a, _) = self.sel();
            return self.move_to(paras, a, false);
        }
        let to = if word { word_left(paras, self.caret) } else { step_left(paras, self.caret) };
        self.move_to(paras, to, extend);
    }

    pub fn right(&mut self, paras: &[Para], word: bool, extend: bool) {
        self.goal_x = None;
        if self.has_sel() && !extend {
            let (_, b) = self.sel();
            return self.move_to(paras, b, false);
        }
        let to = if word { word_right(paras, self.caret) } else { step_right(paras, self.caret) };
        self.move_to(paras, to, extend);
    }

    pub fn select_all(&mut self, paras: &[Para]) {
        self.anchor = Pos::new(0, 0);
        let p = paras.len() - 1;
        self.caret = Pos::new(p, paras[p].len());
        self.last = None;
    }

    /// The word under `pos` (a double click).
    pub fn select_word(&mut self, paras: &[Para], pos: Pos) {
        let t = &paras[pos.p].text;
        let kind = |c: char| if c.is_alphanumeric() || c == '_' { 1 } else if c.is_whitespace() { 0 } else { 2 };
        let at = pos.c.min(t.len().saturating_sub(1));
        if t.is_empty() {
            return self.move_to(paras, pos, false);
        }
        let k = kind(t[at]);
        let mut a = at;
        while a > 0 && kind(t[a - 1]) == k {
            a -= 1;
        }
        let mut b = at;
        while b < t.len() && kind(t[b]) == k {
            b += 1;
        }
        self.anchor = Pos::new(pos.p, a);
        self.caret = Pos::new(pos.p, b);
        self.last = None;
    }

    /// The whole paragraph (a triple click).
    pub fn select_para(&mut self, paras: &[Para], p: usize) {
        self.anchor = Pos::new(p, 0);
        self.caret = Pos::new(p, paras[p].len());
        self.last = None;
    }

    pub fn selected_text(&self, paras: &[Para]) -> String {
        let (a, b) = self.sel();
        let mut out = String::new();
        for (p, para) in paras.iter().enumerate().take(b.p + 1).skip(a.p) {
            let t = &para.text;
            let from = if p == a.p { a.c } else { 0 };
            let to = if p == b.p { b.c } else { t.len() };
            out.extend(&t[from.min(t.len())..to.min(t.len())]);
            if p != b.p {
                out.push('\n');
            }
        }
        out
    }

    // ── Editing ─────────────────────────────────────────────────────────────

    /// Removes the selection (no checkpoint); true if there was one.
    fn cut_sel(&mut self, paras: &mut Vec<Para>) -> bool {
        if !self.has_sel() {
            return false;
        }
        let (a, b) = self.sel();
        if a.p == b.p {
            paras[a.p].text.drain(a.c..b.c);
            paras[a.p].styles.drain(a.c..b.c);
        } else {
            let tail_t: Vec<char> = paras[b.p].text[b.c..].to_vec();
            let tail_s: Vec<Style> = paras[b.p].styles[b.c..].to_vec();
            let first = &mut paras[a.p];
            first.text.truncate(a.c);
            first.styles.truncate(a.c);
            first.text.extend(tail_t);
            first.styles.extend(tail_s);
            paras.drain(a.p + 1..=b.p);
        }
        self.caret = a;
        self.anchor = a;
        true
    }

    /// Typed or pasted text at the caret, over the selection. Line breaks
    /// start new paragraphs.
    pub fn insert(&mut self, paras: &mut Vec<Para>, s: &str, now: Instant) {
        let s = s.replace("\r\n", "\n").replace('\r', "\n").replace('\t', "    ");
        let s: String = s.chars().filter(|c| *c == '\n' || !c.is_control()).collect();
        if s.is_empty() {
            return;
        }
        let single = s.chars().count() == 1 && s != "\n";
        self.checkpoint(paras, if single { EditKind::Typing } else { EditKind::Other }, now);
        if self.has_sel() {
            // What is typed over a selection takes the selection's look.
            let (a, _) = self.sel();
            if let Some(st) = paras[a.p].styles.get(a.c) {
                self.typing = *st;
            }
        }
        self.cut_sel(paras);
        let style = self.typing;
        for ch in s.chars() {
            if ch == '\n' {
                self.split_at_caret(paras);
            } else {
                let Pos { p, c } = self.caret;
                paras[p].text.insert(c, ch);
                paras[p].styles.insert(c, style);
                self.caret.c += 1;
            }
        }
        self.anchor = self.caret;
        self.typing = style;
    }

    /// Enter: a new paragraph. An empty list item leaves the list instead.
    pub fn enter(&mut self, paras: &mut Vec<Para>, now: Instant) {
        self.checkpoint(paras, EditKind::Other, now);
        self.cut_sel(paras);
        let cur = &mut paras[self.caret.p];
        if cur.block.is_list() && cur.is_empty() {
            cur.block = Block::Normal;
            return;
        }
        self.split_at_caret(paras);
        self.anchor = self.caret;
    }

    fn split_at_caret(&mut self, paras: &mut Vec<Para>) {
        let Pos { p, c } = self.caret;
        let cur = &mut paras[p];
        let rest_t = cur.text.split_off(c);
        let rest_s = cur.styles.split_off(c);
        // After a heading comes normal text; a list goes on.
        let block = if cur.block.is_heading() { Block::Normal } else { cur.block };
        let mut next = Para::new(block, cur.align);
        // Splitting at the very start of a heading keeps the heading below.
        if c == 0 && cur.block.is_heading() {
            next.block = cur.block;
            cur.block = Block::Normal;
        }
        next.text = rest_t;
        next.styles = rest_s;
        paras.insert(p + 1, next);
        self.caret = Pos::new(p + 1, 0);
    }

    /// Backspace (Ctrl: the word before).
    pub fn backspace(&mut self, paras: &mut Vec<Para>, word: bool, now: Instant) {
        if self.has_sel() {
            self.checkpoint(paras, EditKind::Other, now);
            self.cut_sel(paras);
            return;
        }
        let Pos { p, c } = self.caret;
        if c == 0 {
            // At a list item's or heading's start: back to normal text first.
            if paras[p].block != Block::Normal {
                self.checkpoint(paras, EditKind::Other, now);
                paras[p].block = Block::Normal;
                return;
            }
            if p == 0 {
                return;
            }
            self.checkpoint(paras, EditKind::Other, now);
            let cur = paras.remove(p);
            let prev = &mut paras[p - 1];
            let at = prev.len();
            prev.text.extend(cur.text);
            prev.styles.extend(cur.styles);
            self.caret = Pos::new(p - 1, at);
            self.anchor = self.caret;
            return;
        }
        self.checkpoint(paras, EditKind::Deleting, now);
        let from = if word { word_left(paras, self.caret).c } else { c - 1 };
        paras[p].text.drain(from..c);
        paras[p].styles.drain(from..c);
        self.caret.c = from;
        self.anchor = self.caret;
        self.pick_up_style(paras);
    }

    /// Delete (Ctrl: the word after).
    pub fn delete(&mut self, paras: &mut Vec<Para>, word: bool, now: Instant) {
        if self.has_sel() {
            self.checkpoint(paras, EditKind::Other, now);
            self.cut_sel(paras);
            return;
        }
        let Pos { p, c } = self.caret;
        if c >= paras[p].len() {
            if p + 1 >= paras.len() {
                return;
            }
            self.checkpoint(paras, EditKind::Other, now);
            let next = paras.remove(p + 1);
            paras[p].text.extend(next.text);
            paras[p].styles.extend(next.styles);
            return;
        }
        self.checkpoint(paras, EditKind::Deleting, now);
        let to = if word { word_right(paras, self.caret).c.max(c + 1) } else { c + 1 };
        paras[p].text.drain(c..to);
        paras[p].styles.drain(c..to);
    }

    /// Removes the selection (Ctrl+X after the text is copied).
    pub fn delete_selection(&mut self, paras: &mut Vec<Para>, now: Instant) {
        if self.has_sel() {
            self.checkpoint(paras, EditKind::Other, now);
            self.cut_sel(paras);
        }
    }

    /// Changes every selected character's style with `f`; without a
    /// selection, the style of what is typed next.
    fn restyle(&mut self, paras: &mut [Para], now: Instant, f: impl Fn(&mut Style)) {
        if !self.has_sel() {
            f(&mut self.typing);
            return;
        }
        self.checkpoint(paras, EditKind::Other, now);
        let (a, b) = self.sel();
        for (p, para) in paras.iter_mut().enumerate().take(b.p + 1).skip(a.p) {
            let n = para.len();
            let from = if p == a.p { a.c } else { 0 };
            let to = if p == b.p { b.c } else { n };
            for s in &mut para.styles[from.min(n)..to.min(n)] {
                f(s);
            }
        }
        self.last = None;
    }

    /// Bold, italic…: on for all, unless all already have it.
    pub fn toggle(&mut self, paras: &mut [Para], attr: Attr, now: Instant) {
        let on = if self.has_sel() {
            let (a, b) = self.sel();
            let mut all = true;
            for (p, para) in paras.iter().enumerate().take(b.p + 1).skip(a.p) {
                let n = para.len();
                let from = if p == a.p { a.c } else { 0 };
                let to = if p == b.p { b.c } else { n };
                all &= para.styles[from.min(n)..to.min(n)].iter().all(|s| s.get(attr));
            }
            !all
        } else {
            !self.typing.get(attr)
        };
        self.restyle(paras, now, |s| s.set(attr, on));
    }

    pub fn set_color(&mut self, paras: &mut [Para], color: u8, now: Instant) {
        self.restyle(paras, now, |s| s.color = color);
    }

    pub fn set_size(&mut self, paras: &mut [Para], size: u8, now: Instant) {
        self.restyle(paras, now, |s| s.size = size);
    }

    pub fn set_font(&mut self, paras: &mut [Para], font: u8, now: Instant) {
        self.restyle(paras, now, |s| s.font = font);
    }

    /// Normal text, a heading, a list. The same list again turns it off.
    pub fn set_block(&mut self, paras: &mut [Para], block: Block, now: Instant) {
        self.checkpoint(paras, EditKind::Other, now);
        let (a, b) = self.sel();
        let all = (a.p..=b.p).all(|p| paras[p].block == block);
        let to = if all && block.is_list() { Block::Normal } else { block };
        for para in &mut paras[a.p..=b.p] {
            para.block = to;
        }
        self.last = None;
    }

    pub fn set_align(&mut self, paras: &mut [Para], align: Align, now: Instant) {
        self.checkpoint(paras, EditKind::Other, now);
        let (a, b) = self.sel();
        for para in &mut paras[a.p..=b.p] {
            para.align = align;
        }
        self.last = None;
    }
}

fn step_left(paras: &[Para], pos: Pos) -> Pos {
    if pos.c > 0 {
        Pos::new(pos.p, pos.c - 1)
    } else if pos.p > 0 {
        Pos::new(pos.p - 1, paras[pos.p - 1].len())
    } else {
        pos
    }
}

fn step_right(paras: &[Para], pos: Pos) -> Pos {
    if pos.c < paras[pos.p].len() {
        Pos::new(pos.p, pos.c + 1)
    } else if pos.p + 1 < paras.len() {
        Pos::new(pos.p + 1, 0)
    } else {
        pos
    }
}

/// The start of the word before `pos` (Ctrl+←).
pub fn word_left(paras: &[Para], pos: Pos) -> Pos {
    if pos.c == 0 {
        return step_left(paras, pos);
    }
    let t = &paras[pos.p].text;
    let mut i = pos.c;
    while i > 0 && t[i - 1].is_whitespace() {
        i -= 1;
    }
    while i > 0 && !t[i - 1].is_whitespace() {
        i -= 1;
    }
    Pos::new(pos.p, i)
}

/// The start of the next word (Ctrl+→).
pub fn word_right(paras: &[Para], pos: Pos) -> Pos {
    let t = &paras[pos.p].text;
    if pos.c >= t.len() {
        return step_right(paras, pos);
    }
    let mut i = pos.c;
    while i < t.len() && !t[i].is_whitespace() {
        i += 1;
    }
    while i < t.len() && t[i].is_whitespace() {
        i += 1;
    }
    Pos::new(pos.p, i)
}

/// Which part of the Notes view has the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Focus {
    #[default]
    None,
    Editor,
    Search,
    Rename,
}

/// A toolbar dropdown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Menu {
    Block,
    Font,
    Size,
    Color,
    More,
}

#[derive(Serialize, Deserialize, Default)]
struct Session {
    #[serde(default)]
    tabs: Vec<u64>,
    #[serde(default)]
    active: Option<u64>,
    #[serde(default)]
    maximized: bool,
}

/// Every note, the open tabs, and the Notes view's own state.
#[derive(Default)]
pub struct Notes {
    pub docs: Vec<Doc>,
    pub editors: HashMap<u64, Editor>,
    pub tabs: Vec<u64>,
    pub active: Option<u64>,
    /// Where notes are kept (None: in memory only — tests, the snapshot).
    pub dir: Option<PathBuf>,
    /// Notes changed since they were last written, and when the last change was.
    dirty: HashSet<u64>,
    changed_at: Option<Instant>,
    /// Each note's size on disk, in bytes.
    pub sizes: HashMap<u64, usize>,
    pub focus: Focus,
    pub search: TextField,
    /// The note being renamed and its name so far.
    pub rename: Option<(u64, TextField)>,
    pub show_trash: bool,
    pub menu: Option<Menu>,
    /// The bigger island.
    pub maximized: bool,
    /// What just happened, for the status line (text, is an error).
    pub status: Option<(String, bool)>,
    /// "Delete forever" armed for this note (a second click within 3 s deletes).
    pub delete_armed: Option<(u64, Instant)>,
    /// A write failed: the status line says so until one works.
    pub save_failed: bool,
    next_id: u64,
}

pub fn default_dir() -> PathBuf {
    crate::platform::win::local_dir().join("notes")
}

impl Notes {
    pub fn new() -> Self {
        Self { search: TextField::new(80), next_id: 1, ..Default::default() }
    }

    pub fn load(dir: PathBuf) -> Self {
        let mut n = Self::new();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for e in entries.flatten() {
                let path = e.path();
                let is_note = path.extension().is_some_and(|x| x == "json") && path.file_stem().is_some_and(|s| s.to_string_lossy().starts_with("note-"));
                if !is_note {
                    continue;
                }
                match std::fs::read(&path).map(|b| (b.len(), serde_json::from_slice::<Doc>(&b))) {
                    Ok((len, Ok(mut d))) => {
                        if d.paras.is_empty() {
                            d.paras.push(Para::default());
                        }
                        n.sizes.insert(d.id, len);
                        n.docs.push(d);
                    }
                    Ok((_, Err(err))) => crate::core::log::line(format!("note {}: {err}", path.display())),
                    Err(err) => crate::core::log::line(format!("note {}: {err}", path.display())),
                }
            }
        }
        n.next_id = n.docs.iter().map(|d| d.id).max().unwrap_or(0) + 1;
        if let Some(s) = std::fs::read(dir.join("session.json")).ok().and_then(|b| serde_json::from_slice::<Session>(&b).ok()) {
            n.tabs = s.tabs.into_iter().filter(|id| n.docs.iter().any(|d| d.id == *id && d.trashed_ms.is_none())).collect();
            n.active = s.active.filter(|a| n.tabs.contains(a)).or(n.tabs.first().copied());
            n.maximized = s.maximized;
        }
        n.dir = Some(dir);
        n
    }

    pub fn doc(&self, id: u64) -> Option<&Doc> {
        self.docs.iter().find(|d| d.id == id)
    }

    fn doc_mut(&mut self, id: u64) -> Option<&mut Doc> {
        self.docs.iter_mut().find(|d| d.id == id)
    }

    pub fn active_doc(&self) -> Option<&Doc> {
        self.active.and_then(|id| self.doc(id))
    }

    /// A note's caret and history (a fresh one until it is first clicked).
    pub fn editor(&self, id: u64) -> &Editor {
        static FRESH: LazyLock<Editor> = LazyLock::new(Editor::default);
        self.editors.get(&id).unwrap_or(&FRESH)
    }

    /// The open note and its editor, to change it. Marks it changed.
    pub fn edit(&mut self, now: Instant) -> Option<(&mut Vec<Para>, &mut Editor)> {
        let id = self.active?;
        let doc = self.docs.iter_mut().find(|d| d.id == id)?;
        self.dirty.insert(id);
        self.changed_at = Some(now);
        doc.modified_ms = now_ms();
        let ed = self.editors.entry(id).or_default();
        Some((&mut doc.paras, ed))
    }

    /// The open note and its editor, for moving the caret (nothing changes).
    pub fn view(&mut self) -> Option<(&Vec<Para>, &mut Editor)> {
        let id = self.active?;
        let doc = self.docs.iter().find(|d| d.id == id)?;
        let ed = self.editors.entry(id).or_default();
        Some((&doc.paras, ed))
    }

    /// The list on the left: matching notes (or the trash), pinned first, newest first.
    pub fn listed(&self) -> Vec<&Doc> {
        let q = self.search.text.trim().to_lowercase();
        let mut v: Vec<&Doc> = self.docs.iter().filter(|d| d.trashed_ms.is_some() == self.show_trash && d.matches(&q)).collect();
        v.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.modified_ms.cmp(&a.modified_ms)));
        v
    }

    pub fn trash_count(&self) -> usize {
        self.docs.iter().filter(|d| d.trashed_ms.is_some()).count()
    }

    /// A new, empty note, opened in a new tab.
    pub fn create(&mut self, now: Instant) -> u64 {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        self.docs.push(Doc::new(id, now_ms()));
        self.show_trash = false;
        self.open(id);
        self.dirty.insert(id);
        self.changed_at = Some(now);
        id
    }

    /// Shows a note in its tab (a new tab if it has none).
    pub fn open(&mut self, id: u64) {
        if self.doc(id).is_none_or(|d| d.trashed_ms.is_some()) {
            return;
        }
        if !self.tabs.contains(&id) {
            // A new tab goes right after the one on screen.
            let at = self.active.and_then(|a| self.tabs.iter().position(|t| *t == a)).map_or(self.tabs.len(), |i| i + 1);
            self.tabs.insert(at, id);
        }
        self.active = Some(id);
        self.menu = None;
        self.editors.entry(id).or_default();
        self.save_session();
    }

    pub fn close_tab(&mut self, id: u64) {
        let Some(i) = self.tabs.iter().position(|t| *t == id) else { return };
        self.tabs.remove(i);
        if self.active == Some(id) {
            self.active = self.tabs.get(i).or(self.tabs.get(i.wrapping_sub(1))).copied();
        }
        if self.rename.as_ref().is_some_and(|(r, _)| *r == id) {
            self.rename = None;
        }
        self.menu = None;
        self.save_session();
    }

    /// The tab after (or before) the one on screen.
    pub fn cycle_tab(&mut self, step: i32) {
        let n = self.tabs.len() as i32;
        if n == 0 {
            return;
        }
        let i = self.active.and_then(|a| self.tabs.iter().position(|t| *t == a)).unwrap_or(0) as i32;
        self.active = Some(self.tabs[(i + step).rem_euclid(n) as usize]);
        self.save_session();
    }

    pub fn toggle_pin(&mut self, id: u64) {
        if let Some(d) = self.doc_mut(id) {
            d.pinned = !d.pinned;
            self.dirty.insert(id);
            self.flush();
        }
    }

    pub fn trash(&mut self, id: u64) {
        if let Some(d) = self.doc_mut(id) {
            d.trashed_ms = Some(now_ms());
            d.pinned = false;
            self.dirty.insert(id);
            self.close_tab(id);
            self.flush();
        }
    }

    pub fn restore(&mut self, id: u64) {
        if let Some(d) = self.doc_mut(id) {
            d.trashed_ms = None;
            self.dirty.insert(id);
            self.flush();
        }
    }

    /// Gone for good: the file too.
    pub fn delete_forever(&mut self, id: u64) {
        self.close_tab(id);
        self.docs.retain(|d| d.id != id);
        self.editors.remove(&id);
        self.dirty.remove(&id);
        self.sizes.remove(&id);
        if let Some(dir) = &self.dir {
            let _ = std::fs::remove_file(dir.join(file_name(id)));
        }
    }

    pub fn start_rename(&mut self, id: u64) {
        let Some(d) = self.doc(id) else { return };
        let mut f = TextField::new(80);
        f.set(&d.name().unwrap_or_default());
        self.rename = Some((id, f));
        self.focus = Focus::Rename;
        self.menu = None;
    }

    /// Enter on the name field: keep it (an empty name goes back to the first line).
    pub fn commit_rename(&mut self) {
        let Some((id, f)) = self.rename.take() else { return };
        let name = f.text.trim().to_string();
        if let Some(d) = self.doc_mut(id) {
            if d.name().as_deref() != Some(name.as_str()) || name.is_empty() {
                d.title = name;
                d.modified_ms = now_ms();
                self.dirty.insert(id);
                self.flush();
            }
        }
        self.focus = Focus::Editor;
    }

    pub fn cancel_rename(&mut self) {
        self.rename = None;
        self.focus = Focus::Editor;
    }

    /// Bytes the open note takes on disk (estimated until it is written).
    pub fn size_of(&self, id: u64) -> usize {
        if !self.dirty.contains(&id) {
            if let Some(n) = self.sizes.get(&id) {
                return *n;
            }
        }
        self.doc(id).and_then(|d| serde_json::to_vec(d).ok()).map_or(0, |v| v.len())
    }

    /// Something is waiting to be written.
    pub fn pending(&self) -> bool {
        !self.dirty.is_empty()
    }

    /// Writes the changed notes once typing has paused. True if it wrote.
    pub fn autosave(&mut self, now: Instant) -> bool {
        if self.dirty.is_empty() || self.changed_at.is_some_and(|t| now.duration_since(t) < SAVE_AFTER) {
            return false;
        }
        self.flush();
        true
    }

    /// Writes every changed note now (folding, quitting).
    pub fn flush(&mut self) {
        let Some(dir) = self.dir.clone() else {
            self.dirty.clear();
            return;
        };
        if let Err(e) = std::fs::create_dir_all(&dir) {
            crate::core::log::line(format!("notes dir: {e}"));
            self.save_failed = true;
            return;
        }
        let mut failed = false;
        for id in std::mem::take(&mut self.dirty) {
            let Some(d) = self.doc(id) else { continue };
            let write = || -> std::io::Result<usize> {
                let bytes = serde_json::to_vec_pretty(d).map_err(std::io::Error::other)?;
                let tmp = dir.join(format!("{}.tmp", file_name(id)));
                std::fs::write(&tmp, &bytes)?;
                std::fs::rename(&tmp, dir.join(file_name(id)))?;
                Ok(bytes.len())
            };
            match write() {
                Ok(n) => {
                    self.sizes.insert(id, n);
                }
                Err(e) => {
                    crate::core::log::line(format!("note save: {e}"));
                    self.dirty.insert(id);
                    failed = true;
                }
            }
        }
        self.save_failed = failed;
        self.save_session();
    }

    fn save_session(&self) {
        let Some(dir) = &self.dir else { return };
        let s = Session { tabs: self.tabs.clone(), active: self.active, maximized: self.maximized };
        if let Ok(bytes) = serde_json::to_vec(&s) {
            let _ = std::fs::create_dir_all(dir);
            let _ = std::fs::write(dir.join("session.json"), bytes);
        }
    }

    pub fn set_maximized(&mut self, on: bool) {
        self.maximized = on;
        self.save_session();
    }
}

fn file_name(id: u64) -> String {
    format!("note-{id}.json")
}

pub fn now_ms() -> u64 {
    crate::core::clips::now_ms()
}

/// Days since 1970-01-01 → (year, month, day) (Howard Hinnant's algorithm).
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The local time zone's offset from UTC, in ms (from Windows' local clock).
fn utc_offset_ms() -> i64 {
    let l = crate::core::clock::now();
    let local_s = days_from_civil(l.year as i64, l.month as u32, l.day as u32) * 86_400 + l.hour as i64 * 3600 + l.minute as i64 * 60 + l.second as i64;
    let utc_s = (now_ms() / 1000) as i64;
    // To the quarter hour: the two clocks are read a moment apart.
    ((local_s - utc_s) as f64 / 900.0).round() as i64 * 900_000
}

/// "17 Dec 2026" ("17 Des 2026" in Indonesian), in local time.
pub fn date_label(ms: u64) -> String {
    let days = (ms as i64 + utc_offset_ms()).div_euclid(86_400_000);
    let (y, m, d) = civil_from_days(days);
    const EN: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    const ID: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "Mei", "Jun", "Jul", "Agu", "Sep", "Okt", "Nov", "Des"];
    let names = if crate::core::i18n::language() == crate::core::i18n::Lang::Id { ID } else { EN };
    format!("{d} {} {y}", names[(m - 1) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(lines: &[&str]) -> Vec<Para> {
        lines
            .iter()
            .map(|l| {
                let text: Vec<char> = l.chars().collect();
                Para { styles: vec![Style::default(); text.len()], text, ..Default::default() }
            })
            .collect()
    }

    fn texts(p: &[Para]) -> Vec<String> {
        p.iter().map(|p| p.string()).collect()
    }

    #[test]
    fn typing_enter_and_backspace() {
        let now = Instant::now();
        let mut paras = vec![Para::default()];
        let mut e = Editor::default();
        e.insert(&mut paras, "Halo dunia", now);
        e.move_to(&paras, Pos::new(0, 4), false);
        e.enter(&mut paras, now);
        assert_eq!(texts(&paras), ["Halo", " dunia"]);
        assert_eq!(e.caret, Pos::new(1, 0));
        e.backspace(&mut paras, false, now);
        assert_eq!(texts(&paras), ["Halo dunia"]);
        assert_eq!(e.caret, Pos::new(0, 4));
        e.insert(&mut paras, "a\r\nb", now);
        assert_eq!(texts(&paras), ["Haloa", "b dunia"]);
        e.move_to(&paras, Pos::new(1, 7), false);
        e.backspace(&mut paras, true, now);
        assert_eq!(texts(&paras), ["Haloa", "b "]);
    }

    #[test]
    fn selection_replace_and_multi_paragraph_delete() {
        let now = Instant::now();
        let mut paras = doc(&["satu dua", "tiga", "empat lima"]);
        let mut e = Editor::default();
        e.move_to(&paras, Pos::new(0, 5), false);
        e.move_to(&paras, Pos::new(2, 6), true);
        assert_eq!(e.selected_text(&paras), "dua\ntiga\nempat ");
        e.insert(&mut paras, "X", now);
        assert_eq!(texts(&paras), ["satu Xlima"]);
        e.select_word(&paras, Pos::new(0, 7));
        assert_eq!(e.selected_text(&paras), "Xlima");
        e.delete(&mut paras, false, now);
        assert_eq!(texts(&paras), ["satu "]);
    }

    #[test]
    fn styles_toggle_and_typing_follows() {
        let now = Instant::now();
        let mut paras = doc(&["tebal miring"]);
        let mut e = Editor::default();
        e.move_to(&paras, Pos::new(0, 0), false);
        e.move_to(&paras, Pos::new(0, 5), true);
        e.toggle(&mut paras, Attr::Bold, now);
        assert!(paras[0].styles[..5].iter().all(|s| s.b));
        assert!(!paras[0].styles[5].b);
        // Partly bold → all bold; all bold → none.
        e.move_to(&paras, Pos::new(0, 3), false);
        e.move_to(&paras, Pos::new(0, 8), true);
        e.toggle(&mut paras, Attr::Bold, now);
        assert!(paras[0].styles[..8].iter().all(|s| s.b));
        e.toggle(&mut paras, Attr::Bold, now);
        assert!(paras[0].styles[3..8].iter().all(|s| !s.b));
        // No selection: what is typed next.
        e.move_to(&paras, Pos::new(0, 12), false);
        e.toggle(&mut paras, Attr::Italic, now);
        e.insert(&mut paras, "!", now);
        assert!(paras[0].styles[12].i);
        // Typing after a bold character is bold.
        e.move_to(&paras, Pos::new(0, 2), false);
        e.insert(&mut paras, "z", now);
        assert!(paras[0].styles[2].b);
        assert_eq!(paras[0].runs().len(), 3, "bold, plain, italic");
    }

    #[test]
    fn lists_and_headings() {
        let now = Instant::now();
        let mut paras = doc(&["Judul", "a", "b"]);
        let mut e = Editor::default();
        e.set_block(&mut paras, Block::H1, now);
        e.move_to(&paras, Pos::new(0, 5), false);
        e.enter(&mut paras, now);
        assert_eq!(paras[1].block, Block::Normal, "after a heading comes normal text");
        e.move_to(&paras, Pos::new(2, 0), false);
        e.move_to(&paras, Pos::new(3, 1), true);
        e.set_block(&mut paras, Block::Number, now);
        let d = Doc { paras: paras.clone(), ..Doc::new(1, 0) };
        assert_eq!((d.number_of(2), d.number_of(3)), (1, 2));
        e.move_to(&paras, Pos::new(3, 1), false);
        e.enter(&mut paras, now);
        assert_eq!(paras[4].block, Block::Number, "the list goes on");
        e.enter(&mut paras, now);
        assert_eq!(paras[4].block, Block::Normal, "Enter on an empty item leaves the list");
        assert_eq!(paras.len(), 5);
        // The same list again turns it off.
        e.move_to(&paras, Pos::new(2, 0), false);
        e.move_to(&paras, Pos::new(3, 0), true);
        e.set_block(&mut paras, Block::Number, now);
        assert_eq!(paras[2].block, Block::Normal);
        // Backspace at a heading's start makes it normal text first.
        e.move_to(&paras, Pos::new(0, 0), false);
        e.backspace(&mut paras, false, now);
        assert_eq!(paras[0].block, Block::Normal);
        e.set_align(&mut paras, Align::Center, now);
        assert_eq!(paras[0].align, Align::Center);
    }

    #[test]
    fn undo_groups_typing_and_redo_comes_back() {
        let t0 = Instant::now();
        let mut paras = vec![Para::default()];
        let mut e = Editor::default();
        for (i, ch) in "abc".chars().enumerate() {
            e.insert(&mut paras, &ch.to_string(), t0 + Duration::from_millis(100 * i as u64));
        }
        let later = t0 + Duration::from_secs(5);
        e.insert(&mut paras, "d", later);
        assert_eq!(texts(&paras), ["abcd"]);
        assert!(e.undo(&mut paras));
        assert_eq!(texts(&paras), ["abc"]);
        assert!(e.undo(&mut paras));
        assert_eq!(texts(&paras), [""]);
        assert!(!e.undo(&mut paras));
        assert!(e.redo(&mut paras));
        assert_eq!(texts(&paras), ["abc"]);
        assert_eq!(e.caret, Pos::new(0, 3));
        // A new change drops what could be redone.
        e.insert(&mut paras, "x", later + Duration::from_secs(5));
        assert!(!e.can_redo());
    }

    #[test]
    fn undo_steps_share_what_did_not_change() {
        let mut paras = doc(&["one", "two", "three"]);
        let mut e = Editor::default();
        let mut now = Instant::now();
        e.move_to(&paras, Pos::new(1, 3), false);
        for s in ["a", "\n", "b"] {
            now += Duration::from_secs(5);
            e.insert(&mut paras, s, now);
        }
        assert_eq!(texts(&paras), ["one", "twoa", "b", "three"]);
        let (first, last) = (&e.undo[0].paras, &e.undo.last().unwrap().paras);
        assert!(Arc::ptr_eq(&first[0], &last[0]), "above the change");
        assert!(Arc::ptr_eq(&first[2], last.last().unwrap()), "below it, though it moved down");
        while e.undo(&mut paras) {}
        assert_eq!(texts(&paras), ["one", "two", "three"]);
        while e.redo(&mut paras) {}
        assert_eq!(texts(&paras), ["one", "twoa", "b", "three"]);
    }

    #[test]
    fn saved_as_runs_and_read_back() {
        let now = Instant::now();
        let mut paras = doc(&["Laporan", "isi"]);
        let mut e = Editor::default();
        e.set_block(&mut paras, Block::H1, now);
        e.move_to(&paras, Pos::new(1, 0), false);
        e.move_to(&paras, Pos::new(1, 2), true);
        e.toggle(&mut paras, Attr::Underline, now);
        e.set_color(&mut paras, 5, now);
        let d = Doc { paras, ..Doc::new(7, 1) };
        let json = serde_json::to_string(&d).unwrap();
        assert!(json.contains(r#""block":"h1""#), "{json}");
        assert!(json.contains(r#"{"t":"is","u":true,"color":5}"#), "{json}");
        let back: Doc = serde_json::from_str(&json).unwrap();
        assert_eq!(back.paras, d.paras);
        assert_eq!(back.name().as_deref(), Some("Laporan"));
        assert_eq!(back.words(), 2);
    }

    #[test]
    fn notes_on_disk_tabs_trash_and_rename() {
        let dir = std::env::temp_dir().join(format!("whisker-notes-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let now = Instant::now();
        let mut n = Notes::load(dir.clone());
        let a = n.create(now);
        {
            let (paras, ed) = n.edit(now).unwrap();
            ed.insert(paras, "Catatan KP", now);
        }
        let b = n.create(now);
        assert_eq!(n.tabs, vec![a, b]);
        assert_eq!(n.active, Some(b));
        assert!(!n.autosave(now), "not yet: typing may go on");
        assert!(n.autosave(now + Duration::from_secs(2)));
        n.start_rename(b);
        n.rename.as_mut().unwrap().1.set("Ide Fitur");
        n.commit_rename();
        n.trash(a);
        assert_eq!(n.tabs, vec![b]);
        assert_eq!(n.trash_count(), 1);

        let mut m = Notes::load(dir.clone());
        assert_eq!(m.docs.len(), 2);
        assert_eq!(m.tabs, vec![b]);
        assert_eq!(m.doc(b).unwrap().name().as_deref(), Some("Ide Fitur"));
        assert_eq!(m.doc(a).unwrap().paras[0].string(), "Catatan KP");
        assert_eq!(m.listed().len(), 1);
        m.restore(a);
        m.delete_forever(b);
        assert!(!dir.join(file_name(b)).exists());
        assert_eq!(Notes::load(dir.clone()).docs.len(), 1);
        let c = m.create(now);
        assert!(c > b, "ids are not reused");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(days_from_civil(2026, 12, 17)), (2026, 12, 17));
        assert_eq!(civil_from_days(days_from_civil(2024, 2, 29)), (2024, 2, 29));
    }
}
