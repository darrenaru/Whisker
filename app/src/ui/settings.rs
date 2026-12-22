//! Settings, drawn inside the open island (the gear in its header) and
//! immediate-mode like the rest of it: each frame records hit rects, a click
//! maps to a `SettingsAction` the app applies. A sidebar of tabs on the left,
//! the chosen tab on the right, scrolled with the wheel when it is taller.

use crate::core::agents::Agent;
use crate::ui::spring::{mix, Springs};
use crate::core::chat;
use crate::core::textfield::TextField;
use crate::core::i18n::t;
use crate::core::settings::Settings;
use crate::ui::canvas::Canvas;
use crate::ui::text::FontWeight as W;
use crate::ui::cat::{self, CatBrain, CatInputs, Emotion};
use crate::ui::icons::{self, Icon};
use crate::ui::theme::{col, hex, white, ACCENT_RGB, DARK};

/// The open island while it shows Settings.
pub const SETTINGS_W: f32 = 760.0;
pub const SETTINGS_H: f32 = 500.0;
const SIDEBAR_W: f32 = 168.0;
/// Extra space between groups of tabs, and of rows in General.
const GROUP_GAP: f32 = 12.0;

const BG: [u8; 3] = [0x0B, 0x0C, 0x0E];
const SIDEBAR: [u8; 3] = [0x0E, 0x0F, 0x11];
const TAB_ON: [u8; 3] = [0x1D, 0x1F, 0x23];
const INK: [u8; 3] = [0xF5, 0xF6, 0xF8];
const DIM: [u8; 3] = [0x93, 0x98, 0xA1];
const GREEN: [u8; 3] = [0x22, 0xC5, 0x5E];

#[derive(Clone, Copy, Debug, PartialEq, Hash)]
pub enum Tab {
    General,
    Cat,
    Agents,
    Chat,
    Clipboard,
    Music,
    Shortcuts,
}

/// The Chat tab's text fields.
#[derive(Clone, Copy, Debug, PartialEq, Hash)]
pub enum Field {
    Model,
    Key,
    Server,
}

/// Something that is installed or not, in the Agents tab.
#[derive(Clone, Copy, Debug, PartialEq, Hash)]
pub enum Hookable {
    Claude,
    StatusLine,
    Agent(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Hash)]
