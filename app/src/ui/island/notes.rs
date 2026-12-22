//! The Notes view: the list of notes on the left; on the right the open
//! notes' tabs, the formatting toolbar, the page and a status line. The
//! page's layout is kept (`NoteGeo`) so the app can put the caret where the
//! mouse clicks and move it line by line.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use super::*;
use crate::core::notes::{self, Align, Attr, Block, Doc, Focus, Menu, Para, Pos, COLORS, FONTS, SIZES};
use crate::ui::text::{RichAlign, RichLayout, RichSpan};

const SIDEBAR_W: f32 = 176.0;
const ROW_H: f32 = 38.0;
const TAB_H: f32 = 26.0;
const TAB_GAP: f32 = 5.0;
const TOOL_H: f32 = 30.0;
const PAGE_PAD_X: f32 = 20.0;
const PAGE_PAD_TOP: f32 = 10.0;
const LIST_INDENT: f32 = 22.0;
const POPUP: [u8; 3] = [0x1A, 0x1B, 0x20];
/// A paragraph on the page: its index, x, y, layout and UTF-16 units.
type PlacedPara = (usize, f32, f32, Rc<RichLayout>, Rc<Vec<usize>>);
/// The tab strip's momentum: how fast a glide slows (1/s; it covers speed /
/// FRICTION), the speed under which it stops, and the fastest it may go (px/s).
const FRICTION: f32 = 6.0;
const STOP_SPEED: f32 = 6.0;
const MAX_SPEED: f32 = 6000.0;

/// Moves `pos` on by `v` and slows `v` down; true while it still moves.
fn coast(pos: &mut f32, v: &mut f32, dt: f32) -> bool {
    if v.abs() < STOP_SPEED {
        *v = 0.0;
        return false;
    }
    // Exact for a speed that decays exponentially over dt.
    let decay = (-FRICTION * dt).exp();
    *pos += *v * (1.0 - decay) / FRICTION;
    *v *= decay;
    true
}

/// Clamps a scroll to its range; a glide that hits an end stops there.
fn clamp_scroll(pos: &mut f32, v: &mut f32, max: f32) {
    let c = pos.clamp(0.0, max.max(0.0));
    if c != *pos {
        *v = 0.0;
        *pos = c;
    }
}

/// A toolbar command.
#[derive(Debug, Clone, Copy, PartialEq, Hash)]
pub enum NoteCmd {
    Undo,
    Redo,
    Attr(Attr),
    Block(Block),
    Align(Align),
}

/// What a dropdown's item does.
#[derive(Debug, Clone, Copy, PartialEq, Hash)]
pub enum MenuCmd {
    Block(Block),
    Font(u8),
    Size(u8),
    Color(u8),
    Rename,
    Pin,
    CopyText,
    Trash,
}

/// One laid-out paragraph on the page, where it was drawn last.
pub struct NoteGeo {
    pub p: usize,
    /// The text's left edge and the paragraph's top, in window coordinates.
    pub x: f32,
    pub y: f32,
    pub layout: Rc<RichLayout>,
    /// Where each character (and the end) is in UTF-16.
    pub units: Rc<Vec<usize>>,
}

impl NoteGeo {
    fn char_of(&self, unit: usize) -> usize {
        match self.units.binary_search(&unit) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        }
    }

    /// The line the caret before character `c` stands on, and its x.
    fn caret(&self, c: usize) -> (usize, f32) {
        let (li, x) = self.layout.caret(self.units[c.min(self.units.len() - 1)]);
        (li, self.x + x)
    }

    /// The character nearest `x` on line `li`.
    fn hit_line(&self, li: usize, x: f32) -> usize {
        self.char_of(self.layout.hit(li, x - self.x))
    }

    fn line_of_y(&self, y: f32) -> usize {
        let lines = &self.layout.lines;
        lines.iter().position(|l| y < self.y + l.top + l.height).unwrap_or(lines.len() - 1)
    }
}

fn para_size(p: &Para) -> f32 {
    p.styles.first().filter(|s| s.size > 0).map_or(p.block.size(), |s| s.size as f32)
}

/// What a note's dropdown offers now.
pub(super) fn menu_items(n: &notes::Notes, menu: Menu) -> Vec<(String, Option<[u8; 3]>, bool, MenuCmd)> {
    let Some(doc) = n.active_doc() else { return vec![] };
    let ed = n.editor(doc.id);
    let style = ed.shown_style(&doc.paras);
    let block = doc.paras[ed.caret.p.min(doc.paras.len() - 1)].block;
    match menu {
        Menu::Block => [Block::Normal, Block::H1, Block::H2, Block::H3]
            .into_iter()
            .map(|b| (t(b.label()), None, block == b || (b == Block::Normal && block.is_list()), MenuCmd::Block(b)))
            .collect(),
        Menu::Font => FONTS.iter().enumerate().map(|(i, f)| (f.to_string(), None, style.font as usize == i, MenuCmd::Font(i as u8))).collect(),
        Menu::Size => {
            let shown = if style.size > 0 { style.size } else { block.size() as u8 };
            SIZES.iter().map(|s| (s.to_string(), None, *s == shown, MenuCmd::Size(*s))).collect()
        }
        Menu::Color => COLORS.iter().enumerate().map(|(i, (rgb, name))| (t(name), Some(*rgb), style.color as usize == i, MenuCmd::Color(i as u8))).collect(),
        Menu::More => vec![
            (t("Rename"), None, false, MenuCmd::Rename),
            (if doc.pinned { t("Unpin") } else { t("Pin to top") }, None, false, MenuCmd::Pin),
            (t("Copy as plain text"), None, false, MenuCmd::CopyText),
            (t("Move to Trash"), None, false, MenuCmd::Trash),
        ],
    }
}