pub enum SettingsAction {
    Tab(Tab),
    ToggleSound,
    Volume(i32),
    ToggleHover,
    ToggleClock,
    ToggleClickOpens,
    ToggleAllAlerts,
    AutoClose(i32),
    Language(&'static str),
    ToggleAutostart,
    ToggleAgyApprovals,
    ToggleMusic,
    ToggleSmartHide,
    ToggleLyrics,
    ToggleClipboard,
    ClipboardMax(i32),
    CatColor(usize),
    Toggle(Hookable),
    Provider(&'static str),
    Focus(Field),
    SaveKey,
    ClearKey,
}

/// What is installed, read when the window opens and after each change (it
/// reads files and runs schtasks, so never every frame).
#[derive(Default)]
pub struct Status {
    pub claude: bool,
    pub status_line: bool,
    pub agents: Vec<bool>,
    /// Antigravity's hook is there and waits long enough for a card.
    pub agy_ready: bool,
    pub autostart: bool,
    /// The chat provider's API key is stored.
    pub key_present: bool,
    pub claude_code: bool,
}

pub struct SettingsView {
    pub tab: Tab,
    /// The pointer, in the island window's coordinates.
    pub mouse: Option<(f32, f32)>,
    pub status: Status,
    hits: Vec<((f32, f32, f32, f32), SettingsAction)>,
    cat: CatBrain,
    pet: f32,
    pub focus: Option<Field>,
    pub model: TextField,
    pub key: TextField,
    pub server: TextField,
    t: f32,
    /// Every widget's springs: hovers, the sidebar highlight, toggle knobs.
    anim: Springs,
    /// Where the part being drawn has its (0, 0) in the window, and the
    /// window rectangle it is cut to: hits and hovers are kept in window
    /// coordinates, and nothing scrolled out of sight can be clicked.
    org: (f32, f32),
    cut: (f32, f32, f32, f32),
    /// The tab's (0, 0) in the window, for the cat's eyes.
    content_org: (f32, f32),
    /// How far the tab is scrolled down, and how far it can be.
    pub scroll: f32,
    max_scroll: f32,
}

pub fn to_hex(c: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

impl SettingsView {
    pub fn new(status: Status) -> Self {
        Self {
            tab: Tab::General,
            mouse: None,
            status,
            hits: Vec::new(),
            cat: CatBrain::new(),
            pet: 0.0,
            focus: None,
            model: TextField::new(120),
            key: TextField::new(300),
            server: TextField::new(200),
            t: 0.0,
            anim: Springs::default(),
            org: (0.0, 0.0),
            cut: (0.0, 0.0, 0.0, 0.0),
            content_org: (0.0, 0.0),
            scroll: 0.0,
            max_scroll: 0.0,
        }
    }

    /// Shows another tab, from its top, with no field holding the keyboard.
    pub fn set_tab(&mut self, tab: Tab) {
        if self.tab != tab {
            self.scroll = 0.0;
        }
        self.tab = tab;
        self.focus = None;
    }

    /// The mouse wheel, in notches (up is positive).
    pub fn wheel(&mut self, d: f32) {
        self.scroll = (self.scroll - d * 40.0).clamp(0.0, self.max_scroll);
    }

    /// Records a clickable rectangle drawn at `rect` in the current part.
    fn push(&mut self, rect: (f32, f32, f32, f32), action: SettingsAction) {
        let (x, y) = (rect.0 + self.org.0, rect.1 + self.org.1);
        let (cx, cy, cw, ch) = self.cut;
        let (x0, y0) = (x.max(cx), y.max(cy));
        let (x1, y1) = ((x + rect.2).min(cx + cw), (y + rect.3).min(cy + ch));
        if x1 > x0 && y1 > y0 {
            self.hits.push(((x0, y0, x1 - x0, y1 - y0), action));
        }
    }

    /// The field with the keyboard.
    pub fn field_mut(&mut self) -> Option<(Field, &mut TextField)> {
        match self.focus? {
            Field::Model => Some((Field::Model, &mut self.model)),
            Field::Key => Some((Field::Key, &mut self.key)),
            Field::Server => Some((Field::Server, &mut self.server)),
        }
    }

    /// Fills the Chat tab's fields from the settings (on opening it, on a
    /// provider change). The key field always starts empty: a stored key is
    /// never read back into the window.
    pub fn load_chat_fields(&mut self, s: &Settings) {
        let p = chat::provider_of(s);
        let model = if p == chat::ANTHROPIC { s.model.clone() } else { s.chat_models.get(p).cloned().unwrap_or_default() };
        self.model.set(&model);
        self.key.clear();
        self.server.set(match p {
            "ollama" => &s.ollama_url,
            "lmstudio" => &s.lmstudio_url,
            _ => "",
        });
        self.focus = None;
    }

    /// What was drawn clickable in the last frame, in window coordinates.
    pub fn hits(&self) -> impl Iterator<Item = ((f32, f32, f32, f32), SettingsAction)> + '_ {
        self.hits.iter().copied()
    }

    /// The cat reacts to a new colour.
    pub fn poke(&mut self) {
        self.cat.poke(Emotion::Happy);
        self.pet = 1.0;
    }

    fn hovered(&self, (x, y, w, h): (f32, f32, f32, f32)) -> bool {
        let (cx, cy, cw, ch) = self.cut;
        self.mouse.is_some_and(|(mx, my)| {
            let (lx, ly) = (mx - self.org.0, my - self.org.1);
            lx >= x && lx <= x + w && ly >= y && ly <= y + h && mx >= cx && mx <= cx + cw && my >= cy && my <= cy + ch
        })
    }

    /// How hovered a widget is, 0 → 1, on a spring (keyed by what it does).
    fn hover_k(&mut self, rect: (f32, f32, f32, f32), key: impl std::hash::Hash) -> f32 {
        let on = self.hovered(rect);
        self.anim.unit(("hover", key), if on { 1.0 } else { 0.0 })
    }

    pub fn step(&mut self, dt: f32, idle_secs: f32) {
        self.t += dt;
        self.anim.step(dt);
        self.pet = (self.pet - dt).max(0.0);
        let cursor = match self.mouse {
            Some((mx, my)) => (mx - self.content_org.0, my - self.content_org.1),
            None => (SETTINGS_W / 2.0, SETTINGS_H / 2.0),
        };
        let inputs = CatInputs {
            dt,
            cursor,
            cursor_idle: 0.0,
            cursor_near: self.mouse.is_some(),
            idle_secs,
            collapsed: false,
            playing: false,
            audio_peak: 0.0,
            title: "",
            artist: "",
            ai_thinking: false,
            celebration: self.pet,
        };
        self.cat.step(&inputs);
    }

    /// Draws Settings into the island's view area `(x, y, w, h)` (window
    /// coordinates): the tabs on the left, the chosen one, scrolled, beside.
    pub fn draw(&mut self, c: &mut Canvas, s: &Settings, (vx, vy, vw, vh): (f32, f32, f32, f32)) {
        self.hits.clear();
        self.org = (vx, vy);
        self.cut = (vx, vy, vw, vh);
        c.set_origin(vx, vy);
        c.fill_rounded_rect(0.0, 0.0, SIDEBAR_W, vh, 14.0, col(SIDEBAR, 1.0));

        c.text(&t("Settings"), 16.0, 14.0, 15.0, W::BOLD, col(INK, 1.0));
        // In groups (the first number): Whisker itself, AI, tools, reference.
        let tabs = [
            (0, Tab::General, Icon::Gear, t("General")),
            (0, Tab::Cat, Icon::Paw, t("Cat")),
            (1, Tab::Agents, Icon::Terminal, t("Agents & hooks")),
            (1, Tab::Chat, Icon::Bubble, t("Chat")),
            (2, Tab::Clipboard, Icon::Clipboard, t("Clipboard")),
            (2, Tab::Music, Icon::Speaker, t("Music")),
            (3, Tab::Shortcuts, Icon::House, t("Shortcuts")),
        ];
        let tab_y = |i: usize| 46.0 + i as f32 * 38.0 + tabs[i].0 as f32 * GROUP_GAP;
        // The highlight slides to the chosen tab.
        let on_i = tabs.iter().position(|(_, tab, _, _)| *tab == self.tab).unwrap_or(0);
        let sel = self.anim.px("side-y", tab_y(on_i));
        c.fill_rounded_rect(8.0, sel, SIDEBAR_W - 16.0, 32.0, 10.0, col(TAB_ON, 1.0));
        for (i, (_, tab, icon, label)) in tabs.iter().enumerate() {
            let rect = (8.0, tab_y(i), SIDEBAR_W - 16.0, 32.0);
            let on = self.tab == *tab;
            let hk = self.hover_k(rect, SettingsAction::Tab(*tab));
            if hk > 0.01 && !on {
                c.fill_rounded_rect(rect.0, rect.1, rect.2, rect.3, 10.0, white(0.04 * hk));
            }
            let onk = self.anim.unit(("side-on", i), if on { 1.0 } else { 0.0 });
            let a = 0.7 + 0.3 * onk.clamp(0.0, 1.0);
            icons::draw(c, *icon, rect.0 + 18.0, rect.1 + 16.0, 15.0, col(INK, a));
            c.text_fit(label, rect.0 + 36.0, rect.1 + 8.0, 13.0, W::MEDIUM, col(INK, a), rect.2 - 44.0);
            self.push(rect, SettingsAction::Tab(*tab));
        }
        c.text(concat!("v", env!("CARGO_PKG_VERSION")), 16.0, vh - 24.0, 11.0, W::NORMAL, col(DIM, 0.7));

        // The tab, cut to its pane and moved up by the scroll.
        let pane = SIDEBAR_W + 8.0;
        c.set_clip(Some((pane, 0.0, vw - pane, vh, 0.0)));
        self.cut = (vx + pane, vy, vw - pane, vh);
        self.scroll = self.scroll.clamp(0.0, self.max_scroll);
        // The tabs put their title at y = 24: it sits 10 below the pane's top.
        let (ox, oy) = (vx, vy - 14.0 - self.scroll.round());
        self.org = (ox, oy);
        self.content_org = (ox, oy);
        c.set_origin(ox, oy);
        let x = pane + 20.0;
        let w = vw - x - 20.0;
        let bottom = match self.tab {
            Tab::General => self.general(c, s, x, w),
            Tab::Cat => self.cat_tab(c, s, x, w),
            Tab::Music => self.music_tab(c, s, x, w),
            Tab::Clipboard => self.clipboard_tab(c, s, x, w),
            Tab::Chat => self.chat_tab(c, s, x, w),
            Tab::Agents => self.agents(c, s, x, w),
            Tab::Shortcuts => self.shortcuts(c, x, w),
        };
        // Taller than the pane: it scrolls, and a thin bar says how far.
        self.max_scroll = (bottom - 14.0 + 16.0 - vh).max(0.0);
        c.set_origin(vx, vy);
        c.set_clip(None);
        if self.max_scroll > 0.0 {
            let content = vh + self.max_scroll;
            let bh = (vh * vh / content).max(28.0);
            let by = (vh - bh) * (self.scroll / self.max_scroll);
            c.fill_rounded_rect(vw - 5.0, by + 4.0, 3.0, bh - 8.0, 1.5, white(0.18));
        }
        c.set_origin(0.0, 0.0);
    }

    fn title(&self, c: &mut Canvas, text: &str, x: f32) -> f32 {
        c.text(text, x, 24.0, 17.0, W::SEMIBOLD, col(INK, 1.0));
        64.0
    }

    /// A row's label and hint; returns the y of its control's centre.
    fn row(&self, c: &mut Canvas, x: f32, y: f32, w: f32, label: &str, hint: &str) -> f32 {
        let ly = if hint.is_empty() { y + 12.0 } else { y + 4.0 };
        c.text_fit(label, x, ly, 13.0, W::MEDIUM, col(INK, 1.0), w - 150.0);
        if !hint.is_empty() {
            c.text_fit(hint, x, y + 22.0, 11.0, W::NORMAL, col(DIM, 1.0), w - 150.0);
        }
        c.draw_line(x, y + 44.0, x + w, y + 44.0, 1.0, white(0.05));
        y + 20.0
    }

    fn toggle(&mut self, c: &mut Canvas, right: f32, cy: f32, on: bool, action: SettingsAction) {
        let (tw, th) = (38.0, 22.0);
        let rect = (right - tw, cy - th / 2.0, tw, th);
        let hk = self.hover_k(rect, action);
        // The knob slides over with a little bounce; the track's colour follows it.
        let k = self.anim.unit(("toggle", action), if on { 1.0 } else { 0.0 });
        let kc = k.clamp(0.0, 1.0);
        c.fill_rounded_rect(rect.0, rect.1, tw, th, th / 2.0, white(0.13 + 0.07 * hk));
        c.fill_rounded_rect(rect.0, rect.1, tw, th, th / 2.0, col(ACCENT_RGB, kc * (1.0 - 0.1 * hk)));
        let kx = rect.0 + th / 2.0 + (tw - th) * k;
        c.fill_circle(kx, cy, th / 2.0 - 3.0, col(INK, 1.0));
        self.push(rect, action);
    }

    /// A labelled toggle on a row of its own; returns the next row's y.
    #[allow(clippy::too_many_arguments)]
    fn toggle_row(&mut self, c: &mut Canvas, x: f32, y: f32, w: f32, label: &str, hint: &str, on: bool, action: SettingsAction) -> f32 {
        let cy = self.row(c, x, y, w, &t(label), &t(hint));
        self.toggle(c, x + w, cy, on, action);
        y + 46.0
    }

    /// `−  value  +`, right-aligned.
    fn stepper(&mut self, c: &mut Canvas, right: f32, cy: f32, value: &str, minus: SettingsAction, plus: SettingsAction) {
        let bw = 26.0;
        let vw = 56.0;
        let x0 = right - bw * 2.0 - vw;
        for (bx, label, action) in [(x0, "−", minus), (right - bw, "+", plus)] {
            let rect = (bx, cy - bw / 2.0, bw, bw);
            let hk = self.hover_k(rect, action);
            c.fill_rounded_rect(rect.0, rect.1, bw, bw, 8.0, white(0.08 + 0.07 * hk));
            c.text_centered(label, bx + bw / 2.0, cy - 9.0, 15.0, W::MEDIUM, col(INK, 1.0));
            self.push(rect, action);
        }
        c.text_centered(value, x0 + bw + vw / 2.0, cy - 8.0, 13.0, W::MEDIUM, col(INK, 1.0));
    }

    /// A pill button, right-aligned; returns nothing.
    fn button(&mut self, c: &mut Canvas, right: f32, cy: f32, label: &str, primary: bool, action: SettingsAction) {
        let tw = c.measure(label, 12.5, W::MEDIUM);
        let (bw, bh) = (tw + 26.0, 28.0);
        let rect = (right - bw, cy - bh / 2.0, bw, bh);
        let hk = self.hover_k(rect, action);
        let (bg, fg) = if primary { (col(INK, 1.0 - 0.12 * hk), col(BG, 1.0)) } else { (white(0.09 + 0.06 * hk), col(INK, 1.0)) };
        c.fill_rounded_rect(rect.0, rect.1, bw, bh, bh / 2.0, bg);
        c.text(label, rect.0 + 13.0, rect.1 + (bh - 15.0) / 2.0, 12.5, W::MEDIUM, fg);
        self.push(rect, action);
    }

    /// Returns the y under its last line.
    fn general(&mut self, c: &mut Canvas, s: &Settings, x: f32, w: f32) -> f32 {
        use SettingsAction as A;
        let right = x + w;
        let mut y = self.title(c, &t("General"), x);
        // The island itself, sessions, sound, then what is set once.
        y = self.toggle_row(c, x, y, w, "Open on hover", "The island opens when the pointer rests on it.", s.open_on_hover, A::ToggleHover);
        let cy = self.row(c, x, y, w, &t("Close the island after"), &t("Seconds without activity."));
        self.stepper(c, right, cy, &format!("{} s", s.auto_close_interval), A::AutoClose(-5), A::AutoClose(5));
        y += 46.0;
        y = self.toggle_row(c, x, y, w, "Smart auto-hide", "Slides away when a window needs the top of the screen.", s.smart_hide, A::ToggleSmartHide);
        y = self.toggle_row(c, x, y, w, "Show the clock", "The time in the compact island.", s.show_clock, A::ToggleClock);
        y += GROUP_GAP;

        y = self.toggle_row(c, x, y, w, "Click opens the session", "A click on a session brings its terminal forward.", s.click_opens_window, A::ToggleClickOpens);
        y = self.toggle_row(c, x, y, w, "Alerts from every pill", "Off: only the main pill opens the island.", s.alerts_from_all_pills, A::ToggleAllAlerts);
        y += GROUP_GAP;

        y = self.toggle_row(c, x, y, w, "Sounds", "Short chimes when something happens.", s.sound_enabled, A::ToggleSound);
        let cy = self.row(c, x, y, w, &t("Volume"), "");
        let pct = format!("{}%", (s.sound_volume * 100.0 / 0.25).round().clamp(0.0, 100.0) as i32);
        self.stepper(c, right, cy, &pct, A::Volume(-1), A::Volume(1));
        y += 46.0 + GROUP_GAP;

        let cy = self.row(c, x, y, w, &t("Language"), "");
        let langs: [(&'static str, String); 3] = [("", t("System")), ("en", "English".into()), ("id", "Indonesia".into())];
        let mut bx = right;
        for (code, label) in langs.iter().rev() {
            let tw = c.measure(label, 12.0, W::MEDIUM) + 20.0;
            bx -= tw;
            let rect = (bx, cy - 13.0, tw, 26.0);
            let on = s.language == *code;
            let hk = self.hover_k(rect, A::Language(code));
            let onk = self.anim.unit(("lang", *code), if on { 1.0 } else { 0.0 }).clamp(0.0, 1.0);
            c.fill_rounded_rect(rect.0, rect.1, rect.2, rect.3, 13.0, white(0.08 * hk * (1.0 - onk)));
            c.fill_rounded_rect(rect.0, rect.1, rect.2, rect.3, 13.0, col(ACCENT_RGB, onk));
            c.text(label, bx + 10.0, cy - 7.5, 12.0, W::MEDIUM, col(INK, 0.75 + 0.25 * onk));
            self.push(rect, A::Language(code));
            bx -= 4.0;
        }
        y += 46.0;
        self.toggle_row(c, x, y, w, "Start with Windows", "", self.status.autostart, A::ToggleAutostart)
    }

    /// Returns the y under its last line.
    fn cat_tab(&mut self, c: &mut Canvas, s: &Settings, x: f32, w: f32) -> f32 {
        let y = self.title(c, &t("Cat"), x);
        c.text_fit(&t("Whisker's colour in the island."), x, y - 18.0, 12.0, W::NORMAL, col(DIM, 1.0), w);
        let color = hex(&s.cat_color);
        let (cx, cy) = (x + w / 2.0, y + 150.0);
        c.fill_radial_glow(cx, cy, 170.0, col(color, 0.10));
        cat::draw_cat(c, &self.cat, cx, cy, 3.6, color, ACCENT_RGB, &DARK);

        let n = cat::CAT_COLORS.len() as f32;
        let gap = 14.0;
        let d = 34.0;
        let total = n * d + (n - 1.0) * gap;
        let sy = y + 320.0;
        for (i, rgb) in cat::CAT_COLORS.iter().enumerate() {
            let sx = x + (w - total) / 2.0 + i as f32 * (d + gap);
            let rect = (sx, sy, d, d);
            let on = to_hex(*rgb).eq_ignore_ascii_case(&s.cat_color);
            let hk = self.hover_k(rect, SettingsAction::CatColor(i));
            // The chosen colour's ring pops in with a little bounce.
            let onk = self.anim.unit(("swatch", i), if on { 1.0 } else { 0.0 });
            let ring = (onk * 0.9).max(0.3 * hk);
            if ring > 0.01 {
                let a = if onk > 0.05 { mix([0x80, 0x80, 0x80], INK, onk.clamp(0.0, 1.0)) } else { [255, 255, 255] };
                c.stroke_circle(sx + d / 2.0, sy + d / 2.0, d / 2.0 + 1.0 + 3.0 * onk.max(hk), 2.0, col(a, ring.clamp(0.0, 1.0)));
            }
            c.fill_circle(sx + d / 2.0, sy + d / 2.0, d / 2.0 * (1.0 + 0.06 * hk), col(*rgb, 1.0));
            self.push(rect, SettingsAction::CatColor(i));
        }
        sy + d + 8.0
    }

    /// Returns the y under its last line.
    fn music_tab(&mut self, c: &mut Canvas, s: &Settings, x: f32, w: f32) -> f32 {
        use SettingsAction as A;
        let right = x + w;
        let mut y = self.title(c, &t("Music"), x);
        let toggles = [
            (t("Music in the notch"), t("The song playing, with its spectrum on the right."), s.music_in_notch, A::ToggleMusic),
            (t("Lyrics"), t("Synced lyrics from LRCLIB, in the notch and on Home."), s.lyrics_in_notch, A::ToggleLyrics),
        ];
        for (label, hint, on, action) in toggles {
            let cy = self.row(c, x, y, w, &label, &hint);
            self.toggle(c, right, cy, on, action);
            y += 46.0;
        }
        c.text_wrapped(
            &t("Works with any player Windows knows about: Spotify, a browser tab, Media Player. Lyrics are looked up on lrclib.net by title and artist."),
            x,
            y + 14.0,
            w,
            11.5,
            W::NORMAL,
            col(DIM, 1.0),
            17.0,
            4,
        );
        y + 14.0 + 4.0 * 17.0
    }

    /// Returns the y under its last line.
    fn clipboard_tab(&mut self, c: &mut Canvas, s: &Settings, x: f32, w: f32) -> f32 {
        use SettingsAction as A;
        let right = x + w;
        let mut y = self.title(c, &t("Clipboard"), x);
        let cy = self.row(c, x, y, w, &t("Clipboard history"), &t("Keeps the text, pictures and files you copy."));
        self.toggle(c, right, cy, s.clipboard_history, A::ToggleClipboard);
        y += 46.0;
        let cy = self.row(c, x, y, w, &t("Items kept"), &t("Pinned items don't count and are never dropped."));
        self.stepper(c, right, cy, &s.clipboard_max.to_string(), A::ClipboardMax(-25), A::ClipboardMax(25));
        y += 46.0;
        c.text_wrapped(
            &t("Open it with the clipboard tab in the island or Ctrl+Alt+V. The history stays on this PC (%LOCALAPPDATA%\\Whisker\\clipboard). Apps that ask to stay out of clipboard history, like password managers, are skipped."),
            x,
            y + 14.0,
            w,
            11.5,
            W::NORMAL,
            col(DIM, 1.0),
            17.0,
            5,
        );
        y + 14.0 + 5.0 * 17.0
    }

    /// A one-line text field; `masked` shows dots.
    #[allow(clippy::too_many_arguments)]
    fn field(&mut self, c: &mut Canvas, x: f32, y: f32, w: f32, which: Field, placeholder: &str, masked: bool) {
        let h = 32.0;
        let rect = (x, y, w, h);
        let on = self.focus == Some(which);
        let hk = self.hover_k(rect, SettingsAction::Focus(which));
        let fk = self.anim.unit(("field", which), if on { 1.0 } else { 0.0 }).clamp(0.0, 1.0);
        c.fill_rounded_rect(x, y, w, h, 9.0, white(0.06 + 0.02 * hk + 0.02 * fk));
        if fk > 0.01 {
            c.stroke_rounded_rect(x + 0.5, y + 0.5, w - 1.0, h - 1.0, 8.5, 1.0, col(ACCENT_RGB, 0.8 * fk));
        }
        self.push(rect, SettingsAction::Focus(which));
        let f = match which {
            Field::Model => &self.model,
            Field::Key => &self.key,
            Field::Server => &self.server,
        };
        let (shown, before) = if masked {
            ("•".repeat(f.text.chars().count()), "•".repeat(f.caret))
        } else {
            (f.text.clone(), f.before_caret().to_string())
        };
        let inner = w - 24.0;
        let bw = c.measure(&before, 12.5, W::NORMAL);
        let shift = (bw - inner + 4.0).max(0.0);
        c.set_clip(Some((x + 6.0, y, w - 12.0, h, 0.0)));
        if shown.is_empty() {
            c.text_fit(placeholder, x + 12.0, y + 8.0, 12.5, W::NORMAL, col(DIM, 0.8), inner);
        } else {
            c.text(&shown, x + 12.0 - shift, y + 8.0, 12.5, W::NORMAL, col(INK, 1.0));
        }
        if on && (self.t * 1.8).fract() < 0.6 {
            c.fill_rect(x + 12.0 - shift + bw, y + 8.0, 1.5, 16.0, col(INK, 0.9));
        }
        c.set_clip(None);
    }

    /// Returns the y under its last line.
    fn chat_tab(&mut self, c: &mut Canvas, s: &Settings, x: f32, w: f32) -> f32 {
        let right = x + w;
        let mut y = self.title(c, &t("Chat"), x);
        c.text_fit(&t("Who answers in the island's chat (Ctrl+Alt+C)."), x, y - 18.0, 12.0, W::NORMAL, col(DIM, 1.0), w);
        y += 8.0;
        let current = chat::provider_of(s);
        let mut bx = x;
        for (id, name) in chat::providers() {
            let tw = c.measure(name, 12.0, W::MEDIUM) + 22.0;
            if bx + tw > right {
                bx = x;
                y += 34.0;
            }
            let rect = (bx, y, tw, 28.0);
            let on = id == current;
            let hk = self.hover_k(rect, SettingsAction::Provider(id));
            let onk = self.anim.unit(("provider", id), if on { 1.0 } else { 0.0 }).clamp(0.0, 1.0);
            c.fill_rounded_rect(rect.0, rect.1, tw, 28.0, 14.0, white(0.07 + 0.05 * hk));
            c.fill_rounded_rect(rect.0, rect.1, tw, 28.0, 14.0, col(ACCENT_RGB, onk));
            c.text(name, bx + 11.0, y + 6.5, 12.0, W::MEDIUM, col(INK, 0.8 + 0.2 * onk));
            self.push(rect, SettingsAction::Provider(id));
            bx += tw + 6.0;
        }
        y += 50.0;

        c.text(&t("Model"), x, y, 13.0, W::MEDIUM, col(INK, 1.0));
        y += 22.0;
        let default = if current == chat::ANTHROPIC {
            chat::DEFAULT_MODEL.to_string()
        } else {
            chat::compat(current).map(|p| p.default_model.to_string()).unwrap_or_default()
        };
        let hint = if default.is_empty() { t("First model the server has loaded") } else { default };
        self.field(c, x, y, w, Field::Model, &hint, false);
        y += 50.0;

        let compat = chat::compat(current);
        let local = compat.is_some_and(|p| p.key.is_none());
        if local {
            c.text(&t("Server address"), x, y, 13.0, W::MEDIUM, col(INK, 1.0));
            y += 22.0;
            let usual = if current == "ollama" { "http://127.0.0.1:11434" } else { "http://127.0.0.1:1234" };
            self.field(c, x, y, w, Field::Server, usual, false);
            y += 44.0;
            c.text_fit(&t("Runs on this computer: nothing leaves it."), x, y, 11.5, W::NORMAL, col(DIM, 1.0), w);
            return y + 18.0;
        }
        c.text(&t("API key"), x, y, 13.0, W::MEDIUM, col(INK, 1.0));
        let state = if self.status.key_present { t("Saved in Windows Credential Manager") } else { t("Not set") };
        let sw = c.measure(&state, 11.5, W::NORMAL);
        c.text(&state, right - sw, y + 1.5, 11.5, W::NORMAL, if self.status.key_present { col(GREEN, 1.0) } else { col(DIM, 1.0) });
        y += 22.0;
        let save_w = 140.0;
        let placeholder = if self.status.key_present { t("Paste a new key to replace it") } else { t("Paste your key") };
        self.field(c, x, y, w - save_w, Field::Key, &placeholder, true);
        let cy = y + 16.0;
        if self.status.key_present {
            self.button(c, right, cy, &t("Remove"), false, SettingsAction::ClearKey);
        }
        if !self.key.text.is_empty() {
            let rw = if self.status.key_present { c.measure(&t("Remove"), 12.5, W::MEDIUM) + 32.0 } else { 0.0 };
            self.button(c, right - rw, cy, &t("Save"), true, SettingsAction::SaveKey);
        }
        y += 46.0;
        if current == chat::ANTHROPIC {
            let note = if self.status.claude_code {
                t("Without a key, your own Claude Code answers, on your subscription.")
            } else {
                t("Add a key, or install Claude Code to chat on your subscription.")
            };
            let lines = c.wrap_lines(&note, w, 11.5, W::NORMAL, 3);
            for (i, line) in lines.iter().enumerate() {
                c.text(line, x, y + i as f32 * 17.0, 11.5, W::NORMAL, col(DIM, 1.0));
            }
            y += lines.len() as f32 * 17.0;
        }
        y
    }

    /// Returns the y under its last line.
    fn agents(&mut self, c: &mut Canvas, s: &Settings, x: f32, w: f32) -> f32 {
        let right = x + w;
        let mut y = self.title(c, &t("Agents & hooks"), x);
        c.text_fit(&t("Each change shows the diff first and keeps a dated backup."), x, y - 18.0, 12.0, W::NORMAL, col(DIM, 1.0), w);
        y += 6.0;
        let mut rows: Vec<(String, bool, Hookable)> = vec![
            ("Claude Code".into(), self.status.claude, Hookable::Claude),
            (t("Plan usage (status line)"), self.status.status_line, Hookable::StatusLine),
        ];
        for (i, a) in Agent::ALL.iter().enumerate() {
            rows.push((a.name().into(), self.status.agents.get(i).copied().unwrap_or(false), Hookable::Agent(i)));
        }
        for (label, on, what) in rows {
            let cy = y + 17.0;
            c.fill_circle(x + 4.0, cy, 4.0, if on { col(GREEN, 1.0) } else { white(0.18) });
            c.text_fit(&label, x + 18.0, cy - 9.0, 13.0, W::MEDIUM, col(INK, 1.0), w - 140.0);
            let label = if on { t("Remove") } else { t("Install") };
            self.button(c, right, cy, &label, !on, SettingsAction::Toggle(what));
            c.draw_line(x, y + 36.0, right, y + 36.0, 1.0, white(0.04));
            y += 37.0;
            if matches!(what, Hookable::Agent(i) if Agent::ALL[i] == Agent::Antigravity) {
                let hint = if self.status.agy_ready {
                    t("A card asks about commands Antigravity has no rule for.")
                } else {
                    t("Install Antigravity's hook above to use this.")
                };
                let cy = self.row(c, x + 18.0, y, w - 18.0, &t("Approve commands from the island"), &hint);
                self.toggle(c, right, cy, s.agy_approvals_enabled, SettingsAction::ToggleAgyApprovals);
                y += 46.0;
            }
        }
        y
    }

    /// Returns the y under its last line.
    fn shortcuts(&mut self, c: &mut Canvas, x: f32, w: f32) -> f32 {
        let mut y = self.title(c, &t("Shortcuts"), x);
        let rows = [
            ("Ctrl+Alt+N", t("Show or hide the island")),
            ("Ctrl+Alt+A", t("Open the waiting card")),
            ("Ctrl+Alt+T", t("Bring the session's terminal forward")),
            ("Ctrl+Alt+← / →", t("Previous / next pill")),
            ("Ctrl+Alt+C", t("Open the chat")),
            ("Ctrl+Alt+V", t("Search the clipboard history")),
            ("Ctrl+Alt+S", t("Mute")),
            ("Y / N", t("Allow / deny, on a card")),
            ("1–9, Enter", t("Pick an answer, then send")),
            ("Esc", t("Close the island")),
        ];
        for (keys, what) in rows {
            let kw = c.measure(keys, 12.0, W::SEMIBOLD) + 16.0;
            c.fill_rounded_rect(x, y, kw, 24.0, 7.0, white(0.08));
            c.text(keys, x + 8.0, y + 4.5, 12.0, W::SEMIBOLD, col(INK, 1.0));
            c.text_fit(&what, x + 150.0, y + 4.5, 13.0, W::NORMAL, col(INK, 0.85), w - 150.0);
            y += 34.0;
        }
        y += 20.0;
        let credit = t("Whisker is built on Coucou's code (MIT licence, see NOTICE.md). The cat is Whisker's own.");
        let lines = c.wrap_lines(&credit, w, 11.5, W::NORMAL, 4);
        for (i, line) in lines.iter().enumerate() {
            c.text(line, x, y + i as f32 * 17.0, 11.5, W::NORMAL, col(DIM, 1.0));
        }
        y + lines.len() as f32 * 17.0
    }
}