impl Island {
    /// Content area width and height of the Notes island.
    pub(super) fn notes_size(st: &AppState) -> (f32, f32) {
        use crate::core::state::{NOTES_H, NOTES_MAX_H, NOTES_MAX_W, NOTES_W};
        if st.notes.maximized {
            (NOTES_MAX_W, NOTES_MAX_H)
        } else {
            (NOTES_W, NOTES_H)
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn view_notes(&mut self, c: &mut Canvas, st: &AppState, vx: f32, vy: f32, vw: f32, vh: f32) {
        self.notes_tick += 1;
        self.notes_anchor.clear();
        self.notes_geo.clear();
        let n = &st.notes;
        self.notes_sidebar(c, st, vx, vy, SIDEBAR_W, vh);
        let mx = vx + SIDEBAR_W + 8.0;
        let mw = vw - SIDEBAR_W - 8.0;
        self.notes_tabs(c, n, mx, vy, mw);
        let (py, ph) = (vy + TAB_H + 5.0, vh - TAB_H - 5.0);
        self.notes_box(c, mx, py, mw, ph);
        match n.active_doc() {
            Some(doc) => {
                self.notes_toolbar(c, n, doc, mx + 5.0, py + 5.0, mw - 10.0);
                let top = py + 5.0 + TOOL_H + 3.0;
                let bottom = py + ph - 24.0;
                self.notes_page(c, n, doc, mx, top, mw, bottom - top);
                self.notes_status(c, n, doc, mx + 12.0, py + ph - 19.0, mw - 24.0);
            }
            None => {
                let cy = py + ph / 2.0;
                c.text_centered(&t("No note open"), mx + mw / 2.0, cy - 36.0, 13.0, W::SEMIBOLD, col(INK, 1.0));
                c.text_centered(&t("Pick one on the left, or start a new one."), mx + mw / 2.0, cy - 15.0, 11.5, W::NORMAL, col(DIM, 1.0));
                let label = t("New note");
                let bw = c.measure(&label, 12.5, W::MEDIUM) + 26.0;
                self.button(c, mx + (mw - bw) / 2.0, cy + 10.0, &label, true, Action::NotesNew, true);
            }
        }
        if let Some(menu) = n.menu {
            self.notes_popup(c, st, menu);
        }
    }

    // ── The list on the left ────────────────────────────────────────────────

    fn notes_sidebar(&mut self, c: &mut Canvas, st: &AppState, x: f32, y: f32, w: f32, h: f32) {
        let n = &st.notes;
        self.notes_box(c, x, y, w, h);
        icons::draw(c, Icon::Note, x + 18.0, y + 19.0, 13.0, col(INK, 0.9));
        let title = if n.show_trash { t("Trash") } else { t("Notes") };
        c.text(&title, x + 31.0, y + 11.0, 13.0, W::SEMIBOLD, col(INK, 1.0));
        // + : a new note.
        let plus = (x + w - 32.0, y + 8.0, 24.0, 22.0);
        let hk = self.hover_k(plus, &Action::NotesNew);
        c.fill_rounded_rect(plus.0, plus.1, plus.2, plus.3, 7.0, col(theme::ACCENT_RGB, 0.55 + 0.3 * hk));
        icons::draw(c, Icon::Plus, plus.0 + 12.0, plus.1 + 11.0, 11.0, white(1.0));
        self.hits.push((plus, Action::NotesNew));

        // The search line.
        let (fx, fy, fw, fh) = (x + 8.0, y + 37.0, w - 16.0, 24.0);
        let fk = self.hover_k((fx, fy, fw, fh), &Action::NotesFocusSearch);
        let focused = n.focus == Focus::Search;
        c.fill_rounded_rect(fx, fy, fw, fh, 8.0, white(0.06 + 0.03 * fk));
        if focused {
            c.stroke_rounded_rect(fx + 0.5, fy + 0.5, fw - 1.0, fh - 1.0, 8.0, 1.0, col(theme::ACCENT_RGB, 0.6));
        }
        self.hits.push(((fx, fy, fw, fh), Action::NotesFocusSearch));
        icons::draw(c, Icon::Search, fx + 12.0, fy + fh / 2.0, 10.0, col(DIM, 1.0));
        let (tx, ty, inner) = (fx + 23.0, fy + (fh - 14.0) / 2.0, fw - 31.0);
        let q = &n.search;
        c.set_clip(Some((tx - 2.0, fy, inner + 4.0, fh, 0.0)));
        let before = c.measure(q.before_caret(), 11.0, W::NORMAL);
        let shift = (before - inner + 4.0).max(0.0);
        if q.text.is_empty() {
            c.text_fit(&t("Search notes…"), tx, ty, 11.0, W::NORMAL, col(DIM3, 1.0), inner);
        } else {
            c.text(&q.text, tx - shift, ty, 11.0, W::NORMAL, col(INK, 1.0));
        }
        if focused && (self.t * 1.8).fract() < 0.6 {
            c.fill_rect(tx - shift + before, fy + 6.0, 1.5, fh - 12.0, col(INK, 0.9));
        }
        self.restore_clip(c);

        // The notes.
        let top = y + 67.0;
        let bottom = y + h - 36.0;
        self.notes_list_rect = (x, top, w, bottom - top);
        let listed = n.listed();
        if listed.is_empty() {
            let msg = if n.show_trash {
                t("The trash is empty.")
            } else if !n.search.text.trim().is_empty() {
                t("No note matches.")
            } else {
                t("No notes yet. Click + to start one.")
            };
            c.text_wrapped(&msg, x + 12.0, top + 6.0, w - 24.0, 11.0, W::NORMAL, col(DIM, 1.0), 15.0, 3);
        } else {
            let total = listed.len() as f32 * ROW_H;
            let max = (total - (bottom - top)).max(0.0);
            self.notes_list_scroll = self.notes_list_scroll.clamp(0.0, max);
            let scroll = self.anim.px("notes-list-scroll", self.notes_list_scroll);
            c.set_clip(Some((x + 3.0, top, w - 6.0, bottom - top, 0.0)));
            for (i, d) in listed.iter().enumerate() {
                let ry = top + i as f32 * ROW_H - scroll;
                if ry + ROW_H < top || ry > bottom {
                    continue;
                }
                self.notes_row(c, n, d, x + 4.0, ry, w - 8.0);
            }
            self.restore_clip(c);
        }

        // The trash, at the bottom.
        c.draw_line(x + 10.0, y + h - 33.0, x + w - 10.0, y + h - 33.0, 1.0, white(0.07));
        let rect = (x + 4.0, y + h - 29.0, w - 8.0, 24.0);
        let hk = self.hover_k(rect, &Action::NotesToggleTrash);
        c.fill_rounded_rect(rect.0, rect.1, rect.2, rect.3, 7.0, white(0.04 * hk + if n.show_trash { 0.08 } else { 0.0 }));
        icons::draw(c, if n.show_trash { Icon::ChevronUp } else { Icon::Trash }, x + 18.0, rect.1 + 12.0, 12.0, col(DIM, 1.0));
        let label = if n.show_trash { t("Back to notes") } else { t("Trash") };
        c.text(&label, x + 31.0, rect.1 + 5.0, 11.5, W::MEDIUM, col(INK, 0.9));
        let count = n.trash_count();
        if count > 0 && !n.show_trash {
            let s = count.to_string();
            let bw = c.measure(&s, 10.0, W::SEMIBOLD) + 12.0;
            c.fill_rounded_rect(rect.0 + rect.2 - bw - 5.0, rect.1 + 4.0, bw, 16.0, 6.0, white(0.08));
            c.text(&s, rect.0 + rect.2 - bw + 1.0, rect.1 + 6.0, 10.0, W::SEMIBOLD, col(INK, 0.9));
        }
        self.hits.push((rect, Action::NotesToggleTrash));
    }

    fn notes_row(&mut self, c: &mut Canvas, n: &notes::Notes, d: &Doc, x: f32, y: f32, w: f32) {
        let rect = (x, y + 1.0, w, ROW_H - 2.0);
        let action = if n.show_trash { Action::NotesNoop } else { Action::NotesOpen(d.id) };
        let hk = self.hover_k(rect, &Action::NotesOpen(d.id));
        let active = n.active == Some(d.id) && !n.show_trash;
        c.fill_rounded_rect(rect.0, rect.1, rect.2, rect.3, 8.0, white(0.035 * hk + if active { 0.09 } else { 0.0 }));
        self.hits.push((rect, action));
        let list_like = d.paras.iter().filter(|p| p.block.is_list()).count() * 2 > d.paras.len();
        icons::draw(c, if list_like { Icon::ListBullet } else { Icon::Note }, x + 14.0, y + ROW_H / 2.0, 13.0, col(if active { INK } else { DIM }, 1.0));

        // The buttons on the right: shown on hover; a pin stays.
        let mut right = x + w - 4.0;
        let buttons: Vec<(Icon, Action)> = if n.show_trash {
            vec![(Icon::Trash, Action::NotesDeleteForever(d.id)), (Icon::Restore, Action::NotesRestore(d.id))]
        } else {
            vec![(Icon::Trash, Action::NotesTrash(d.id)), (if d.pinned { Icon::PinOn } else { Icon::Pin }, Action::NotesPin(d.id))]
        };
        let armed = n.delete_armed.is_some_and(|(id, at)| id == d.id && at.elapsed().as_secs_f32() < 3.0);
        for (j, (icon, act)) in buttons.into_iter().enumerate() {
            let bx = right - 9.0;
            let cy = y + ROW_H / 2.0;
            let brect = (bx - 9.0, cy - 9.0, 18.0, 18.0);
            let bk = self.hover_k(brect, &act);
            let stays = (j == 1 && d.pinned && !n.show_trash) || (j == 0 && armed) || n.show_trash;
            let alpha = if stays { 1.0 } else { hk.max(bk) };
            if alpha > 0.02 {
                if bk > 0.01 {
                    c.fill_circle(bx, cy, 9.0, white(0.08 * bk));
                }
                let tint = if j == 0 && armed {
                    WASH_RED
                } else if j == 1 && d.pinned && !n.show_trash {
                    theme::ACCENT_RGB
                } else if j == 0 {
                    mix(DIM, WASH_RED, bk)
                } else {
                    mix(DIM, INK, bk)
                };
                icons::draw(c, icon, bx, cy, 10.5, col(tint, alpha));
                if alpha > 0.5 {
                    self.hits.push((brect, act));
                }
            }
            right -= 19.0;
        }

        let tx = x + 27.0;
        // The title may run under the buttons while they are hidden.
        let tw = if hk > 0.05 || n.show_trash { right - tx } else if d.pinned { x + w - 24.0 - tx } else { x + w - 6.0 - tx };
        let (name, ink) = d.name().map_or_else(|| (t("Untitled note"), 0.6), |name| (name, 1.0));
        c.text_fit(&name, tx, y + 5.0, 11.5, W::MEDIUM, col(INK, ink), tw);
        let when = if n.show_trash { d.trashed_ms.unwrap_or(d.modified_ms) } else { d.modified_ms };
        let meta = if armed { t("Click again to delete forever") } else { format!("{} · {}", notes::date_label(when), human_size(n.size_of(d.id))) };
        c.text_fit(&meta, tx, y + 20.5, 9.5, W::NORMAL, col(if armed { WASH_RED } else { DIM3 }, 1.0), tw);
    }

    // ── Tabs ────────────────────────────────────────────────────────────────

    /// The open notes' tabs: a strip that scrolls sideways (drag it, or
    /// the wheel) when they don't all fit; + and grow / shrink stay put.
    fn notes_tabs(&mut self, c: &mut Canvas, n: &notes::Notes, x: f32, y: f32, w: f32) {
        let icon = if n.maximized { Icon::Shrink } else { Icon::Expand };
        self.icon_button(c, x + w - 12.0, y + TAB_H / 2.0, icon, 12.0, Action::NotesMaximize);
        let plus = (x + w - 30.0 - 28.0, y, 26.0, TAB_H);
        let strip = (x, y, plus.0 - 6.0 - x, TAB_H);
        self.notes_tab_rect = strip;

        // Each tab as wide as its name needs, within limits.
        let tabs: Vec<(u64, String, f32)> = n
            .tabs
            .iter()
            .filter_map(|id| n.doc(*id).map(|d| (*id, d.name().unwrap_or_else(|| t("Untitled note")))))
            .map(|(id, name)| {
                let tw = (c.measure(&name, 11.5, W::MEDIUM) + 44.0).clamp(84.0, 150.0);
                (id, name, tw)
            })
            .collect();
        let total: f32 = tabs.iter().map(|(_, _, tw)| tw + TAB_GAP).sum::<f32>() - TAB_GAP;
        let max_scroll = (total - strip.2).max(0.0);
        // A tab just opened (or switched to) slides into view.
        if self.notes_tab_seen != n.active {
            self.notes_tab_seen = n.active;
            let mut left = 0.0;
            for (id, _, tw) in &tabs {
                if Some(*id) == n.active {
                    self.notes_tab_vel = 0.0;
                    if left < self.notes_tab_scroll {
                        self.notes_tab_scroll = left;
                    } else if left + tw > self.notes_tab_scroll + strip.2 {
                        self.notes_tab_scroll = left + tw - strip.2;
                    }
                    break;
                }
                left += tw + TAB_GAP;
            }
        }
        clamp_scroll(&mut self.notes_tab_scroll, &mut self.notes_tab_vel, max_scroll);
        let scroll = self.notes_tab_scroll;

        // Only the part of a rectangle inside the strip can be clicked.
        let inside = |(rx, ry, rw, rh): (f32, f32, f32, f32)| {
            let a = rx.max(strip.0);
            let b = (rx + rw).min(strip.0 + strip.2);
            (b - a > 2.0).then_some((a, ry, b - a, rh))
        };
        let strip_clip = Some((strip.0, strip.1 - 2.0, strip.2, strip.3 + 4.0, 0.0));
        c.set_clip(strip_clip);
        let mut tx = x - scroll;
        for (id, name, tw) in &tabs {
            let (id, tw) = (*id, *tw);
            if tx + tw < strip.0 || tx > strip.0 + strip.2 {
                tx += tw + TAB_GAP;
                continue;
            }
            let active = n.active == Some(id);
            let rect = (tx, y, tw, TAB_H);
            let hk = self.hover_k(rect, &Action::NotesTab(id));
            c.fill_rounded_rect(tx, y, tw, TAB_H, 8.0, white(if active { 0.11 } else { 0.045 + 0.04 * hk }));
            if let Some(r) = inside(rect) {
                self.hits.push((r, Action::NotesTab(id)));
            }
            let renaming = n.rename.as_ref().is_some_and(|(r, _)| *r == id);
            if active && !renaming {
                c.fill_rounded_rect(tx + 8.0, y + 7.0, 2.0, TAB_H - 14.0, 1.0, col(theme::ACCENT_RGB, 1.0));
            }
            // × closes the tab (the note stays).
            let close = (tx + tw - 22.0, y + 4.0, 18.0, 18.0);
            let ck = self.hover_k(close, &Action::NotesCloseTab(id));
            if ck > 0.01 {
                c.fill_circle(close.0 + 9.0, close.1 + 9.0, 8.0, white(0.1 * ck));
            }
            icons::draw(c, Icon::Close, close.0 + 9.0, close.1 + 9.0, 7.5, col(mix(DIM, INK, ck), if active || hk > 0.1 { 1.0 } else { 0.6 }));
            if let Some(r) = inside(close) {
                self.hits.push((r, Action::NotesCloseTab(id)));
            }
            let lx = tx + 15.0;
            let lw = tw - 15.0 - 24.0;
            match &n.rename {
                Some((rid, field)) if *rid == id => {
                    c.fill_rounded_rect(lx - 5.0, y + 3.0, lw + 7.0, TAB_H - 6.0, 5.0, white(0.08));
                    c.stroke_rounded_rect(lx - 4.5, y + 3.5, lw + 6.0, TAB_H - 7.0, 5.0, 1.0, col(theme::ACCENT_RGB, 0.7));
                    let (a, b) = ((lx - 2.0).max(strip.0), (lx + lw).min(strip.0 + strip.2));
                    c.set_clip(Some((a, y, (b - a).max(0.0), TAB_H, 0.0)));
                    let before = c.measure(field.before_caret(), 11.5, W::MEDIUM);
                    let shift = (before - lw + 4.0).max(0.0);
                    c.text(&field.text, lx - shift, y + 6.0, 11.5, W::MEDIUM, col(INK, 1.0));
                    if (self.t * 1.8).fract() < 0.6 {
                        c.fill_rect(lx - shift + before, y + 6.0, 1.5, 14.0, col(INK, 0.9));
                    }
                    c.set_clip(strip_clip);
                }
                _ => {
                    c.text_fit(name, lx, y + 6.0, 11.5, W::MEDIUM, col(INK, if active { 1.0 } else { 0.7 }), lw);
                }
            }
            tx += tw + TAB_GAP;
        }
        // Soft edges where tabs go on out of sight.
        let black = |a: f32| col([0, 0, 0], a);
        if scroll > 0.5 {
            c.fill_rounded_rect_hgradient(strip.0, y - 1.0, 22.0, TAB_H + 2.0, 0.0, &[(0.0, black(1.0)), (1.0, black(0.0))]);
        }
        if scroll < max_scroll - 0.5 {
            let ex = strip.0 + strip.2 - 22.0;
            c.fill_rounded_rect_hgradient(ex, y - 1.0, 22.0, TAB_H + 2.0, 0.0, &[(0.0, black(0.0)), (1.0, black(1.0))]);
        }
        self.restore_clip(c);

        // + : a new note in a new tab.
        let pk = self.hover_k(plus, &Action::NotesNewTab);
        c.fill_rounded_rect(plus.0, plus.1, plus.2, plus.3, 8.0, white(0.045 + 0.05 * pk));
        icons::draw(c, Icon::Plus, plus.0 + 13.0, y + TAB_H / 2.0, 10.5, col(mix(DIM, INK, pk), 1.0));
        self.hits.push((plus, Action::NotesNewTab));
    }

    // ── The toolbar ─────────────────────────────────────────────────────────

    #[allow(clippy::too_many_arguments)]
    fn notes_toolbar(&mut self, c: &mut Canvas, n: &notes::Notes, doc: &Doc, x: f32, y: f32, w: f32) {
        c.fill_rounded_rect(x, y, w, TOOL_H, 9.0, white(0.045));
        let ed = n.editor(doc.id);
        let style = ed.shown_style(&doc.paras);
        let para = &doc.paras[ed.caret.p.min(doc.paras.len() - 1)];
        let cy = y + TOOL_H / 2.0;
        let mut bx = x + 4.0;
        let roomy = w > 600.0;
        let bw = if roomy { 26.0 } else { 23.0 };
        let gap = if roomy { 9.0 } else { 5.0 };

        let undo = ed.can_undo();
        let redo = ed.can_redo();
        bx = self.tool_icon(c, bx, cy, bw, Icon::Undo, false, undo, Action::NotesCmd(NoteCmd::Undo));
        bx = self.tool_icon(c, bx, cy, bw, Icon::Redo, false, redo, Action::NotesCmd(NoteCmd::Redo));
        bx = self.tool_sep(c, bx, cy, gap);
        bx = self.tool_drop(c, bx, cy, if roomy { 96.0 } else { 86.0 }, &t(if para.block.is_heading() { para.block.label() } else { "Normal" }), Menu::Block, n.menu);
        bx = self.tool_drop(c, bx + 3.0, cy, if roomy { 86.0 } else { 70.0 }, FONTS[(style.font as usize).min(FONTS.len() - 1)], Menu::Font, n.menu);
        let size = if style.size > 0 { style.size } else { para.block.size() as u8 };
        bx = self.tool_drop(c, bx + 3.0, cy, 40.0, &size.to_string(), Menu::Size, n.menu);
        bx = self.tool_sep(c, bx, cy, gap);
        for (attr, on) in [(Attr::Bold, style.b), (Attr::Italic, style.i), (Attr::Underline, style.u), (Attr::Strike, style.s)] {
            let action = Action::NotesCmd(NoteCmd::Attr(attr));
            let rect = (bx, cy - 12.0, bw, 24.0);
            let hk = self.hover_k(rect, &action);
            self.tool_bg(c, rect, hk, on);
            let ink = col(if on { INK } else { mix(DIM, INK, hk) }, 1.0);
            let mid = bx + bw / 2.0;
            match attr {
                Attr::Bold => c.text_centered("B", mid, cy - 7.5, 12.0, W::BOLD, ink),
                Attr::Italic => icons::draw(c, Icon::Italic, mid, cy, 10.5, ink),
                Attr::Underline => {
                    c.text_centered("U", mid, cy - 8.3, 11.5, W::MEDIUM, ink);
                    c.fill_rect(mid - 4.5, cy + 6.0, 9.0, 1.3, ink);
                }
                Attr::Strike => {
                    c.text_centered("S", mid, cy - 7.5, 11.5, W::MEDIUM, ink);
                    c.fill_rect(mid - 5.5, cy + 0.2, 11.0, 1.3, ink);
                }
            }
            self.hits.push((rect, action));
            bx += bw;
        }
        // A: the text colour.
        let action = Action::NotesMenu(Menu::Color);
        let rect = (bx, cy - 12.0, 32.0, 24.0);
        let hk = self.hover_k(rect, &action);
        self.tool_bg(c, rect, hk, n.menu == Some(Menu::Color));
        c.text_centered("A", bx + 11.0, cy - 9.0, 12.0, W::SEMIBOLD, col(mix(DIM, INK, hk.max(0.6)), 1.0));
        let swatch = COLORS[(style.color as usize).min(COLORS.len() - 1)].0;
        let swatch = if style.color == 0 { [0xF5, 0xC2, 0x7A] } else { swatch };
        c.fill_rounded_rect(bx + 5.0, cy + 5.0, 12.0, 2.6, 1.3, col(swatch, 1.0));
        icons::draw(c, Icon::ChevronDown, bx + 25.0, cy, 7.0, col(DIM, 1.0));
        self.hits.push((rect, action));
        self.notes_anchor.push((Menu::Color, bx, cy + 14.0));
        bx += 32.0;
        bx = self.tool_sep(c, bx, cy, gap);
        bx = self.tool_icon(c, bx, cy, bw, Icon::ListBullet, para.block == Block::Bullet, true, Action::NotesCmd(NoteCmd::Block(Block::Bullet)));
        bx = self.tool_icon(c, bx, cy, bw, Icon::ListNumber, para.block == Block::Number, true, Action::NotesCmd(NoteCmd::Block(Block::Number)));
        bx = self.tool_sep(c, bx, cy, gap);
        for (align, icon) in [(Align::Left, Icon::AlignLeft), (Align::Center, Icon::AlignCenter), (Align::Right, Icon::AlignRight)] {
            bx = self.tool_icon(c, bx, cy, bw, icon, para.align == align, true, Action::NotesCmd(NoteCmd::Align(align)));
        }
        // ⋯ on the far right.
        let more_x = (x + w - bw - 4.0).max(bx + 3.0);
        let action = Action::NotesMenu(Menu::More);
        let rect = (more_x, cy - 12.0, bw, 24.0);
        let hk = self.hover_k(rect, &action);
        self.tool_bg(c, rect, hk, n.menu == Some(Menu::More));
        icons::draw(c, Icon::More, more_x + bw / 2.0, cy, 12.0, col(mix(DIM, INK, hk), 1.0));
        self.hits.push((rect, action));
        self.notes_anchor.push((Menu::More, more_x + bw - 170.0, cy + 14.0));
    }

    fn tool_bg(&mut self, c: &mut Canvas, (x, y, w, h): (f32, f32, f32, f32), hk: f32, on: bool) {
        if on {
            c.fill_rounded_rect(x + 1.0, y, w - 2.0, h, 6.0, col(theme::ACCENT_RGB, 0.38));
        } else if hk > 0.01 {
            c.fill_rounded_rect(x + 1.0, y, w - 2.0, h, 6.0, white(0.07 * hk));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn tool_icon(&mut self, c: &mut Canvas, x: f32, cy: f32, w: f32, icon: Icon, on: bool, enabled: bool, action: Action) -> f32 {
        let rect = (x, cy - 12.0, w, 24.0);
        let hk = if enabled { self.hover_k(rect, &action) } else { 0.0 };
        self.tool_bg(c, rect, hk, on);
        let a = if enabled { 1.0 } else { 0.35 };
        icons::draw(c, icon, x + w / 2.0, cy, 12.0, col(if on { INK } else { mix(DIM, INK, hk) }, a));
        if enabled {
            self.hits.push((rect, action));
        }
        x + w
    }

    fn tool_sep(&mut self, c: &mut Canvas, x: f32, cy: f32, gap: f32) -> f32 {
        c.fill_rect(x + gap / 2.0, cy - 7.5, 1.0, 15.0, white(0.09));
        x + gap
    }

    #[allow(clippy::too_many_arguments)]
    fn tool_drop(&mut self, c: &mut Canvas, x: f32, cy: f32, w: f32, label: &str, menu: Menu, open: Option<Menu>) -> f32 {
        let action = Action::NotesMenu(menu);
        let rect = (x, cy - 12.0, w, 24.0);
        let hk = self.hover_k(rect, &action);
        let on = open == Some(menu);
        c.fill_rounded_rect(x, rect.1, w, 24.0, 6.0, white(0.05 + 0.05 * hk + if on { 0.06 } else { 0.0 }));
        c.text_fit(label, x + 8.0, cy - 7.0, 11.0, W::MEDIUM, col(INK, 0.92), w - 24.0);
        icons::draw(c, Icon::ChevronDown, x + w - 10.0, cy, 7.0, col(DIM, 1.0));
        self.hits.push((rect, action));
        self.notes_anchor.push((menu, x, cy + 14.0));
        x + w
    }

    // ── The page ────────────────────────────────────────────────────────────

    /// Lays out `para` (cached by its content and width).
    fn para_layout(&mut self, c: &mut Canvas, para: &Para, wrap_w: f32) -> (Rc<RichLayout>, Rc<Vec<usize>>) {
        let mut h = DefaultHasher::new();
        para.hash(&mut h);
        ((wrap_w * 10.0) as u32).hash(&mut h);
        c.id.hash(&mut h);
        let key = h.finish();
        let tick = self.notes_tick;
        if let Some((l, b, used)) = self.notes_cache.get_mut(&key) {
            *used = tick;
            return (l.clone(), b.clone());
        }
        let text = para.string();
        let mut units = Vec::with_capacity(para.len() + 1);
        let mut acc = 0;
        for ch in &para.text {
            units.push(acc);
            acc += ch.len_utf16();
        }
        units.push(acc);
        let heading = para.block.is_heading();
        let mut spans = Vec::new();
        let mut at = 0;
        for (run, st) in para.runs() {
            let len = run.len();
            let size = if st.size > 0 { st.size as f32 } else { para.block.size() };
            let weight = if heading || st.b { W::BOLD } else { W::NORMAL };
            spans.push(RichSpan {
                text: &text[at..at + len],
                size,
                weight,
                italic: st.i,
                underline: st.u,
                strike: st.s,
                family: FONTS[(st.font as usize).min(FONTS.len() - 1)],
                color: COLORS[(st.color as usize).min(COLORS.len() - 1)].0,
            });
            at += len;
        }
        let align = match para.align {
            Align::Left => RichAlign::Left,
            Align::Center => RichAlign::Center,
            Align::Right => RichAlign::Right,
        };
        let layout = Rc::new(c.rich_layout(&spans, wrap_w, align, para_size(para)));
        let units = Rc::new(units);
        if self.notes_cache.len() > 600 {
            let cutoff = tick.saturating_sub(240);
            self.notes_cache.retain(|_, (_, _, used)| *used > cutoff);
        }
        self.notes_cache.insert(key, (layout.clone(), units.clone(), tick));
        (layout, units)
    }

    /// Space above a paragraph (headings stand apart) and below it.
    fn para_gaps(para: &Para, first: bool) -> (f32, f32) {
        let above = match para.block {
            Block::H1 if !first => 10.0,
            Block::H2 | Block::H3 if !first => 6.0,
            _ => 0.0,
        };
        let below = match para.block {
            Block::Bullet | Block::Number => 2.0,
            Block::H1 => 4.0,
            _ => 5.0,
        };
        (above, below)
    }

    #[allow(clippy::too_many_arguments)]
    fn notes_page(&mut self, c: &mut Canvas, n: &notes::Notes, doc: &Doc, x: f32, top: f32, w: f32, h: f32) {
        let ed = n.editor(doc.id);
        let text_x = x + PAGE_PAD_X;
        let text_w = w - PAGE_PAD_X * 2.0;
        self.notes_page_rect = (x, top, w, h);
        self.hits.push(((x, top, w, h), Action::NotesEditor));

        // Lay everything out (in page coordinates, from 0).
        let mut items = Vec::with_capacity(doc.paras.len());
        let mut y = PAGE_PAD_TOP;
        for (i, para) in doc.paras.iter().enumerate() {
            let indent = if para.block.is_list() { LIST_INDENT } else { 0.0 };
            let (layout, units) = self.para_layout(c, para, text_w - indent);
            let (above, below) = Self::para_gaps(para, i == 0);
            y += above;
            items.push((i, text_x + indent, y, layout.clone(), units));
            y += layout.height + below;
        }
        let total = y + 24.0;
        let max_scroll = (total - h).max(0.0);
        if self.notes_shown != Some(doc.id) {
            self.notes_shown = Some(doc.id);
            self.notes_scroll = 0.0;
            self.notes_follow = true;
        }

        // Keep the caret in sight after typing or moving it.
        let caret_geo = |items: &[PlacedPara], scroll: f32| {
            let (p, px, py, layout, units) = &items[ed.caret.p.min(items.len() - 1)];
            let g = NoteGeo { p: *p, x: *px, y: top + py - scroll, layout: layout.clone(), units: units.clone() };
            let (li, cx) = g.caret(ed.caret.c);
            let line = &g.layout.lines[li];
            (cx, g.y + line.top, line.height)
        };
        if self.notes_follow {
            self.notes_follow = false;
            let (_, cy, ch) = caret_geo(&items, self.notes_scroll);
            if cy < top + 4.0 {
                self.notes_scroll -= top + 4.0 - cy;
            } else if cy + ch > top + h - 4.0 {
                self.notes_scroll += cy + ch - (top + h - 4.0);
            }
        }
        self.notes_scroll = self.notes_scroll.clamp(0.0, max_scroll);
        let scroll = self.notes_scroll;

        c.set_clip(Some((x + 2.0, top, w - 4.0, h, 0.0)));
        let (sa, sb) = ed.sel();
        let selecting = ed.has_sel();
        for (p, px, py, layout, units) in &items {
            let g = NoteGeo { p: *p, x: *px, y: top + py - scroll, layout: layout.clone(), units: units.clone() };
            let visible = g.y + layout.height >= top && g.y <= top + h;
            if visible {
                let para = &doc.paras[*p];
                // The selection, under the text.
                if selecting && *p >= sa.p && *p <= sb.p {
                    let from = if *p == sa.p { sa.c } else { 0 };
                    let to = if *p == sb.p { sb.c } else { para.len() };
                    let mut rows = layout.selection(units[from], units[to]);
                    if *p < sb.p {
                        // The line break is selected too.
                        match rows.last_mut().filter(|r| r.0 + 1 == layout.lines.len()) {
                            Some(r) => r.2 += 6.0,
                            None => {
                                let (li, cx) = layout.caret(units[to]);
                                rows.push((li, cx, cx + 6.0));
                            }
                        }
                    }
                    for (li, a, b) in rows {
                        let line = &layout.lines[li];
                        c.fill_rect(g.x + a, g.y + line.top + 1.0, b - a, line.height - 2.0, col(theme::ACCENT_RGB, 0.42));
                    }
                }
                // List markers.
                let first = &layout.lines[0];
                let size = para_size(para);
                let marker = col(INK, 0.85);
                match para.block {
                    Block::Bullet => c.fill_circle(*px - 14.0, g.y + first.top + first.height / 2.0, (size * 0.17).max(2.2), marker),
                    Block::Number => {
                        let label = format!("{}.", doc.number_of(*p));
                        let lw = c.measure(&label, size, W::NORMAL);
                        c.text(&label, *px - 8.0 - lw, g.y + first.top + (first.height - size * 1.3) / 2.0, size, W::NORMAL, marker);
                    }
                    _ => {}
                }
                c.draw_rich(layout, *px, g.y);
            }
            self.notes_geo.push(g);
        }
        // An empty note says where to start.
        if doc.paras.len() == 1 && doc.paras[0].is_empty() {
            let g = &self.notes_geo[0];
            let line = &g.layout.lines[0];
            c.text(&t("Start writing…"), g.x + 2.0, g.y + line.top + (line.height - 12.0 * 1.3) / 2.0, 12.0, W::NORMAL, col(DIM3, 1.0));
        }
        // The caret, blinking while the page has the keyboard.
        if n.focus == Focus::Editor && n.menu.is_none() && (self.t * 1.6).fract() < 0.62 {
            let (cx, cy, ch) = caret_geo(&items, scroll);
            c.fill_rect(cx.round() - 0.5, cy + ch * 0.12, 1.6, ch * 0.76, col(INK, 0.95));
        }
        self.restore_clip(c);
        if scroll > 0.5 {
            c.fill_rounded_rect(x + w / 2.0 - 14.0, top, 28.0, 3.0, 1.5, white(0.15));
        }
        // A thin scroll bar while the note is longer than the page.
        if max_scroll > 0.5 {
            let bar_h = (h * h / total).max(24.0);
            let by = top + (h - bar_h) * (scroll / max_scroll);
            c.fill_rounded_rect(x + w - 6.0, by, 3.0, bar_h, 1.5, white(0.14));
        }
    }

    fn notes_status(&mut self, c: &mut Canvas, n: &notes::Notes, doc: &Doc, x: f32, y: f32, w: f32) {
        c.draw_line(x - 4.0, y - 5.0, x + w + 4.0, y - 5.0, 1.0, white(0.06));
        let words = doc.words();
        let words = if words == 1 { t("1 word") } else { t("{n} words").replace("{n}", &words.to_string()) };
        let left = format!("{words} · {}", human_size(n.size_of(doc.id)));
        c.text(&left, x, y, 10.0, W::NORMAL, col(DIM, 1.0));
        let (right, color, check) = if let Some((msg, err)) = &n.status {
            (msg.clone(), if *err { WASH_RED } else { DIM }, false)
        } else if n.save_failed {
            (t("Could not save. Retrying…"), WASH_RED, false)
        } else if n.pending() {
            (t("Saving…"), DIM, false)
        } else {
            (t("Saved automatically"), DIM, true)
        };
        let rw = c.measure(&right, 10.0, W::NORMAL);
        c.text(&right, x + w - rw, y, 10.0, W::NORMAL, col(color, 1.0));
        if check {
            icons::draw(c, Icon::Check, x + w - rw - 9.0, y + 6.5, 9.0, col(WASH_GREEN, 1.0));
        }
    }

    // ── Dropdowns ───────────────────────────────────────────────────────────

    fn notes_popup(&mut self, c: &mut Canvas, st: &AppState, menu: Menu) {
        let items = menu_items(&st.notes, menu);
        let Some(&(_, ax, ay)) = self.notes_anchor.iter().find(|(m, _, _)| *m == menu) else { return };
        // Clicks outside the menu just close it.
        let (ix, iy, iw, ih) = self.rect();
        self.hits.push(((ix, iy, iw, ih), Action::NotesCloseMenu));
        let item_h = 24.0;
        let mut pw: f32 = 130.0;
        for (label, swatch, _, _) in &items {
            pw = pw.max(c.measure(label, 11.5, W::NORMAL) + if swatch.is_some() { 58.0 } else { 40.0 });
        }
        let ph = items.len() as f32 * item_h + 10.0;
        let px = ax.min(ix + iw - pw - 12.0).max(ix + 8.0);
        let py = ay.min(ih - ph - 6.0);
        c.fill_radial_glow(px + pw / 2.0, py + ph / 2.0, pw.max(ph) * 0.8, col([0, 0, 0], 0.5));
        c.fill_rounded_rect(px, py, pw, ph, 10.0, col(POPUP, 1.0));
        c.stroke_rounded_rect(px + 0.5, py + 0.5, pw - 1.0, ph - 1.0, 9.5, 1.0, white(0.09));
        for (i, (label, swatch, checked, cmd)) in items.into_iter().enumerate() {
            let ry = py + 5.0 + i as f32 * item_h;
            let rect = (px + 5.0, ry, pw - 10.0, item_h);
            let action = Action::NotesPick(cmd);
            let hk = self.hover_k(rect, &action);
            if hk > 0.01 {
                c.fill_rounded_rect(rect.0, rect.1, rect.2, rect.3, 6.0, white(0.08 * hk));
            }
            let mut lx = px + 26.0;
            if checked {
                icons::draw(c, Icon::Check, px + 15.0, ry + item_h / 2.0, 9.0, col(theme::ACCENT_RGB, 1.0));
            }
            if let Some(rgb) = swatch {
                c.fill_circle(lx + 5.0, ry + item_h / 2.0, 5.0, col(rgb, 1.0));
                c.stroke_circle(lx + 5.0, ry + item_h / 2.0, 5.0, 1.0, white(0.15));
                lx += 17.0;
            }
            let danger = cmd == MenuCmd::Trash;
            // Headings in the block menu look like what they make.
            let (size, weight) = match cmd {
                MenuCmd::Block(Block::H1) => (14.0, W::BOLD),
                MenuCmd::Block(Block::H2) => (13.0, W::BOLD),
                MenuCmd::Block(Block::H3) => (12.0, W::BOLD),
                _ => (11.5, W::NORMAL),
            };
            c.text(&label, lx, ry + (item_h - size * 1.3) / 2.0, size, weight, col(if danger { WASH_RED } else { INK }, 1.0));
            self.hits.push((rect, action));
        }
    }

    // ── For the app: the mouse and the arrow keys on the page ───────────────

    /// The place in the open note under `(x, y)` (clamped to the page).
    pub fn notes_pos_at(&self, x: f32, y: f32) -> Option<Pos> {
        let geo = &self.notes_geo;
        let first = geo.first()?;
        if y < first.y {
            return Some(Pos::new(first.p, 0));
        }
        let g = geo.iter().find(|g| y < g.y + g.layout.height).or(geo.last())?;
        let li = g.line_of_y(y);
        Some(Pos::new(g.p, g.hit_line(li, x)))
    }

    /// One line up (`dir` −1) or down (+1) from `pos`, aiming for `goal_x`.
    /// Returns the new place and the x aimed for.
    pub fn notes_vertical(&self, pos: Pos, dir: i32, goal_x: Option<f32>) -> Option<(Pos, f32)> {
        let i = self.notes_geo.iter().position(|g| g.p == pos.p)?;
        let g = &self.notes_geo[i];
        let (li, cx) = g.caret(pos.c);
        let goal = goal_x.unwrap_or(cx);
        let target = if dir < 0 {
            if li > 0 {
                Some((g, li - 1))
            } else {
                self.notes_geo.get(i.wrapping_sub(1)).map(|pg| (pg, pg.layout.lines.len() - 1))
            }
        } else if li + 1 < g.layout.lines.len() {
            Some((g, li + 1))
        } else {
            self.notes_geo.get(i + 1).map(|ng| (ng, 0))
        };
        match target {
            Some((tg, tl)) => Some((Pos::new(tg.p, tg.hit_line(tl, goal)), goal)),
            // Past the first or last line: to the very start or end.
            None if dir < 0 => Some((Pos::new(g.p, 0), goal)),
            None => Some((Pos::new(g.p, g.units.len() - 1), goal)),
        }
    }

    /// The start (or end) of the line the caret is on (Home / End).
    pub fn notes_line_edge(&self, pos: Pos, end: bool) -> Option<Pos> {
        let g = self.notes_geo.iter().find(|g| g.p == pos.p)?;
        let (li, _) = g.caret(pos.c);
        let line = &g.layout.lines[li];
        // A wrapped line ends before the space it broke at.
        let c = match end {
            false => g.char_of(line.start),
            true if li + 1 < g.layout.lines.len() => g.hit_line(li, 1e6),
            true => g.units.len() - 1,
        };
        Some(Pos::new(pos.p, c))
    }

    /// How many lines fit on the page (Page Up / Page Down).
    pub fn notes_page_lines(&self) -> usize {
        ((self.notes_page_rect.3 / 20.0) as usize).max(1)
    }

    /// The wheel over the Notes view: the list or the page scrolls.
    pub fn notes_wheel(&mut self, d: f32) {
        let over_list = self.mouse.is_some_and(|(mx, my)| {
            let (x, y, w, h) = self.notes_list_rect;
            mx >= x && mx <= x + w && my >= y && my <= y + h
        });
        if self.mouse.is_some_and(|(mx, my)| self.over_notes_tabs(mx, my)) {
            self.push_glide(-d * 70.0);
        } else if over_list {
            self.notes_list_scroll = (self.notes_list_scroll - d * ROW_H).max(0.0);
        } else {
            self.notes_scroll = (self.notes_scroll - d * 48.0).max(0.0);
        }
    }

    /// A wheel notch over the tabs: speed that glides about `dist` pixels (more notches, faster).
    fn push_glide(&mut self, dist: f32) {
        let v = &mut self.notes_tab_vel;
        // Turning the wheel the other way stops the glide first.
        if *v * dist < 0.0 {
            *v = 0.0;
        }
        *v = (*v + dist * FRICTION).clamp(-MAX_SPEED, MAX_SPEED);
    }

    /// The tab strip glides on (called every frame); while held, its speed is measured.
    pub(super) fn notes_coast(&mut self, dt: f32) -> bool {
        if dt <= 0.0 {
            return false;
        }
        if self.notes_tab_dragging {
            let sample = ((self.notes_tab_scroll - self.notes_tab_last) / dt).clamp(-MAX_SPEED, MAX_SPEED);
            self.notes_tab_vel += (sample - self.notes_tab_vel) * 0.5;
            self.notes_tab_last = self.notes_tab_scroll;
            return false;
        }
        let moving = coast(&mut self.notes_tab_scroll, &mut self.notes_tab_vel, dt);
        self.notes_tab_last = self.notes_tab_scroll;
        moving
    }

    /// The tab strip is grabbed (a glide stops) or let go (it glides on).
    pub fn notes_hold_tabs(&mut self, held: bool) {
        if held {
            self.notes_tab_vel = 0.0;
            self.notes_tab_last = self.notes_tab_scroll;
        }
        self.notes_tab_dragging = held;
    }

    /// The pointer is over the tab strip (a drag there scrolls it).
    pub fn over_notes_tabs(&self, x: f32, y: f32) -> bool {
        let (tx, ty, tw, th) = self.notes_tab_rect;
        tw > 0.0 && x >= tx && x <= tx + tw && y >= ty && y <= ty + th
    }

    /// A smaller card than the island's other views use (tighter corners).
    fn notes_box(&mut self, c: &mut Canvas, x: f32, y: f32, w: f32, h: f32) {
        c.fill_rounded_rect(x, y, w, h, 14.0, col(CARD, 1.0));
        c.stroke_rounded_rect(x + 0.5, y + 0.5, w - 1.0, h - 1.0, 13.5, 1.0, white(0.035));
    }

    /// The pointer is over the page (for the text cursor and dragging).
    pub fn over_notes_page(&self, x: f32, y: f32) -> bool {
        let (px, py, pw, ph) = self.notes_page_rect;
        x >= px && x <= px + pw && y >= py && y <= py + ph
    }
}

fn human_size(bytes: usize) -> String {
    crate::core::files::human_size(bytes as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geo(text: &str, wrap_w: f32, align: Align, style: impl Fn(usize, &mut notes::Style)) -> NoteGeo {
        let mut p = Para::new(Block::Normal, align);
        p.text = text.chars().collect();
        p.styles = vec![notes::Style::default(); p.text.len()];
        for (i, s) in p.styles.iter_mut().enumerate() {
            style(i, s);
        }
        let mut c = Canvas::new(400, 300, 1.25);
        let (layout, units) = Island::new().para_layout(&mut c, &p, wrap_w);
        c.draw_rich(&layout, 10.0, 20.0);
        assert!(c.pixmap().data().chunks(4).any(|p| p[3] > 0) || text.is_empty(), "drawn");
        NoteGeo { p: 0, x: 10.0, y: 20.0, layout, units }
    }

    /// A click where the caret stands before a character brings it back there.
    fn round_trip(g: &NoteGeo, inside: &[usize]) {
        for c in (0..g.units.len()).filter(|c| !inside.contains(c)) {
            let (li, x) = g.caret(c);
            assert_eq!(g.hit_line(li, x), c, "character {c} on line {li} at {x}");
            let y = g.y + g.layout.lines[li].top + 3.0;
            assert_eq!(g.line_of_y(y), li);
        }
    }

    #[test]
    fn clicks_find_the_caret_in_wrapped_text() {
        let text = "satu dua tiga empat lima enam tujuh delapan sembilan sepuluh";
        let g = geo(text, 120.0, Align::Left, |_, _| {});
        assert!(g.layout.lines.len() >= 3, "{}", g.layout.lines.len());
        round_trip(&g, &[]);
        let h = notes::DEFAULT_SIZE as f32 * 1.45;
        assert!((g.layout.height - h * g.layout.lines.len() as f32).abs() < 0.1);
        // Past the end of a wrapped line: before the space, not on the next line.
        let end = g.hit_line(0, 1e6);
        assert_eq!(text.chars().nth(end), Some(' '));
        assert_eq!(g.caret(end).0, 0);
        assert_eq!(g.hit_line(g.layout.lines.len() - 1, 1e6), text.len());
    }

    #[test]
    fn a_word_longer_than_the_page_is_cut() {
        let g = geo(&"x".repeat(100), 120.0, Align::Left, |_, _| {});
        assert!(g.layout.lines.len() > 3);
        assert!((0..100).all(|c| g.caret(c).1 <= 10.0 + 121.0));
        round_trip(&g, &[]);
    }

    #[test]
    fn emoji_and_other_scripts_keep_their_places() {
        // 😀 is one character but two UTF-16 units; 👩‍💻 is three characters, one picture.
        let g = geo("a😀b👩\u{200d}💻c日本é", 300.0, Align::Left, |_, _| {});
        round_trip(&g, &[4, 5]);
        assert!(g.caret(2).1 - g.caret(1).1 > 8.0, "the emoji has a width");
        assert_eq!(g.layout.lines.len(), 1);
        assert!((g.layout.height - notes::DEFAULT_SIZE as f32 * 1.45).abs() < 0.1, "an emoji does not stretch the line");
    }

    #[test]
    fn mixed_styles_and_sizes() {
        let g = geo("kecil BESAR kecil", 300.0, Align::Left, |i, s| {
            s.size = if (6..11).contains(&i) { 24 } else { 12 };
            s.b = i < 3;
            s.i = i > 12;
            s.u = i % 2 == 0;
            s.s = i % 3 == 0;
            s.font = (i % 4) as u8;
        });
        round_trip(&g, &[]);
        assert!(g.layout.lines[0].height >= 24.0 * 1.4, "{}", g.layout.lines[0].height);
        assert!(g.layout.lines[0].height <= 24.0 * 1.7, "{}", g.layout.lines[0].height);
    }

    #[test]
    fn an_empty_paragraph_has_a_line_and_a_caret() {
        for (align, x) in [(Align::Left, 10.0), (Align::Center, 110.0), (Align::Right, 210.0)] {
            let g = geo("", 200.0, align, |_, _| {});
            assert_eq!((g.layout.lines.len(), g.caret(0), g.hit_line(0, 50.0)), (1, (0, x), 0));
            assert!(g.layout.selection(0, 0).is_empty());
        }
    }

    #[test]
    fn a_selection_covers_each_line_once() {
        let g = geo("satu dua tiga empat lima enam tujuh delapan", 120.0, Align::Left, |_, s| s.u = true);
        let rows = g.layout.selection(g.units[2], g.units[40]);
        assert_eq!(rows.iter().map(|r| r.0).collect::<Vec<_>>(), (0..g.layout.lines.len()).collect::<Vec<_>>());
        assert_eq!(rows[0].1 + g.x, g.caret(2).1);
        assert!((rows.last().unwrap().2 + g.x - g.caret(40).1).abs() < 0.01);
    }
}
