//! The island: geometry, drawing and hit-testing — a port of Coucou's island
//! views (island/island.ts, views/views.ts, core/layout.ts; MIT, see
//! THIRD-PARTY-LICENSES.md) drawn with Direct2D, with Whisker's cat in place of Coucou's
//! mascot. Immediate mode: every frame draws from `AppState` and records the
//! clickable rectangles it drew.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Instant;

use crate::core::activity::{Activity, Kind};
use crate::core::diff::{self, DiffKind, DiffLine, Step};
use crate::core::fsm::FsmState;
use crate::core::i18n::t;
use crate::core::lyrics::Lyrics;
use crate::core::pills::{self, Category, Source};
use crate::core::state::{Approval, AppState, Badge, BotState, Mode, Task, View};
use crate::ui::canvas::{island_path, Canvas};
use crate::ui::text::FontWeight as W;
use crate::ui::cat::{self, CatBrain, CatInputs, Emotion};
use crate::ui::icons::{self, Icon};
use crate::ui::icons_motion;
use crate::ui::settings::{SettingsView, Status, SETTINGS_H, SETTINGS_W};
use crate::ui::spring::{mix, Spring, Springs, CAT, ISLAND, PANEL, PART};
use crate::ui::theme::{self, col, hex, white, DARK};

mod lyrics;
mod notes;
mod weather;
pub use notes::{MenuCmd, NoteCmd};

/// The window: fixed, the island is drawn inside it, glued to the top edge.
/// Wide and tall enough for the biggest island (Notes, maximized) and its ears.
pub const PANEL_W: f32 = 960.0;
pub const PANEL_H: f32 = 518.0;
/// Where a view starts, under the tabs: as far from them (they end at 40) as
/// it is from the island's sides and bottom.
pub const VIEW_TOP: f32 = 50.0;
/// The views' heights count a header of 42: what the space above adds to them.
const TAB_SPACE: f32 = VIEW_TOP - 42.0;
pub const COMPACT_W: f32 = 288.0;
pub const NOTCH_H: f32 = 38.0;
pub const EXPANDED_W: f32 = 640.0;
/// Home: wide and low, two panels side by side (the session, the weather).
const HOME_W: f32 = 760.0;
const HOME_H: f32 = 120.0;
const HOME_GAP: f32 = 10.0;
/// The other pills, in a row under the panels.
const PILL_H: f32 = 28.0;
/// The closed island: whisker-old's notch, Whisker's face in the middle.
pub const CLOSED_W: f32 = 200.0;
pub const CLOSED_H: f32 = 38.0;
/// The notch while a song plays: the cat on the left, the lyric (or title)
/// in the middle, the spectrum on the right; as wide as the text needs.
const MUSIC_LEFT: f32 = 70.0;
const MUSIC_RIGHT: f32 = 46.0;
const MUSIC_MIN_W: f32 = 240.0;
const MUSIC_MAX_W: f32 = 700.0;
const LYRIC_FONT: f32 = 13.0;
const TRACK_FONT: f32 = 12.0;
/// The music player card on Home, at the top, and the gap under it.
const PLAYER_H: f32 = 164.0;
const PLAYER_GAP: f32 = 10.0;
/// Its lyrics column, on the right.
const PLAYER_LYRICS_W: f32 = 268.0;
/// The song's column beside them, and the volume shown in their place.
const PLAYER_SONG_W: f32 = 256.0;
const PLAYER_VOLUME_W: f32 = 150.0;
const ROUNDED_CORNER: f32 = 18.0;
const EXPANDED_CORNER: f32 = 36.0;
/// The curve into the screen's top edge, as a share of the bottom corners.
const EAR: f32 = 0.55;
/// The cards inside, 10 from the edge: their corners follow the island's.
const CARD_R: f32 = EXPANDED_CORNER - 10.0;
/// A fresh permission card ignores clicks for a moment: a click meant for
/// the window underneath must not land on Allow.
const CLICK_GUARD: f32 = 0.6;
/// The first step of a move, after the island sat still.
const FIRST_STEP: f32 = 1.0 / 120.0;

const INK: [u8; 3] = [0xF5, 0xF6, 0xF8];
const DIM: [u8; 3] = [0x93, 0x98, 0xA1];
const DIM3: [u8; 3] = [0x6B, 0x70, 0x79];
const CARD: [u8; 3] = [0x14, 0x15, 0x18];
const CARD_FLAT: [u8; 3] = [0x0E, 0x0F, 0x11];
const TAB_ON: [u8; 3] = [0x1D, 0x1F, 0x23];
/// The tab strip: a dark track holding the icons, the active tab a white chip.
const TAB_TRACK: [u8; 3] = [0x1C, 0x1C, 0x1E];
const TAB_CHIP: [u8; 3] = [0xFF, 0xFF, 0xFF];
const TAB_INK_ON: [u8; 3] = [0x0B, 0x0B, 0x0C];
const TABS: usize = 6;
/// A tab showing only its icon, and the space between two.
const TAB_W: f32 = 30.0;
const TAB_GAP: f32 = 4.0;
const TAB_FONT: f32 = 12.0;
const WASH_AMBER: [u8; 3] = [0xF5, 0xA5, 0x24];
const WASH_CYAN: [u8; 3] = [0x22, 0xD3, 0xEE];
const WASH_RED: [u8; 3] = [0xF4, 0x50, 0x5E];
const WASH_GREEN: [u8; 3] = [0x22, 0xC5, 0x5E];
/// The clipboard list: a row's height and the list's visible height (the
/// app scrolls the selected row into view with them).
pub const CLIP_ROW_H: f32 = 42.0;
pub const CLIP_LIST_H: f32 = 300.0 - 52.0 - 48.0 - 30.0;

#[derive(Debug, Clone, PartialEq, Hash)]
pub enum Action {
    /// A click on the island itself (compact: opens it).
    Island,
    Collapse,
    Fold,
    ToggleSound,
    SetView(View),
    Focus(String),
    Decide(bool),
    AnswerInTerminal,
    Pick(usize),
    ConfirmPicks,
    OpenTerminal,
    OpenTarget,
    OpenDiff(u64),
    CloseDiff,
    OpenSettings,
    /// A click inside Settings.
    Settings(crate::ui::settings::SettingsAction),
    /// The chat: open it, give its field the keyboard, send, start over, drop the file.
    OpenChat,
    FocusChat,
    SendChat,
    NewChat,
    DetachFile,
    /// The Shelf: open it, pick files to send, open (or fetch) one, the invite.
    OpenShelf,
    ShelfSend,
    ShelfOpen(String),
    ShelfPasteInvite,
    ShelfCopyInvite,
    /// The clipboard history: open it, type in its search, copy an item
    /// back, pin or delete one, clear the unpinned ones.
    OpenClipboard,
    FocusClipSearch,
    ClipCopy(u64),
    ClipPin(u64),
    ClipDelete(u64),
    ClipClear,
    /// The Weather tab (also the Home card), and asking BMKG again.
    OpenWeather,
    WeatherRefresh,
    /// The Home player's buttons.
    Media(crate::platform::media::Command),
    TogglePlayerLyrics,
    PlayerShuffle,
    PlayerRepeat,
    /// The player's timeline and volume, dragged.
    PlayerSeek,
    PlayerVolume,
    /// Notes: open the view, make a note (also from the tabs' +), open one
    /// from the list, switch or close a tab, pin, trash, restore, delete
    /// forever, show the trash, type in the search, click on the page, the
    /// toolbar's commands and dropdowns, grow the island.
    OpenNotes,
    NotesNew,
    NotesNewTab,
    NotesOpen(u64),
    NotesTab(u64),
    NotesCloseTab(u64),
    NotesPin(u64),
    NotesTrash(u64),
    NotesRestore(u64),
    NotesDeleteForever(u64),
    NotesToggleTrash,
    NotesFocusSearch,
    NotesEditor,
    NotesCmd(NoteCmd),
    NotesMenu(crate::core::notes::Menu),
    NotesPick(MenuCmd),
    NotesCloseMenu,
    NotesMaximize,
    /// A click that does nothing (it only keeps the island's own click away).
    NotesNoop,
}

/// A chat message as drawn: who says it, its lines, and the widest one's width.
type ChatBlock = (crate::core::chat::Role, Vec<String>, f32);

pub struct Island {
    w: Spring,
    h: Spring,
    r: Spring,
    /// Pointer in window coordinates, while it is over the window.
    pub mouse: Option<(f32, f32)>,
    /// Pointer anywhere, in window coordinates (the cat follows it).
    pub cursor: (f32, f32),
    cursor_moved: f32,
    hits: Vec<((f32, f32, f32, f32), Action)>,
    pub cat: CatBrain,
    minis: HashMap<String, CatBrain>,
    card_for: Option<String>,
    card_age: f32,
    /// The request whose card showed all of what Allow authorises.
    card_whole: Option<String>,
    seen_states: HashMap<String, BotState>,
    pub diff_scroll: f32,
    /// The diff on screen and how long it has been there (it types itself in).
    diff_shown: Option<u64>,
    diff_age: f32,
    /// The view on screen; its content fades in on `fade` (0 → 1).
    view_seen: Option<View>,
    fade: Spring,
    /// Every widget's own springs: hovers, the tab highlight, scrolling.
    anim: Springs,
    t: f32,
    pub cat_color: [u8; 3],
    /// The width the music text wants (measured while drawing).
    music_text_w: f32,
    /// How far the island has slid up out of the way (smart auto-hide).
    lift: Spring,
    /// Where the notch has its cat: 0 large in the middle, 100 small at the left, beside words.
    side: Spring,
    /// The width whose left end that is: never the open island's.
    side_w: f32,
    /// Smart auto-hide wants the island out of the way.
    pub hide: bool,
    /// The player's lyrics, wrapped to its column, and their motion.
    lyric_flow: Option<lyrics::LyricFlow>,
    /// What the notch says a session does, what it said before, and the change
    /// from one to the other (0 → 100, then still); how long each icon has moved.
    doing: Option<Activity>,
    did: Option<Activity>,
    doing_in: Spring,
    doing_t: f32,
    did_t: f32,
    /// The player's timeline and volume bars as last drawn: left end, width.
    seek_bar: (f32, f32),
    volume_bar: (f32, f32),
    /// The conversation wrapped to its column, and the hash of what it was made from.
    chat_wrap: (u64, Vec<ChatBlock>),
    /// Notes: laid-out paragraphs (by content), the page as last drawn,
    /// the page's and the list's scroll, and where things were drawn.
    #[allow(clippy::type_complexity)]
    notes_cache: HashMap<u64, (std::rc::Rc<crate::ui::text::RichLayout>, std::rc::Rc<Vec<usize>>, u64)>,
    notes_geo: Vec<notes::NoteGeo>,
    notes_tick: u64,
    pub notes_scroll: f32,
    /// Scroll the page so the caret shows (after typing or moving it).
    pub notes_follow: bool,
    pub notes_list_scroll: f32,
    notes_list_rect: (f32, f32, f32, f32),
    notes_page_rect: (f32, f32, f32, f32),
    notes_anchor: Vec<(crate::core::notes::Menu, f32, f32)>,
    notes_shown: Option<u64>,
    /// The tab strip: how far it is scrolled, where it is, the tab it last showed.
    pub notes_tab_scroll: f32,
    notes_tab_rect: (f32, f32, f32, f32),
    notes_tab_seen: Option<u64>,
    /// Momentum of the tab strip (px/s): a flick or a turn of the wheel
    /// glides on and slows down.
    notes_tab_vel: f32,
    /// The tab strip is held by the mouse (its speed is measured, not coasted).
    pub notes_tab_dragging: bool,
    notes_tab_last: f32,
    /// Where the header's tabs were last drawn.
    tab_hits: [(f32, f32, f32, f32); TABS],
    /// Settings, shown in the island (the gear in the header).
    pub settings: SettingsView,
}

impl Default for Island {
    fn default() -> Self {
        Self::new()
    }
}

impl Island {
    pub fn new() -> Self {
        Self {
            w: Spring::new(CLOSED_W, ISLAND),
            h: Spring::new(0.0, ISLAND),
            r: Spring::new(ROUNDED_CORNER, ISLAND),
            mouse: None,
            cursor: (PANEL_W / 2.0, 0.0),
            cursor_moved: 0.0,
            hits: vec![],
            cat: CatBrain::new(),
            minis: HashMap::new(),
            card_for: None,
            card_age: 0.0,
            card_whole: None,
            seen_states: HashMap::new(),
            diff_scroll: 0.0,
            diff_shown: None,
            diff_age: 0.0,
            view_seen: None,
            fade: Spring::new(100.0, PART),
            anim: Springs::default(),
            t: 0.0,
            cat_color: [255, 255, 255],
            music_text_w: 0.0,
            lyric_flow: None,
            doing: None,
            did: None,
            doing_in: Spring::new(100.0, PANEL),
            doing_t: 0.0,
            did_t: 0.0,
            seek_bar: (0.0, 1.0),
            volume_bar: (0.0, 1.0),
            chat_wrap: (0, Vec::new()),
            lift: Spring::new(0.0, ISLAND),
            side: Spring::new(0.0, CAT),
            side_w: CLOSED_W,
            hide: false,
            notes_cache: HashMap::new(),
            notes_geo: Vec::new(),
            notes_tick: 0,
            notes_scroll: 0.0,
            notes_follow: false,
            notes_list_scroll: 0.0,
            notes_list_rect: (0.0, 0.0, 0.0, 0.0),
            notes_page_rect: (0.0, 0.0, 0.0, 0.0),
            notes_anchor: Vec::new(),
            notes_shown: None,
            notes_tab_scroll: 0.0,
            notes_tab_rect: (0.0, 0.0, 0.0, 0.0),
            notes_tab_seen: None,
            notes_tab_vel: 0.0,
            notes_tab_dragging: false,
            notes_tab_last: 0.0,
            tab_hits: Default::default(),
            settings: SettingsView::new(Status::default()),
        }
    }

    // ── Geometry ────────────────────────────────────────────────────────────

    pub fn target(&self, st: &AppState) -> (f32, f32, f32) {
        match st.mode {
            Mode::Hidden if st.music_shown() => {
                ((MUSIC_LEFT + self.music_text_w + MUSIC_RIGHT).clamp(MUSIC_MIN_W, MUSIC_MAX_W), NOTCH_H, ROUNDED_CORNER)
            }
            Mode::Hidden => (CLOSED_W, CLOSED_H, ROUNDED_CORNER),
            Mode::Compact => (COMPACT_W, NOTCH_H, ROUNDED_CORNER),
            Mode::Expanded if st.view == View::Settings => (SETTINGS_W, SETTINGS_H + TAB_SPACE, EXPANDED_CORNER),
            Mode::Expanded if st.view == View::Weather => {
                (crate::core::state::WEATHER_W, crate::core::state::WEATHER_H + TAB_SPACE, EXPANDED_CORNER)
            }
            Mode::Expanded if st.view == View::Notes => {
                let (w, h) = Self::notes_size(st);
                (w, h + TAB_SPACE, EXPANDED_CORNER)
            }
            Mode::Expanded if is_home(st) => {
                let mut h = VIEW_TOP + HOME_H + 10.0;
                if has_player(st) {
                    h += PLAYER_H + PLAYER_GAP;
                }
                if !other_pills(st).is_empty() {
                    h += HOME_GAP + PILL_H;
                }
                (HOME_W, h, EXPANDED_CORNER)
            }
            Mode::Expanded => {
                let mut h = st.view.height();
                if st.view == View::Question && st.pending.as_ref().is_some_and(|p| p.questions.is_none()) {
                    h = 160.0;
                }
                // The greeting has no tabs.
                if st.view != View::Greeting {
                    h += TAB_SPACE;
                }
                (EXPANDED_W, h, EXPANDED_CORNER)
            }
        }
    }

    /// The island's rectangle now, in window coordinates.
    pub fn rect(&self) -> (f32, f32, f32, f32) {
        let w = self.w.value.max(0.0);
        ((PANEL_W - w) / 2.0, 0.0, w, self.h.value.max(0.0))
    }

    /// How far up the island is drawn now (logical pixels).
    pub fn lift(&self) -> f32 {
        self.lift.value.max(0.0)
    }

    /// The island opens, folds, changes size or slides away.
    pub fn shifting(&self) -> bool {
        [&self.w, &self.h, &self.r, &self.lift].iter().any(|s| s.is_moving())
    }

    /// The new view fades in.
    pub fn fading_in(&self) -> bool {
        self.fade.is_moving()
    }

    /// The player's panel, its lyrics or the notch's cat move.
    pub fn gliding(&self) -> bool {
        self.side.is_moving() || self.panel_moving() || self.lyric_flow.as_ref().is_some_and(|f| f.is_moving())
    }

    fn panel_moving(&self) -> bool {
        self.anim.is_moving("player_lyrics")
    }

    /// The outline as `draw` paints it: corner radius, ear size, and how far
    /// the rim's glow reaches past the edge.
    pub fn outline(&self, st: &AppState) -> (f32, f32, f32) {
        let h = self.rect().3;
        let glow = if st.mode != Mode::Expanded { 4.0 } else { 0.0 };
        let r = self.r.value.min(h);
        (r, (r * EAR).min(h - r), glow)
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        // Slid up: the pointer meets the island further down its own drawing.
        let y = y + self.lift();
        let (rx, ry, rw, rh) = self.rect();
        x >= rx && x <= rx + rw && y >= ry && y <= ry + rh.max(4.0)
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Action> {
        if self.lift() > 2.0 {
            return None;
        }
        // Last drawn is on top.
        for ((hx, hy, hw, hh), a) in self.hits.iter().rev() {
            if x >= *hx && x <= hx + hw && y >= *hy && y <= hy + hh {
                return Some(a.clone());
            }
        }
        self.contains(x, y).then_some(Action::Island)
    }

    /// Where `x` is along the player's timeline or volume bar, 0..1.
    pub fn slider_at(&self, slider: &Action, x: f32) -> f32 {
        let (left, w) = if *slider == Action::PlayerVolume { self.volume_bar } else { self.seek_bar };
        ((x - left) / w).clamp(0.0, 1.0)
    }

    // ── Animation ───────────────────────────────────────────────────────────

    pub fn emote(&mut self, name: &str) {
        let e = match name {
            "happy" | "proud" | "love" => Emotion::Happy,
            "surprised" => Emotion::Surprised,
            "yawn" => Emotion::Sleepy,
            "sad" => Emotion::Sad,
            _ => Emotion::Curious,
        };
        self.cat.poke(e);
    }

    pub fn set_cursor(&mut self, x: f32, y: f32) {
        if (x - self.cursor.0).abs() > 0.5 || (y - self.cursor.1).abs() > 0.5 {
            self.cursor_moved = 0.0;
        }
        self.cursor = (x, y);
    }

    /// Moves everything on by `dt`; true while something still moves.
    pub fn step(&mut self, st: &AppState, dt: f32, idle_secs: f32) -> bool {
        self.t += dt;
        self.card_age += dt;
        self.cursor_moved += dt;
        self.diff_age += dt;
        let typing = st.view == View::Diff && st.diff_live && self.diff_age < TYPE_SECS + 0.5;
        let (tw, th, tr) = self.target(st);
        let resting = !self.shifting() && !self.side.is_moving();
        // whisker-old's island springs: width and height on the same loose
        // spring, so it drops out of the notch with a soft bounce and folds back.
        self.w.set_target(tw);
        self.h.set_target(th);
        self.r.set_target(tr);
        // Out of the way: up past its own height, glow and rim included.
        self.lift.set_target(if self.hide { th + 16.0 } else { 0.0 });
        // Off from rest: the time slept before is not part of the move.
        let shape_dt = if resting { dt.min(FIRST_STEP) } else { dt };
        let mut moving = self.w.step(shape_dt);
        moving |= self.lift.step(shape_dt);
        moving |= self.h.step(shape_dt);
        moving |= self.r.step(shape_dt);
        let words = st.mode == Mode::Compact || st.mode == Mode::Hidden && st.music_shown();
        self.side.set_target(if words { 100.0 } else { 0.0 });
        moving |= self.side.step(shape_dt);
        let w = self.w.value;
        self.side_w = if words {
            // Beside its words it holds on to the edge, whatever the width does.
            let k = (self.side.value / 100.0).clamp(0.0, 1.0);
            w.min(tw) + (w - w.min(tw)) * k.powi(4)
        } else {
            self.side_w.min(w)
        };
        self.h.value = self.h.value.min(PANEL_H);
        if self.view_seen != Some(st.view) {
            self.view_seen = Some(st.view);
            self.fade = Spring::new(0.0, PART);
        }
        self.fade.set_target(100.0);
        let doing = st.board.shown();
        self.doing_t += dt;
        self.did_t += dt;
        if doing != self.doing {
            self.did_t = self.doing_t;
            // The same icon moves on without a jump.
            if doing.as_ref().map(|a| a.kind) != self.doing.as_ref().map(|a| a.kind) {
                self.doing_t = 0.0;
            }
            self.did = std::mem::replace(&mut self.doing, doing);
            self.doing_in = Spring::new(0.0, PANEL);
            self.doing_in.set_target(100.0);
        }
        let fading = self.fade.step(dt) | self.anim.step(dt) | self.doing_in.step(dt);
        if let Some(f) = &mut self.lyric_flow {
            f.step(dt);
        }

        let card = st.pending.as_ref().map(|p| p.request_id.clone());
        if card != self.card_for {
            self.card_for = card;
            self.card_age = 0.0;
        }

        // The cat reacts when the focused pill changes state.
        for task in &st.tasks {
            let prev = self.seen_states.insert(task.id.clone(), task.state);
            if prev == Some(task.state) || prev.is_none() && task.state == BotState::Idle {
                continue;
            }
            if st.focus_id.as_deref() == Some(task.id.as_str()) {
                match task.state {
                    BotState::Finished => self.cat.poke(Emotion::Happy),
                    BotState::Error => self.cat.poke(Emotion::Sad),
                    BotState::Approval => self.cat.poke(Emotion::Surprised),
                    BotState::Question => self.cat.poke(Emotion::Curious),
                    BotState::RateLimit => self.cat.poke(Emotion::Sleepy),
                    _ => {}
                }
            }
            if let Some(m) = self.minis.get_mut(&task.id) {
                match task.state {
                    BotState::Finished => m.poke(Emotion::Happy),
                    BotState::Error => m.poke(Emotion::Sad),
                    BotState::Approval | BotState::Question => m.poke(Emotion::Surprised),
                    _ => {}
                }
            }
        }
        self.seen_states.retain(|id, _| st.tasks.iter().any(|t| &t.id == id));
        self.minis.retain(|id, _| st.tasks.iter().any(|t| &t.id == id));

        let state = st.effective_state();
        let near = self.contains(self.cursor.0, self.cursor.1 - 30.0);
        // Only the main cat hears the music: it dances.
        let music = &st.music;
        let hears = st.music_shown() && music.levels.audible;
        let inputs = |collapsed: bool, thinking: bool, celebrate: bool, main: bool| CatInputs {
            dt,
            cursor: self.cursor,
            cursor_idle: self.cursor_moved,
            cursor_near: near,
            idle_secs,
            collapsed,
            playing: main && hears,
            audio_peak: if main { music.levels.peak } else { 0.0 },
            title: if main { &music.media.title } else { "" },
            artist: if main { &music.media.artist } else { "" },
            ai_thinking: thinking,
            celebration: if celebrate { 1.0 } else { 0.0 },
        };
        let main = inputs(
            st.mode != Mode::Expanded,
            matches!(state, BotState::Thinking | BotState::Working),
            state == BotState::Finished,
            true,
        );
        let lively = matches!(self.cat.step(&main), cat::CatActivity::Lively);
        for task in &st.tasks {
            let brain = self.minis.entry(task.id.clone()).or_insert_with(|| CatBrain::with_seed(seed(&task.id)));
            let inp = inputs(true, matches!(task.state, BotState::Thinking | BotState::Working), task.state == BotState::Finished, false);
            brain.step(&inp);
        }
        if st.mode == Mode::Expanded && st.view == View::Settings {
            self.settings.mouse = self.mouse;
            self.settings.step(dt, idle_secs);
        }
        let coasting = self.notes_coast(dt);
        moving || lively || typing || fading || coasting
    }

    // ── Drawing ─────────────────────────────────────────────────────────────

    /// Draws the open Home once, never shown: fonts and shaders load now and
    /// not in the middle of the first opening.
    pub fn warm_up(c: &mut Canvas) {
        let mut st = AppState::new(Default::default());
        st.mode = Mode::Expanded;
        st.view = View::Empty;
        let mut island = Island::new();
        let (w, h, r) = island.target(&st);
        island.w.snap(w);
        island.h.snap(h);
        island.r.snap(r);
        island.draw(c, &st);
        // A lost device shows up again, and is handled, at the first real frame.
        let _ = c.finish();
    }

    pub fn draw(&mut self, c: &mut Canvas, st: &AppState) {
        self.hits.clear();
        c.clear();
        let (x, y, w, h) = self.rect();
        if h < 0.5 {
            return;
        }
        let (r, ear, _) = self.outline(st);
        if let Some(path) = island_path(x, y, w, h, r, ear) {
            c.fill_path(&path, col([0, 0, 0], 1.0));
        }
        c.set_clip(Some((x, y - r - 1.0, w, h + r + 1.0, r)));
        let (tw, th, _) = self.target(st);
        let settled_open = st.mode == Mode::Expanded && self.h.value > th * 0.8 && self.w.value > tw.min(EXPANDED_W) * 0.85;
        match st.mode {
            Mode::Hidden if st.music_shown() => self.draw_music(c, st, x, w, h),
            Mode::Hidden => self.draw_closed(c, st, x, w, h),
            Mode::Compact => self.draw_compact(c, st, x, w, h),
            Mode::Expanded if settled_open => self.draw_expanded(c, st, x, w, h),
            Mode::Expanded => {
                // The content fades in once the island has opened.
                self.fade = Spring::new(0.0, PART);
                // While it opens, the cat keeps to the top, on its way to the centre.
                self.notch_cat(c, st, x, w, CLOSED_H);
            }
        }
        c.set_clip(None);
        // The glowing rim of the folded notch, lit by the cat's mood.
        if st.mode != Mode::Expanded && h > CLOSED_H * 0.7 {
            c.stroke_notch_rim(x, y, w, h, r, theme::ACCENT_RGB, self.cat.rim_intensity());
        }
    }

    fn draw_closed(&mut self, c: &mut Canvas, st: &AppState, x: f32, w: f32, h: f32) {
        if h < CLOSED_H * 0.7 {
            return;
        }
        // Folding: the words go while the cat comes over.
        if self.words_shown() > 0.0 {
            self.compact_words(c, st, x, w, h);
        }
        self.notch_cat(c, st, x, w, h);
    }

    /// The cat's place in a notch of width `w`: centre x and size.
    fn cat_place(&self, x: f32, w: f32) -> (f32, f32) {
        let k = self.side.value / 100.0;
        (x + w / 2.0 - (self.side_w / 2.0 - 38.0) * k, 1.3 + (0.9 - 1.3) * k)
    }

    /// How far the notch's words are in (0..1): they wait until the cat has left the middle.
    fn words_shown(&self) -> f32 {
        ((self.side.value / 100.0 - 0.6) / 0.4).clamp(0.0, 1.0)
    }

    /// The notch's one cat, over words that fade as it comes and goes.
    fn notch_cat(&mut self, c: &mut Canvas, st: &AppState, x: f32, w: f32, h: f32) {
        let words = self.words_shown();
        if words < 1.0 {
            c.fill_rect(x, 0.0, w, h, col([0, 0, 0], 1.0 - words));
        }
        let (cx, s) = self.cat_place(x, w);
        let cy = h.min(NOTCH_H) / 2.0 - 1.5;
        self.bot_glow(c, st, cx, cy, s * 48.0, (self.side.value / 100.0).clamp(0.0, 1.0));
        cat::draw_cat(c, &self.cat, cx, cy, s, self.cat_color, theme::ACCENT_RGB, &DARK);
    }

    fn bot_glow(&self, c: &mut Canvas, st: &AppState, cx: f32, cy: f32, diameter: f32, alpha: f32) {
        let state = if st.paused { BotState::Idle } else { st.effective_state() };
        let (glow, opacity) = glow_for(state);
        let pulse = if opacity > 0.3 { 0.85 + 0.15 * (self.t * 2.4).sin() } else { 1.0 };
        c.fill_radial_glow(cx, cy, diameter * 0.78, col(glow, opacity * 0.55 * pulse * alpha));
    }

    fn draw_bot(&mut self, c: &mut Canvas, st: &AppState, cx: f32, cy: f32, diameter: f32) {
        self.bot_glow(c, st, cx, cy, diameter, 1.0);
        let s = diameter / 48.0;
        cat::draw_cat(c, &self.cat, cx, cy, s, self.cat_color, theme::ACCENT_RGB, &DARK);
    }

    fn draw_compact(&mut self, c: &mut Canvas, st: &AppState, x: f32, w: f32, h: f32) {
        self.compact_words(c, st, x, w, h);
        self.notch_cat(c, st, x, w, h);
    }

    /// Everything in the compact notch but the cat.
    fn compact_words(&mut self, c: &mut Canvas, st: &AppState, x: f32, w: f32, h: f32) {
        let cy = h.min(NOTCH_H) / 2.0;
        // While a song plays its spectrum takes the right edge; what is there moves over.
        let mut gx = x + w - 40.0;
        if st.music_shown() {
            self.spectrum(c, st, x + w - 34.0, cy);
            gx -= 28.0;
        }
        let doing = self.doing.clone();
        // The clock, when chosen, gives way only to a session that waits.
        let says = doing.as_ref().is_some_and(|a| !st.settings.show_clock || matches!(a.kind, Kind::NeedsYou | Kind::Permission));
        if let Some(doing) = &doing {
            self.activity(c, doing, says.then_some((x + 64.0, gx - 24.0)), gx, cy);
        }
        if says {
            // Its words are drawn.
        } else if st.settings.show_clock {
            let now = crate::core::clock::now();
            c.text_centered(&now.hm(), x + w / 2.0, cy - 7.5, 12.0, W::MEDIUM, white(0.85));
        } else if let Some(task) = st.focus_task().filter(|t| t.state != BotState::Idle) {
            let label = status_label(task);
            let max = w - 140.0;
            let s = c.fit(&label, 11.0, W::MEDIUM, max);
            c.text_centered(&s, x + w / 2.0, cy - 7.0, 11.0, W::MEDIUM, col(DIM, 1.0));
        } else if st.music_shown() {
            // Nothing else to say: the song, fitted to the compact island.
            self.music_text(c, st, x + w / 2.0, cy, w - 140.0);
        }
        // No activity to show there: up to four pills as dots, their colour, pulsing while busy.
        let dots = if doing.is_some() { 0 } else { 4 };
        let others: Vec<&Task> = st.tasks.iter().filter(|t| t.state != BotState::Idle || t.badge.is_some()).take(dots).collect();
        for (i, t) in others.iter().enumerate() {
            let (dx, dy) = [(-5.0, -5.0), (5.0, -5.0), (-5.0, 5.0), (5.0, 5.0)][i];
            let (dx, dy) = if others.len() == 1 { (0.0, 0.0) } else { (dx, if others.len() == 2 { 0.0 } else { dy }) };
            let busy = matches!(t.state, BotState::Working | BotState::Thinking);
            let a = if busy { 0.55 + 0.45 * (self.t * 3.0 + i as f32).sin().abs() } else { 1.0 };
            let color = match t.badge {
                Some(b) => badge_color(b),
                None => hex(&t.color),
            };
            c.fill_circle(gx + dx, cy + dy, 3.2, col(color, a));
        }
        self.countdown(c, st, x, w, h);
    }

    /// A session's icon at `ix` and its words, centred in `room` (left, right). A change fades
    /// the old ones out and the new ones in; after it everything is still.
    fn activity(&mut self, c: &mut Canvas, doing: &Activity, room: Option<(f32, f32)>, ix: f32, cy: f32) {
        const ICON: f32 = 16.0;
        let k = (self.doing_in.value / 100.0).clamp(0.0, 1.0);
        let did = self.did.clone().filter(|_| k < 0.5);
        // The first half is the old one's, the second the new one's.
        let (a, now, t) = match &did {
            Some(old) => (1.0 - k * 2.0, old, self.did_t),
            None if self.did.is_some() => (k * 2.0 - 1.0, doing, self.doing_t),
            None => (k, doing, self.doing_t),
        };
        // The same icon stays while only its words change.
        let same = self.did.as_ref().is_some_and(|d| d.kind == doing.kind);
        let ia = if same { 1.0 } else { a };
        let tint = activity_color(now.kind);
        icons_motion::draw(c, now.kind, t, ix, cy, ICON * (0.7 + 0.3 * ia), col(tint.unwrap_or(INK), ia));
        if let Some((l, r)) = room {
            let text = c.fit(&now.short(), 11.0, W::MEDIUM, r - l);
            c.text_centered(&text, (l + r) / 2.0, cy - 7.0, 11.0, W::MEDIUM, col(tint.unwrap_or([0xC4, 0xC8, 0xCF]), a));
        }
    }

    /// The notch while a song plays (and no agent needs it).
    fn draw_music(&mut self, c: &mut Canvas, st: &AppState, x: f32, w: f32, h: f32) {
        let cy = h.min(NOTCH_H) / 2.0;
        self.spectrum(c, st, x + w - 34.0, cy);
        let (l, r) = (x + MUSIC_LEFT, x + w - MUSIC_RIGHT);
        // Sized for the widest notch, so the letters don't change while it grows.
        if let Some(want) = self.music_text(c, st, (l + r) / 2.0, cy, MUSIC_MAX_W - MUSIC_LEFT - MUSIC_RIGHT) {
            self.music_text_w = want;
        }
        self.notch_cat(c, st, x, w, h);
    }

    /// The lyric sung now, else "title  artist", centred on `cx`. Returns the
    /// width it needs, or None in a short break between lyrics (the notch keeps
    /// the width it had).
    fn music_text(&mut self, c: &mut Canvas, st: &AppState, cx: f32, cy: f32, max_w: f32) -> Option<f32> {
        let music = &st.music;
        let lyrics_on = st.settings.lyrics_in_notch;
        if let Some((line, since)) = music.line().filter(|_| lyrics_on) {
            // Each new line fades in while rising a little.
            let k = ((since / 0.35) as f32).clamp(0.0, 1.0);
            let ease = 1.0 - (1.0 - k).powi(3);
            let mut size = LYRIC_FONT;
            let full = c.measure(line, size, W::MEDIUM);
            let mut text = line.to_string();
            if full > max_w {
                // Too long even for the widest notch: smaller letters first, then cut.
                size = ((LYRIC_FONT * max_w / full).max(10.5) * 2.0).floor() * 0.5;
                text = c.fit(line, size, W::MEDIUM, max_w);
            }
            let tw = c.measure(&text, size, W::MEDIUM);
            c.text(&text, cx - tw / 2.0, cy - size * 0.65 + (1.0 - ease) * 5.0, size, W::MEDIUM, white(0.25 + 0.75 * ease));
            return Some(tw);
        }
        let title = music.media.title.trim();
        let artist = music.media.artist.trim();
        let title = c.fit(title, TRACK_FONT, W::SEMIBOLD, max_w);
        let tw = c.measure(&title, TRACK_FONT, W::SEMIBOLD);
        let gap = 8.0;
        let room = max_w - tw - gap;
        let artist = if artist.is_empty() || room < 40.0 { String::new() } else { c.fit(artist, TRACK_FONT, W::NORMAL, room) };
        let aw = if artist.is_empty() { 0.0 } else { gap + c.measure(&artist, TRACK_FONT, W::NORMAL) };
        let x0 = cx - (tw + aw) / 2.0;
        let y = cy - TRACK_FONT * 0.65;
        c.text(&title, x0, y, TRACK_FONT, W::SEMIBOLD, white(0.92));
        if !artist.is_empty() {
            c.text(&artist, x0 + tw + gap, y, TRACK_FONT, W::NORMAL, col(DIM, 1.0));
        }
        (!(lyrics_on && music.in_gap())).then_some(tw + aw)
    }

    /// The spectrum: one bar per band (bass → treble), in the cover's colour.
    fn spectrum(&mut self, c: &mut Canvas, st: &AppState, x: f32, cy: f32) {
        let color = col(st.music.media.accent.unwrap_or(theme::ACCENT_RGB), 1.0);
        for (i, level) in st.music.bars.iter().enumerate() {
            let bh = 3.0 + level.clamp(0.0, 1.0) * 13.0;
            c.fill_rounded_rect(x + i as f32 * 4.5, cy - bh / 2.0, 2.7, bh, 1.35, color);
        }
    }

    /// The music player on Home, after the user's reference: the cover on its
    /// own colour fading to black, what plays and from where, the timeline and
    /// the controls; on the right the synced lyrics, or the volume while their
    /// button hides them.
    fn player(&mut self, c: &mut Canvas, st: &AppState, x: f32, y: f32, w: f32) {
        use crate::platform::media::{Command, Repeat};
        let m = &st.music.media;
        let accent = m.accent.unwrap_or(theme::ACCENT_RGB);
        // On a pale accent, white would not show.
        let pale = 0.299 * accent[0] as f32 + 0.587 * accent[1] as f32 + 0.114 * accent[2] as f32 > 165.0;
        // For thin lines and text: the accent, a little lighter.
        let bright = mix(accent, INK, 0.2);

        // `k`: the lyrics' share of the way in.
        let lyrics = st.settings.lyrics_in_notch.then(|| st.music.synced_lyrics()).flatten();
        let shown = lyrics.is_some() && st.settings.player_lyrics;
        let k = self.anim.panel("player_lyrics", if shown { 1.0 } else { 0.0 }).clamp(0.0, 1.0);
        let h = PLAYER_H;
        // Text on the move is not held to whole pixels.
        c.glide(self.panel_moving());
        let along = |hidden: f32, beside: f32| hidden + (beside - hidden) * k;

        let dark = [0x12, 0x11, 0x12];
        c.fill_rounded_rect(x, y, w, h, CARD_R, col(dark, 1.0));
        let wash = [(0.0, col(accent, 0.42)), (0.35, col(accent, 0.17)), (0.75, col(accent, 0.03)), (1.0, col(accent, 0.0))];
        c.fill_rounded_rect_hgradient(x, y, w, h, CARD_R, &wash);
        c.set_clip(Some((x, y, w, h, CARD_R)));
        c.fill_radial_glow(x + 30.0, y + h, 190.0, col(accent, 0.28));
        self.restore_clip(c);
        c.stroke_rounded_rect(x + 0.5, y + 0.5, w - 1.0, h - 1.0, CARD_R - 0.5, 1.0, col(mix(accent, [0x70, 0x70, 0x70], 0.6), 0.45));

        let (pad, art) = (20.0, 120.0);
        let (ax, ay) = (x + pad, y + (h - art) / 2.0);
        match &m.cover {
            Some(cover) => c.draw_image(&cover.pixmap, ax, ay, art, art, 18.0),
            None => {
                c.fill_rounded_rect_vgradient(ax, ay, art, art, 18.0, col(accent, 1.0), col([38, 30, 68], 1.0));
                icons::draw(c, Icon::Play, ax + art / 2.0, ay + art / 2.0, 28.0, white(1.0));
            }
        }
        let ix = ax + art + 18.0;
        let edge = x + w - pad;
        let iw = along(edge - ix, PLAYER_SONG_W);

        // "Now Playing", the spectrum in front while it plays, and the player's chip.
        let hy = y + 25.0;
        let mut lx = ix;
        if m.playing {
            self.spectrum(c, st, ix, hy);
            lx += 24.0;
        }
        let (label, ink) = if m.playing { (t("Now Playing"), col(bright, 1.0)) } else { (t("Paused"), white(0.55)) };
        lx += c.text(&label, lx, hy - 7.0, 11.0, W::MEDIUM, ink) + 12.0;
        if !m.source.is_empty() {
            let mark = if m.source == "Spotify" { 16.0 } else { 0.0 };
            let name = c.fit(&m.source, 11.0, W::MEDIUM, ix + iw - lx - mark - 16.0);
            let cw = c.measure(&name, 11.0, W::MEDIUM) + mark + 16.0;
            c.fill_rounded_rect(lx, hy - 9.5, cw, 19.0, 9.5, white(0.11));
            if mark > 0.0 {
                icons::draw(c, Icon::Spotify, lx + 13.0, hy, 12.0, white(0.92));
            }
            c.text(&name, lx + 8.0 + mark, hy - 7.0, 11.0, W::MEDIUM, white(0.92));
        }
        c.text_fit(&m.title, ix, y + 38.0, 18.0, W::SEMIBOLD, white(1.0), iw);
        c.text_fit(&m.artist, ix, y + 62.0, 12.5, W::NORMAL, white(0.6), iw);

        // The timeline: time played, the bar with its knob, the song's length.
        if m.duration_secs > 1.0 {
            let cy = y + 92.0;
            let tw = 34.0;
            let pos = st.music.shown_position();
            let frac = (pos / m.duration_secs).clamp(0.0, 1.0) as f32;
            self.seek_bar = (ix + tw, iw - tw * 2.0);
            self.slider(c, self.seek_bar, cy, frac, accent, m.can_seek.then_some(Action::PlayerSeek), 1.0);
            c.text(&mmss(pos), ix, cy - 7.0, 11.0, W::NORMAL, white(0.62));
            let total = mmss(m.duration_secs);
            let lw = c.measure(&total, 11.0, W::NORMAL);
            c.text(&total, ix + iw - lw, cy - 7.0, 11.0, W::NORMAL, white(0.62));
        }

        // Shuffle, previous, play/pause in the cover's colour, next, repeat.
        let cy = y + 128.0;
        let pp = along(x + w / 2.0 - 4.0, ix + 104.0);
        let step = along(58.0, 46.0);
        c.fill_radial_glow(pp, cy, 34.0, col(accent, 0.35));
        let rect = (pp - 20.0, cy - 20.0, 40.0, 40.0);
        let hk = self.hover_k(rect, &Action::Media(Command::PlayPause));
        c.fill_circle(pp, cy, 19.5 + 1.0 * hk, col(accent, 1.0));
        let ink = if pale { col(TAB_INK_ON, 1.0) } else { white(1.0) };
        icons::draw(c, if m.playing { Icon::Pause } else { Icon::Play }, pp + if m.playing { 0.0 } else { 1.0 }, cy, 17.0, ink);
        self.hits.push((rect, Action::Media(Command::PlayPause)));
        let repeat = if m.repeat == Some(Repeat::Track) { Icon::RepeatOne } else { Icon::Repeat };
        // (steps from the middle, icon, size, action, on: None = not offered)
        let buttons = [
            (-2.0, Icon::Shuffle, 15.0, Action::PlayerShuffle, m.shuffle),
            (-1.0, Icon::Prev, 17.0, Action::Media(Command::Prev), Some(false)),
            (1.0, Icon::Next, 17.0, Action::Media(Command::Next), Some(false)),
            (2.0, repeat, 15.0, Action::PlayerRepeat, m.repeat.map(|r| r != Repeat::Off)),
        ];
        for (at, icon, size, action, on) in buttons {
            let bx = pp + at * step;
            let ink = match on {
                // The player does not offer it: faint, no click.
                None => white(0.18),
                Some(on) => {
                    let rect = (bx - 15.0, cy - 15.0, 30.0, 30.0);
                    let hk = self.hover_k(rect, &action);
                    if hk > 0.01 {
                        c.fill_circle(bx, cy, 15.0, white(0.1 * hk));
                    }
                    self.hits.push((rect, action));
                    if on { col(bright, 1.0) } else { white(0.88 + 0.12 * hk) }
                }
            };
            icons::draw(c, icon, bx, cy, size, ink);
        }

        // The volume, in the lyrics' place while they are hidden.
        let vol_x = edge - PLAYER_VOLUME_W;
        if let Some(v) = m.volume {
            let a = 1.0 - lyrics::ease(k / 0.5);
            if a > 0.01 {
                c.fill_rounded_rect(vol_x, cy - 16.0, PLAYER_VOLUME_W, 32.0, 16.0, white(0.07 * a));
                icons::draw(c, if v > 0.0 { Icon::Speaker } else { Icon::SpeakerOff }, vol_x + 20.0, cy, 14.0, white(0.85 * a));
                self.volume_bar = (vol_x + 38.0, PLAYER_VOLUME_W - 54.0);
                self.slider(c, self.volume_bar, cy, v, accent, Some(Action::PlayerVolume), a);
            }
        }

        // Shows or hides the lyrics; faint and inert when the song has none.
        let hidden = if m.volume.is_some() { vol_x - 24.0 } else { edge - 14.0 };
        let bx = along(hidden, ix + PLAYER_SONG_W - 14.0);
        let rect = (bx - 14.0, cy - 14.0, 28.0, 28.0);
        let (mut ink, mut size) = (white(0.18), 20.0);
        if lyrics.is_some() {
            let hk = self.hover_k(rect, &Action::TogglePlayerLyrics);
            ink = col(mix(mix(INK, bright, k), [255; 3], 0.35 * hk), 0.8 + 0.2 * k.max(hk));
            size += 2.0 * hk;
            self.hits.push((rect, Action::TogglePlayerLyrics));
        }
        icons::draw(c, Icon::Lyrics, bx, cy, size, ink);

        // On their way out when the song changed: the ones shown until now, held still.
        let pos = lyrics.is_some().then(|| st.music.shown_position());
        let leaving = lyrics.cloned().or_else(|| self.lyric_flow.as_ref().map(|f| f.of.clone()));
        let Some(lyrics) = leaving.filter(|_| k > 0.01) else {
            c.glide(false);
            return;
        };
        // The song's column pushes the lyrics out to the right, and lets them
        // back in: the two never meet.
        let a = lyrics::ease((k - 0.3) / 0.6);
        let lx = edge - PLAYER_LYRICS_W + iw - PLAYER_SONG_W;
        c.fill_rect(lx - 19.0, y + 16.0, 1.0, h - 32.0, white(0.14 * a));
        c.glide(false);
        self.lyrics_flow(c, &lyrics, pos, (lx + 11.0, PLAYER_LYRICS_W - 11.0), (y + 8.0, y + h - 8.0), x + w, k, accent);
    }

    /// A bar filled up to `v` with a knob, for the player; `action` when it
    /// can be dragged.
    #[allow(clippy::too_many_arguments)]
    fn slider(&mut self, c: &mut Canvas, (x, w): (f32, f32), cy: f32, v: f32, accent: [u8; 3], action: Option<Action>, alpha: f32) {
        c.fill_rounded_rect(x, cy - 2.0, w, 4.0, 2.0, white(0.3 * alpha));
        c.fill_rounded_rect(x, cy - 2.0, (w * v).max(4.0), 4.0, 2.0, col(accent, alpha));
        if let Some(action) = action {
            let rect = (x - 6.0, cy - 10.0, w + 12.0, 20.0);
            let hk = self.hover_k(rect, &action);
            c.fill_circle(x + w * v, cy, 5.0 + 1.0 * hk, white(alpha));
            self.hits.push((rect, action));
        }
    }

    /// The thin line under an open island that runs out before it folds.
    fn countdown(&mut self, c: &mut Canvas, st: &AppState, x: f32, w: f32, h: f32) {
        let Some(due) = st.fsm.home_collapse_due() else { return };
        if st.fsm.state != FsmState::Home {
            return;
        }
        let total = st.fsm.home_to_petit.as_secs_f32().max(0.1);
        let left = due.saturating_duration_since(Instant::now()).as_secs_f32();
        let k = (left / total).clamp(0.0, 1.0);
        let bw = (w - 60.0) * k;
        c.fill_rounded_rect(x + w / 2.0 - bw / 2.0, h - 3.0, bw, 1.5, 0.75, white(0.18));
    }

    fn draw_expanded(&mut self, c: &mut Canvas, st: &AppState, x: f32, w: f32, h: f32) {
        self.draw_header(c, st, x, w);
        let (vx, mut vy, mut vw, mut vh) = (x + 10.0, VIEW_TOP, w - 20.0, h - VIEW_TOP - 10.0);
        // Home with a song: the player sits at the top.
        if has_player(st) {
            self.player(c, st, vx, vy, vw);
            vy += PLAYER_H + PLAYER_GAP;
            vh -= PLAYER_H + PLAYER_GAP;
        }
        // Home: the session on the left, the weather on the right, the other
        // pills in a row under them.
        if is_home(st) {
            let half = (vw - HOME_GAP) / 2.0;
            self.weather_card(c, st, vx + half + HOME_GAP, vy, half, HOME_H);
            self.pill_row(c, st, vx, vy + HOME_H + HOME_GAP, vw);
            (vw, vh) = (half, HOME_H);
        }
        match st.view {
            View::Overview => self.view_overview(c, st, x, vx, vy, vw, vh),
            View::Approval => self.view_approval(c, st, x, vx, vy, vw, vh),
            View::Question => self.view_question(c, st, x, vx, vy, vw, vh),
            View::Finished => self.view_finished(c, st, x, vx, vy, vw, vh),
            View::Error => self.view_error(c, st, x, vx, vy, vw, vh),
            View::Diff => self.view_diff(c, st, vx, vy, vw, vh),
            View::Greeting => self.view_greeting(c, x, w, h),
            View::Chat => self.view_chat(c, st, x, vx, vy, vw, vh),
            View::Shelf => self.view_shelf(c, st, x, vx, vy, vw, vh),
            View::Clipboard => self.view_clipboard(c, st, x, vx, vy, vw, vh),
            View::Notes => self.view_notes(c, st, vx, vy, vw, vh),
            View::Weather => self.view_weather(c, st, vx, vy, vw, vh),
            View::Settings => {
                self.settings.mouse = self.mouse;
                self.settings.draw(c, &st.settings, (vx, vy, vw, vh));
                self.hits.extend(self.settings.hits().map(|(r, a)| (r, Action::Settings(a))));
            }
            View::Empty => self.view_empty(c, st, x, vx, vy, vw, vh),
        }
        // A new view (a tab, a card) fades in over the island's black.
        if self.fade.value < 100.0 {
            let k = (1.0 - self.fade.value / 100.0).clamp(0.0, 1.0);
            let top = if st.view == View::Greeting { 0.0 } else { 40.0 };
            c.fill_rect(x, top, w, h - top, col([0, 0, 0], k * k));
        }
        self.countdown(c, st, x, w, h);
    }

    fn draw_header(&mut self, c: &mut Canvas, st: &AppState, x: f32, w: f32) {
        if st.view == View::Greeting {
            return;
        }
        self.tabs(c, st);
        // Right side: gear, sound, close (no close while a card waits).
        let cy = 8.0 + 17.0;
        let mut rx = x + w - 16.0 - 9.0;
        // Weather has no close button (the island folds when the pointer leaves).
        if st.pending.is_none() && st.view != View::Weather {
            self.icon_button(c, rx, cy, Icon::Close, 15.0, Action::Collapse);
            rx -= 32.0;
        }
        let sound = if st.settings.sound_enabled { Icon::Speaker } else { Icon::SpeakerOff };
        self.icon_button(c, rx, cy, sound, 16.0, Action::ToggleSound);
        rx -= 32.0;
        // The gear is lit while Settings is open; it then goes back Home.
        let gear_on = self.anim.unit("gear-on", if st.view == View::Settings { 1.0 } else { 0.0 }).clamp(0.0, 1.0);
        if gear_on > 0.01 {
            c.fill_rounded_rect(rx - 15.0, cy - 11.0, 30.0, 22.0, 11.0, col(TAB_ON, gear_on));
        }
        self.icon_button(c, rx, cy, Icon::TabSettings, 16.0, Action::OpenSettings);
        if st.view == View::Chat && !st.chat.shown.is_empty() {
            rx -= 32.0;
            self.icon_button(c, rx, cy, Icon::Plus, 15.0, Action::NewChat);
        }
        // Claude's plan usage, on the left: the middle belongs to the tabs.
        if let Some((five, week)) = st.plan_usage {
            for (i, (label, pct)) in [(t("5 h"), five), (t("week"), week)].into_iter().enumerate() {
                c.text(&format!("{label} {pct:.0}%"), x + 20.0, cy - 13.0 + 13.0 * i as f32, 10.5, W::MEDIUM, col(DIM, 1.0));
            }
        }
    }

    /// The tabs, centred (whisker-old's dock): icons only, but the open tab and
    /// the one under the pointer widen to show their name.
    fn tabs(&mut self, c: &mut Canvas, st: &AppState) {
        let (y, h) = (14.0, 22.0);
        let home = matches!(st.view, View::Overview | View::Empty | View::Diff);
        let on = |v: View| st.view == v;
        let tabs = [
            (Icon::TabHome, 14.0, t("Home"), home, Action::SetView(st.default_view_home())),
            (Icon::TabChat, 14.0, t("Chat"), on(View::Chat), Action::OpenChat),
            (Icon::TabNotes, 15.0, t("Notes"), on(View::Notes), Action::OpenNotes),
            (Icon::TabClipboard, 15.0, t("Clipboard"), on(View::Clipboard), Action::OpenClipboard),
            (Icon::TabShelf, 15.0, t("Shelf"), on(View::Shelf), Action::OpenShelf),
            (Icon::TabWeather, 16.0, t("Weather"), on(View::Weather), Action::OpenWeather),
        ];
        // Each tab's (x, width) now. The pointer is matched with where the tabs
        // were last drawn, as their widths depend on the answer.
        let mut open = [0.0; TABS];
        let mut place = [(0.0, 0.0); TABS];
        let mut total = TAB_GAP * (TABS - 1) as f32;
        for (i, (_, _, label, on, _)) in tabs.iter().enumerate() {
            let hot = self.hovered(self.tab_hits[i]);
            open[i] = self.anim.unit(("tab-open", i), if *on || hot { 1.0 } else { 0.0 });
            let full = c.measure(label, TAB_FONT, W::SEMIBOLD) + 38.0;
            place[i].1 = TAB_W + (full - TAB_W) * open[i].max(0.0);
            total += place[i].1;
        }
        let left = (PANEL_W - total) / 2.0;
        let mut x = left;
        for (i, p) in place.iter_mut().enumerate() {
            p.0 = x;
            // The gaps belong to the tabs: gliding across never flickers.
            self.tab_hits[i] = (x - TAB_GAP / 2.0, y - 4.0, p.1 + TAB_GAP, h + 8.0);
            x += p.1 + TAB_GAP;
        }
        c.fill_rounded_rect(left - 4.0, y - 4.0, total + 8.0, h + 8.0, 15.0, col(TAB_TRACK, 1.0));

        // The highlight slides from tab to tab, as wide as what it is over.
        let lit = tabs.iter().position(|(_, _, _, on, _)| *on);
        let sel = self.anim.unit("tab-sel", lit.unwrap_or(0) as f32).clamp(0.0, (TABS - 1) as f32);
        let sel_a = self.anim.unit("tab-a", if lit.is_some() { 1.0 } else { 0.0 });
        if sel_a > 0.01 {
            let (a, b, k) = (place[sel.floor() as usize], place[sel.ceil() as usize], sel.fract());
            c.fill_rounded_rect(a.0 + (b.0 - a.0) * k, y, a.1 + (b.1 - a.1) * k, h, 11.0, col(TAB_CHIP, sel_a));
        }
        for (i, (icon, size, label, on, action)) in tabs.into_iter().enumerate() {
            let (x, w) = place[i];
            let k = open[i].clamp(0.0, 1.0);
            let onk = self.anim.unit(("tab-on", i), if on { 1.0 } else { 0.0 }).clamp(0.0, 1.0);
            if k > 0.01 {
                c.fill_rounded_rect(x, y, w, h, 11.0, white(0.09 * k * (1.0 - onk)));
            }
            let ink = mix(mix([0x8E, 0x8E, 0x93], INK, k), TAB_INK_ON, onk);
            icons::draw(c, icon, x + TAB_W / 2.0, y + h / 2.0, size, col(ink, 1.0));
            // The name shows as the tab widens, cut to it.
            let name_k = ((k - 0.14) / 0.66).clamp(0.0, 1.0);
            if name_k > 0.01 {
                c.set_clip(Some((x, y, w, h, 11.0)));
                c.text(&label, x + TAB_W - 3.5, y + 3.5, TAB_FONT, W::SEMIBOLD, col(ink, name_k));
                self.restore_clip(c);
            }
            // A file came in while the Shelf was not on screen.
            if action == Action::OpenShelf && st.shelf.unseen && !on {
                c.fill_circle(x + w - 5.0, y + 4.0, 3.5, col(theme::ACCENT_RGB, 1.0));
            }
            self.hits.push((self.tab_hits[i], action));
        }
    }

    fn icon_button(&mut self, c: &mut Canvas, cx: f32, cy: f32, icon: Icon, size: f32, action: Action) {
        let rect = (cx - 12.0, cy - 12.0, 24.0, 24.0);
        let hk = self.hover_k(rect, &action);
        let color = col(mix([0x8E, 0x93, 0x9C], INK, hk), 1.0);
        icons::draw(c, icon, cx, cy, size, color);
        self.hits.push((rect, action));
    }

    fn hovered(&self, (x, y, w, h): (f32, f32, f32, f32)) -> bool {
        self.mouse.is_some_and(|(mx, my)| mx >= x && mx <= x + w && my >= y && my <= y + h)
    }

    /// How hovered a widget is, 0 → 1, on a spring (keyed by what it does).
    fn hover_k(&mut self, rect: (f32, f32, f32, f32), action: &Action) -> f32 {
        let on = self.hovered(rect);
        self.anim.unit(("hover", action), if on { 1.0 } else { 0.0 })
    }

    /// A pill button; returns its width.
    #[allow(clippy::too_many_arguments)]
    fn button(&mut self, c: &mut Canvas, x: f32, y: f32, label: &str, primary: bool, action: Action, enabled: bool) -> f32 {
        let size = 12.5;
        let tw = c.measure(label, size, W::MEDIUM);
        let bw = tw + 26.0;
        let bh = 28.0;
        let rect = (x, y, bw, bh);
        let hk = if enabled { self.hover_k(rect, &action) } else { 0.0 };
        let (bg, fg) = if primary {
            (col(INK, if enabled { 1.0 - 0.12 * hk } else { 0.35 }), col([0x0B, 0x0C, 0x0E], 1.0))
        } else {
            (white(0.09 + 0.06 * hk), col([0xF1, 0xF2, 0xF4], if enabled { 1.0 } else { 0.4 }))
        };
        c.fill_rounded_rect(x, y, bw, bh, bh / 2.0, bg);
        c.text(label, x + 13.0, y + (bh - size * 1.2) / 2.0, size, W::MEDIUM, fg);
        if enabled {
            self.hits.push((rect, action));
        }
        bw
    }

    fn card(&mut self, c: &mut Canvas, x: f32, y: f32, w: f32, h: f32, wash: Option<[u8; 3]>) {
        c.fill_rounded_rect(x, y, w, h, CARD_R, col(CARD, 1.0));
        c.stroke_rounded_rect(x + 0.5, y + 0.5, w - 1.0, h - 1.0, CARD_R - 0.5, 1.0, white(0.035));
        if let Some(wash) = wash {
            c.set_clip(Some((x, y, w, h, CARD_R)));
            c.fill_radial_glow(x + w / 2.0, y + h * 1.3, 280.0, col(wash, 0.22));
            self.restore_clip(c);
        }
    }

    /// Coloured dot, the pill's name and a grey label; returns the row's end x.
    fn who(&mut self, c: &mut Canvas, task: Option<&Task>, label: &str, x: f32, y: f32, max_w: f32) -> f32 {
        let mut cx = x;
        if let Some(task) = task {
            c.fill_circle(cx + 4.0, y + 8.0, 4.0, col(hex(&task.color), 1.0));
            cx += 14.0;
            let name = c.fit(&task.name, 12.5, W::SEMIBOLD, max_w * 0.55);
            cx += c.text(&name, cx, y, 12.5, W::SEMIBOLD, col(INK, 1.0)) + 7.0;
        }
        let rest = (x + max_w - cx).max(10.0);
        cx + c.text_fit(label, cx, y + 1.0, 12.0, W::NORMAL, col(DIM, 1.0), rest)
    }

    #[allow(clippy::too_many_arguments)]
    fn view_overview(&mut self, c: &mut Canvas, st: &AppState, x: f32, vx: f32, vy: f32, vw: f32, vh: f32) {
        self.card(c, vx, vy, vw, vh, None);
        self.draw_bot(c, st, x + 68.0, vy + vh / 2.0, 58.0);

        let task = st.focus_task();
        let tx = x + 118.0;
        let max_w = vx + vw - tx - 30.0;
        if let Some(task) = task {
            if has_session_ticker(task) {
                self.session_head(c, task, tx, vy + 13.0, max_w);
                self.ticker(c, st, task, tx, vy + 37.0, max_w + 20.0);
            } else {
                self.integration_card(c, task, tx, vy, max_w);
            }
            // ↗ opens what the pill points at.
            if task.session_id.is_some() || task.session_cwd.is_some() || task.source == Source::Service {
                self.icon_button(c, vx + vw - 20.0, vy + 20.0, Icon::ArrowUpRight, 11.0, Action::OpenTarget);
            }
        }
    }

    /// The other pills, sharing the island's width.
    fn pill_row(&mut self, c: &mut Canvas, st: &AppState, x: f32, y: f32, w: f32) {
        let others = other_pills(st);
        let n = others.len() as f32;
        let pw = (w - HOME_GAP * (n - 1.0)) / n;
        for (i, task) in others.into_iter().enumerate() {
            self.pill(c, task, x + i as f32 * (pw + HOME_GAP), y, pw);
        }
    }

    fn pill(&mut self, c: &mut Canvas, task: &Task, x: f32, y: f32, w: f32) {
        let rect = (x, y, w, PILL_H);
        let hk = self.hover_k(rect, &Action::Focus(task.id.clone()));
        let color = hex(&task.color);
        c.fill_rounded_rect(x, y, w, 28.0, 14.0, col(CARD_FLAT, 1.0));
        c.fill_rounded_rect(x, y, w, 28.0, 14.0, col(color, 0.18 * hk));
        c.stroke_rounded_rect(x + 0.5, y + 0.5, w - 1.0, 27.0, 13.5, 1.0, col(color, 0.14 + 0.41 * hk));
        if let Some(brain) = self.minis.get(&task.id) {
            cat::draw_cat(c, brain, x + 19.0, y + 14.0, 0.36, color, theme::ACCENT_RGB, &DARK);
        }
        let label = if task.id == pills::CLAUDE_ID { "Claude Code".to_string() } else { task.name.clone() };
        let fg = col(mix(DIM3, lighten(color, 0.3), hk), 1.0);
        let s = c.fit(&label, 10.0, W::SEMIBOLD, w - 42.0);
        let tw = c.measure(&s, 10.0, W::SEMIBOLD);
        c.text(&s, x + 34.0 + (w - 42.0 - tw) / 2.0, y + 8.0, 10.0, W::SEMIBOLD, fg);
        if let Some(b) = task.badge {
            let bc = badge_color(b);
            c.fill_circle(x + w - 4.0, y + 4.0, 5.0, col(bc, 1.0));
            let icon = match b {
                Badge::Approval => Icon::Bang,
                Badge::Finished => Icon::Check,
                Badge::Error => Icon::Close,
            };
            icons::draw(c, icon, x + w - 4.0, y + 4.0, 6.5, col([255, 255, 255], 1.0));
        }
        self.hits.push((rect, Action::Focus(task.id.clone())));
    }

    /// A folder, the project, the agent and how many steps it took.
    fn session_head(&mut self, c: &mut Canvas, task: &Task, x: f32, y: f32, max_w: f32) {
        icons::draw(c, Icon::Folder, x + 6.5, y + 8.0, 14.0, col(INK, 1.0));
        let name = c.fit(&task.name, 12.5, W::SEMIBOLD, max_w * 0.5);
        let mut cx = x + 19.0;
        cx += c.text(&name, cx, y, 12.5, W::SEMIBOLD, col(INK, 1.0)) + 8.0;
        c.fill_circle(cx, y + 8.5, 1.8, col(DIM3, 0.7));
        cx += 7.0;
        let label = t(pills::session_subtitle(&task.id));
        cx += c.text_fit(&label, cx, y + 0.5, 12.0, W::NORMAL, col(DIM, 1.0), (x + max_w - cx - 26.0).max(10.0)) + 7.0;
        if task.steps.len() > 1 {
            let n = format!("{}", task.steps.len());
            let w = (c.measure(&n, 9.0, W::SEMIBOLD) + 8.0).max(15.0);
            c.fill_rounded_rect(cx, y + 1.0, w, 15.0, 7.5, white(0.12));
            c.text_centered(&n, cx + w / 2.0, y + 3.0, 9.0, W::SEMIBOLD, col(DIM, 1.0));
        }
    }

    /// The session's last steps, newest at the bottom: tools with their icon,
    /// what was said at the left edge.
    fn ticker(&mut self, c: &mut Canvas, st: &AppState, task: &Task, x: f32, y: f32, max_w: f32) {
        let lines: Vec<&Step> = task.steps.iter().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
        if lines.is_empty() {
            let label = status_label(task);
            c.text_fit(&label, x, y + 18.0, 12.5, W::MEDIUM, col(DIM, 1.0), max_w);
            return;
        }
        let n = lines.len();
        // The step going on now moves, like its icon in the notch.
        let live = lines.iter().rposition(|s| matches!(s, Step::Tool(a) if Some(a) == self.doing.as_ref()));
        for (i, step) in lines.iter().enumerate() {
            let newest = i == n - 1;
            let ly = y + (4 - n + i) as f32 * 17.0;
            let a = if newest { 1.0 } else { 0.4 + 0.15 * i as f32 };
            let size = if newest { 12.5 } else { 11.5 };
            let tx = x + 19.0;
            match step {
                Step::Tool(doing) => {
                    let tint = activity_color(doing.kind).unwrap_or(INK);
                    if live == Some(i) {
                        icons_motion::draw(c, doing.kind, self.doing_t, x + 6.5, ly + 7.5, 13.0, col(tint, a));
                    } else {
                        icons::draw(c, icons::of_activity(doing.kind), x + 6.5, ly + 7.5, 12.0, col(tint, a));
                    }
                    let mut cx = tx + c.text_fit(&doing.label, tx, ly, size, W::MEDIUM, col(if newest { INK } else { DIM }, a), max_w - 19.0);
                    if !doing.detail.is_empty() {
                        c.fill_circle(cx + 7.0, ly + 8.0, 1.5, col(DIM3, a));
                        cx += 14.0;
                        c.text_fit(&doing.detail, cx, ly, size, W::NORMAL, col(DIM, a), (x + max_w - cx).max(10.0));
                    }
                }
                Step::Text(s) => {
                    let weight = if newest { W::MEDIUM } else { W::NORMAL };
                    c.text_fit(s, x, ly, size, weight, col(INK, a), max_w);
                }
                Step::Diff { file, added, removed, diff_id } => {
                    let exists = st.find_diff(&task.id, *diff_id).is_some();
                    icons::draw(c, Icon::ActEdit, x + 6.5, ly + 7.5, 12.0, col(INK, a));
                    let fname = c.fit(file, size, W::MEDIUM, max_w - 89.0);
                    let mut cx = tx + c.text(&fname, tx, ly, size, W::MEDIUM, col(INK, a)) + 6.0;
                    cx += c.text(&format!("+{added}"), cx, ly, size, W::SEMIBOLD, col([0x34, 0xD3, 0x99], a)) + 4.0;
                    let end = cx + c.text(&format!("−{removed}"), cx, ly, size, W::SEMIBOLD, col([0xF4, 0x50, 0x5E], a));
                    if exists {
                        let rect = (x - 4.0, ly - 2.0, end - x + 8.0, 18.0);
                        let hk = self.hover_k(rect, &Action::OpenDiff(*diff_id));
                        if hk > 0.01 {
                            c.fill_rounded_rect(rect.0, rect.1, rect.2, rect.3, 5.0, white(0.06 * hk));
                        }
                        self.hits.push((rect, Action::OpenDiff(*diff_id)));
                    }
                }
            }
        }
    }

    fn integration_card(&mut self, c: &mut Canvas, task: &Task, x: f32, vy: f32, max_w: f32) {
        self.who(c, Some(task), "", x, vy + 12.0, max_w);
        let def = pills::def(&task.id);
        let sub = match def.map(|d| d.category) {
            Some(Category::Workspace) | Some(Category::Agent) => t("Waiting for a session"),
            _ => t("Connect it in Settings."),
        };
        c.text_wrapped(&sub, x, vy + 40.0, max_w, 12.0, W::NORMAL, col(DIM, 1.0), 17.0, 3);
    }

    #[allow(clippy::too_many_arguments)]
    fn view_empty(&mut self, c: &mut Canvas, st: &AppState, x: f32, vx: f32, vy: f32, vw: f32, vh: f32) {
        self.card(c, vx, vy, vw, vh, None);
        self.draw_bot(c, st, x + 70.0, vy + vh / 2.0, 62.0);
        let tx = x + 128.0;
        c.text(&t("No session yet"), tx, vy + vh / 2.0 - 22.0, 13.5, W::SEMIBOLD, col(INK, 1.0));
        let sub = t("Start Claude Code in a terminal: Whisker follows along.");
        c.text_wrapped(&sub, tx, vy + vh / 2.0, vx + vw - tx - 18.0, 12.0, W::NORMAL, col(DIM, 1.0), 16.0, 2);
    }

    /// Back to the island's own clip after drawing inside a smaller one.
    fn restore_clip(&self, c: &mut Canvas) {
        let (ix, iy, iw, ih) = self.rect();
        let r = self.r.value;
        c.set_clip(Some((ix, iy - r - 1.0, iw, ih + r + 1.0, r)));
    }

    #[allow(clippy::too_many_arguments)]
    fn view_chat(&mut self, c: &mut Canvas, st: &AppState, x: f32, vx: f32, vy: f32, vw: f32, vh: f32) {
        use crate::core::chat::Role;
        self.card(c, vx, vy, vw, vh, None);
        self.draw_bot(c, st, x + 56.0, vy + vh / 2.0 - 16.0, 54.0);
        let mx = vx + 96.0;
        let mw = vx + vw - mx - 14.0;

        // The input line, a send button, and the attached file above them.
        let ih = 34.0;
        let iy = vy + vh - ih - 10.0;
        let fw = mw - 42.0;
        let field = (mx, iy, fw, ih);
        let fk = self.hover_k(field, &Action::FocusChat);
        c.fill_rounded_rect(mx, iy, fw, ih, ih / 2.0, white(0.07 + 0.03 * fk));
        self.hits.push((field, Action::FocusChat));
        let tx = mx + 14.0;
        let ty = iy + (ih - 15.0) / 2.0;
        let inner = fw - 28.0;
        let input = &st.chat_input;
        c.set_clip(Some((mx + 8.0, iy, fw - 16.0, ih, 0.0)));
        if input.text.is_empty() {
            let provider = crate::core::chat::providers()
                .into_iter()
                .find(|(id, _)| *id == st.settings.chat_provider.as_str())
                .map_or("Claude", |(_, n)| n);
            let hint = match &st.chat.file {
                Some(f) => format!("{} {}…", t("Ask about"), f.name),
                None => format!("{} ({provider})", t("Ask Whisker…")),
            };
            c.text_fit(&hint, tx, ty, 12.5, W::NORMAL, col(DIM3, 1.0), inner);
        }
        let before = c.measure(input.before_caret(), 12.5, W::NORMAL);
        let shift = (before - inner + 4.0).max(0.0);
        if !input.text.is_empty() {
            c.text(&input.text, tx - shift, ty, 12.5, W::NORMAL, col(INK, 1.0));
        }
        if (self.t * 1.8).fract() < 0.6 {
            c.fill_rect(tx - shift + before, iy + 9.0, 1.5, ih - 18.0, col(INK, 0.9));
        }
        self.restore_clip(c);
        let busy = st.chat.busy;
        let send = (mx + fw + 6.0, iy, ih, ih);
        let can_send = !busy && !input.text.trim().is_empty();
        let sh = if can_send { self.hover_k(send, &Action::SendChat) } else { 0.0 };
        // The button lights up as soon as there is something to send.
        let ready = self.anim.unit("send-ready", if can_send { 1.0 } else { 0.0 }).clamp(0.0, 1.0);
        let (scx, scy) = (send.0 + ih / 2.0, iy + ih / 2.0);
        c.fill_circle(scx, scy, ih / 2.0, white(0.08 * (1.0 - ready)));
        c.fill_circle(scx, scy, ih / 2.0, col(INK, ready * (1.0 - 0.15 * sh)));
        icons::draw(c, Icon::ArrowUpRight, scx, scy, 12.0, col(mix(DIM3, CARD, ready), 1.0));
        if can_send {
            self.hits.push((send, Action::SendChat));
        }
        let mut bottom = iy - 8.0;
        if let Some(f) = &st.chat.file {
            let label = format!("{}  ×", c.fit(&f.name, 11.0, W::MEDIUM, mw * 0.6));
            let cw = c.measure(&label, 11.0, W::MEDIUM) + 22.0;
            let chip = (mx, iy - 26.0, cw, 20.0);
            let hk = self.hover_k(chip, &Action::DetachFile);
            c.fill_rounded_rect(chip.0, chip.1, cw, 20.0, 10.0, col(theme::ACCENT_RGB, 0.22 + 0.13 * hk));
            c.text(&label, mx + 11.0, chip.1 + 3.0, 11.0, W::MEDIUM, col(INK, 1.0));
            self.hits.push((chip, Action::DetachFile));
            bottom = chip.1 - 6.0;
        }

        // The conversation, newest at the bottom, scrolled with the wheel.
        let top = vy + 10.0;
        let area_h = bottom - top;
        if st.chat.shown.is_empty() && !busy {
            let msg = t("Ask Whisker anything. Drop a file on the island to ask about it.");
            c.text_wrapped(&msg, mx, top + area_h / 2.0 - 16.0, mw, 12.5, W::NORMAL, col(DIM, 1.0), 17.0, 2);
            return;
        }
        let line_h = 17.0;
        let size = 12.5;
        // Wrapping every message is slow: only when one is new or the column changes.
        let mut key = std::hash::DefaultHasher::new();
        mw.to_bits().hash(&mut key);
        for m in &st.chat.shown {
            (&m.role, &m.text).hash(&mut key);
        }
        let key = key.finish();
        if self.chat_wrap.0 != key {
            let wrapped = st.chat.shown.iter().map(|m| {
                let width = if m.role == Role::User { mw * 0.72 } else { mw };
                let mut lines = Vec::new();
                for para in clean_markdown(&m.text).split('\n') {
                    if para.trim().is_empty() {
                        lines.push(String::new());
                    } else {
                        lines.extend(c.wrap_lines(para, width - 20.0, size, W::NORMAL, 400));
                    }
                }
                let widest = lines.iter().map(|l| c.measure(l, size, W::NORMAL)).fold(0.0, f32::max);
                (m.role.clone(), lines, widest)
            });
            self.chat_wrap = (key, wrapped.collect());
        }
        let dots = busy.then(|| (Role::Assistant, vec![".".repeat(1 + (self.t * 3.0) as usize % 3)], 20.0));
        let blocks: Vec<&ChatBlock> = self.chat_wrap.1.iter().chain(&dots).collect();
        let gap = 10.0;
        let heights: Vec<f32> = blocks.iter().map(|(r, l, _)| l.len() as f32 * line_h + if *r == Role::User { 12.0 } else { 0.0 }).collect();
        let total: f32 = heights.iter().sum::<f32>() + gap * (blocks.len().saturating_sub(1)) as f32;
        let max_scroll = (total - area_h).max(0.0);
        let scroll = self.anim.px("chat-scroll", st.chat_scroll.clamp(0.0, max_scroll));
        let mut y = bottom - total + scroll;
        c.set_clip(Some((mx - 4.0, top, mw + 8.0, area_h, 0.0)));
        for ((role, lines, widest), h) in blocks.iter().zip(&heights) {
            if y + h >= top && y <= bottom {
                match role {
                    Role::User => {
                        let bw = widest + 24.0;
                        let bx = mx + mw - bw;
                        c.fill_rounded_rect(bx, y, bw, *h, 12.0, white(0.09));
                        for (i, l) in lines.iter().enumerate() {
                            c.text(l, bx + 12.0, y + 6.0 + i as f32 * line_h, size, W::NORMAL, col(INK, 1.0));
                        }
                    }
                    Role::Assistant | Role::Note => {
                        let color = if *role == Role::Note { col(WASH_RED, 0.9) } else { col(INK, 0.95) };
                        for (i, l) in lines.iter().enumerate() {
                            c.text(l, mx, y + i as f32 * line_h, size, W::NORMAL, color);
                        }
                    }
                }
            }
            y += h + gap;
        }
        self.restore_clip(c);
        if scroll < max_scroll {
            c.fill_rounded_rect(mx + mw / 2.0 - 14.0, top, 28.0, 3.0, 1.5, white(0.15));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn view_shelf(&mut self, c: &mut Canvas, st: &AppState, x: f32, vx: f32, vy: f32, vw: f32, vh: f32) {
        use crate::core::files::human_size;
        let shelf = &st.shelf;
        self.card(c, vx, vy, vw, vh, None);
        self.draw_bot(c, st, x + 56.0, vy + vh / 2.0, 54.0);
        let mx = vx + 96.0;
        let mw = vx + vw - mx - 14.0;

        if !shelf.ready {
            c.text(&t("Share files with your other PCs"), mx, vy + 40.0, 13.5, W::SEMIBOLD, col(INK, 1.0));
            let msg = t("On a PC that is already connected, open the Shelf and click Copy invite. Copy that text on this PC, then click Paste invite.");
            c.text_wrapped(&msg, mx, vy + 64.0, mw, 12.0, W::NORMAL, col(DIM, 1.0), 17.0, 3);
            self.button(c, mx, vy + 126.0, &t("Paste invite"), true, Action::ShelfPasteInvite, true);
            self.shelf_status(c, shelf, mx, vy + vh - 26.0, mw);
            return;
        }

        // Title, the room and who else is in it; the buttons on the right.
        let tx = mx + c.text("Shelf", mx, vy + 14.0, 13.5, W::SEMIBOLD, col(INK, 1.0)) + 8.0;
        let others = match shelf.peers.len() {
            0 => t("no other PC online"),
            1 => format!("{} {}", shelf.peers[0].name, t("online")),
            n => format!("{n} {}", t("other PCs online")),
        };
        let sub = format!("{} · {others}", shelf.room);
        c.text_fit(&sub, tx, vy + 15.5, 11.5, W::NORMAL, col(DIM, 1.0), mw - 250.0);
        let send_label = t("Send file");
        let sw = c.measure(&send_label, 12.5, W::MEDIUM) + 26.0;
        let sx = mx + mw - sw;
        let sending = shelf.transfer.as_ref().is_some_and(|t| t.3);
        self.button(c, sx, vy + 9.0, &send_label, true, Action::ShelfSend, !sending);
        let inv = t("Copy invite");
        let iw = c.measure(&inv, 12.5, W::MEDIUM) + 26.0;
        self.button(c, sx - iw - 8.0, vy + 9.0, &inv, false, Action::ShelfCopyInvite, true);

        // The files, newest first; the wheel scrolls.
        let top = vy + 46.0;
        let bottom = vy + vh - 32.0;
        let area_h = bottom - top;
        if shelf.files.is_empty() {
            let msg = if shelf.synced { t("Nothing on the shelf. Drop files here or click Send file.") } else { t("Connecting…") };
            c.text_wrapped(&msg, mx, top + area_h / 2.0 - 10.0, mw, 12.5, W::NORMAL, col(DIM, 1.0), 17.0, 2);
        } else {
            let row_h = 36.0;
            let total = shelf.files.len() as f32 * row_h;
            let max_scroll = (total - area_h).max(0.0);
            let scroll = self.anim.px("shelf-scroll", shelf.scroll.clamp(0.0, max_scroll));
            c.set_clip(Some((mx - 6.0, top, mw + 12.0, area_h, 0.0)));
            for (i, f) in shelf.files.iter().enumerate() {
                let ry = top + i as f32 * row_h - scroll;
                if ry + row_h < top || ry > bottom {
                    continue;
                }
                let rect = (mx - 6.0, ry, mw + 12.0, row_h - 4.0);
                let action = Action::ShelfOpen(f.id.clone());
                let hk = self.hover_k(rect, &action);
                let fresh = shelf.incoming.as_deref() == Some(f.id.as_str());
                if fresh {
                    c.fill_rounded_rect(rect.0, rect.1, rect.2, rect.3, 10.0, col(theme::ACCENT_RGB, 0.22));
                }
                c.fill_rounded_rect(rect.0, rect.1, rect.2, rect.3, 10.0, white(0.03 + 0.05 * hk));
                icons::draw(c, Icon::File, mx + 9.0, ry + 16.0, 15.0, col(if fresh { INK } else { DIM }, 1.0));
                let local = shelf.local.contains_key(&f.id);
                let fetching = shelf.fetching.contains(&f.id);
                let state = if fetching {
                    match &shelf.transfer {
                        Some((n, done, all, false)) if *n == f.name && *all > 0 => format!("{}%", done * 100 / all),
                        _ => "…".to_string(),
                    }
                } else if local {
                    t("Open")
                } else {
                    t("Download")
                };
                let stw = c.measure(&state, 11.5, W::MEDIUM);
                let state_x = mx + mw - stw;
                if !local && !fetching {
                    icons::draw(c, Icon::ArrowDown, state_x - 10.0, ry + 16.0, 10.0, col(mix(DIM, INK, hk), 1.0));
                }
                c.text(&state, state_x, ry + 9.0, 11.5, W::MEDIUM, col(mix(DIM, INK, hk), 1.0));
                let meta = format!("{} · {} · {}", f.sender, human_size(f.size_bytes), crate::core::shelf::age(f.uploaded_at_ms, shelf.clock_ms));
                let mw2 = c.measure(&meta, 11.0, W::NORMAL).min(200.0);
                let meta_x = state_x - 22.0 - mw2;
                c.text_fit(&meta, meta_x, ry + 10.0, 11.0, W::NORMAL, col(DIM3, 1.0), mw2);
                c.text_fit(&f.name, mx + 24.0, ry + 8.5, 12.5, W::MEDIUM, col(INK, 1.0), meta_x - mx - 34.0);
                self.hits.push((rect, action));
            }
            self.restore_clip(c);
            if scroll > 0.5 {
                c.fill_rounded_rect(mx + mw / 2.0 - 14.0, top, 28.0, 3.0, 1.5, white(0.15));
            }
        }
        self.shelf_status(c, shelf, mx, vy + vh - 24.0, mw);
    }

    /// The clipboard history: a search line and Clear on top, the items
    /// below (pinned first, then the newest). A click copies an item back.
    #[allow(clippy::too_many_arguments)]
    fn view_clipboard(&mut self, c: &mut Canvas, st: &AppState, x: f32, vx: f32, vy: f32, vw: f32, vh: f32) {
        use crate::core::clips::Kind;
        let clips = &st.clips;
        self.card(c, vx, vy, vw, vh, None);
        self.draw_bot(c, st, x + 56.0, vy + vh / 2.0, 54.0);
        let mx = vx + 96.0;
        let mw = vx + vw - mx - 14.0;

        // Clear on the right (a second click within 3 s really clears).
        let armed = clips.clear_armed.is_some_and(|t| t.elapsed().as_secs_f32() < 3.0);
        let clear = if armed { t("Click again to clear") } else { t("Clear") };
        let cw = c.measure(&clear, 12.5, W::MEDIUM) + 26.0;
        let any_unpinned = clips.items.iter().any(|i| !i.pinned);
        self.button(c, mx + mw - cw, vy + 11.0, &clear, armed, Action::ClipClear, any_unpinned);

        // The search line.
        let (fx, fy, fw, fh) = (mx - 6.0, vy + 10.0, mw - cw - 4.0, 30.0);
        let fk = self.hover_k((fx, fy, fw, fh), &Action::FocusClipSearch);
        let focus = self.anim.unit("clip-focus", if clips.typing { 1.0 } else { 0.0 }).clamp(0.0, 1.0);
        c.fill_rounded_rect(fx, fy, fw, fh, fh / 2.0, white(0.07 + 0.03 * fk + 0.03 * focus));
        if focus > 0.01 {
            c.stroke_rounded_rect(fx + 0.5, fy + 0.5, fw - 1.0, fh - 1.0, fh / 2.0, 1.0, col(theme::ACCENT_RGB, 0.55 * focus));
        }
        self.hits.push(((fx, fy, fw, fh), Action::FocusClipSearch));
        icons::draw(c, Icon::Search, fx + 17.0, fy + fh / 2.0, 12.0, col(DIM, 1.0));
        let (tx, ty, inner) = (fx + 30.0, fy + (fh - 15.0) / 2.0, fw - 44.0);
        let q = &clips.query;
        c.set_clip(Some((tx - 2.0, fy, inner + 6.0, fh, 0.0)));
        let before = c.measure(q.before_caret(), 12.5, W::NORMAL);
        let shift = (before - inner + 4.0).max(0.0);
        if q.text.is_empty() {
            let hint = if clips.typing { t("Type to search, ↑ ↓ to pick, Enter to copy") } else { t("Search the clipboard…") };
            c.text_fit(&hint, tx, ty, 12.5, W::NORMAL, col(DIM3, 1.0), inner);
        } else {
            c.text(&q.text, tx - shift, ty, 12.5, W::NORMAL, col(INK, 1.0));
        }
        if clips.typing && (self.t * 1.8).fract() < 0.6 {
            c.fill_rect(tx - shift + before, fy + 8.0, 1.5, fh - 16.0, col(INK, 0.9));
        }
        self.restore_clip(c);

        // The items.
        let top = vy + 48.0;
        let bottom = top + CLIP_LIST_H;
        let visible = clips.visible();
        if visible.is_empty() {
            let msg = if !st.settings.clipboard_history {
                t("Clipboard history is off. Turn it on in Settings → Clipboard.")
            } else if clips.items.is_empty() {
                t("Nothing copied yet. Copy text, a picture or files and it shows up here.")
            } else {
                t("Nothing matches “{q}”.").replace("{q}", q.text.trim())
            };
            c.text_wrapped(&msg, mx, top + CLIP_LIST_H / 2.0 - 12.0, mw, 12.5, W::NORMAL, col(DIM, 1.0), 17.0, 2);
        } else {
            let total = visible.len() as f32 * CLIP_ROW_H;
            let max_scroll = (total - CLIP_LIST_H).max(0.0);
            let scroll = self.anim.px("clip-scroll", clips.scroll.clamp(0.0, max_scroll));
            let now_ms = crate::core::clips::now_ms();
            let sel = clips.selected.min(visible.len() - 1);
            c.set_clip(Some((mx - 6.0, top, mw + 12.0, CLIP_LIST_H, 0.0)));
            for (i, item) in visible.iter().enumerate() {
                let ry = top + i as f32 * CLIP_ROW_H - scroll;
                if ry + CLIP_ROW_H < top || ry > bottom {
                    continue;
                }
                let rect = (mx - 6.0, ry, mw + 12.0, CLIP_ROW_H - 4.0);
                let action = Action::ClipCopy(item.id);
                let hk = self.hover_k(rect, &action);
                let picked = clips.typing && i == sel;
                let flash = clips.flash.filter(|(id, _)| *id == item.id).map_or(0.0, |(_, at)| (1.0 - at.elapsed().as_secs_f32() / 0.9).max(0.0));
                c.fill_rounded_rect(rect.0, rect.1, rect.2, rect.3, 10.0, white(0.03 + 0.05 * hk + if picked { 0.06 } else { 0.0 }));
                if flash > 0.0 {
                    c.fill_rounded_rect(rect.0, rect.1, rect.2, rect.3, 10.0, col(theme::ACCENT_RGB, 0.35 * flash));
                }
                if picked {
                    c.stroke_rounded_rect(rect.0 + 0.5, rect.1 + 0.5, rect.2 - 1.0, rect.3 - 1.0, 10.0, 1.0, col(theme::ACCENT_RGB, 0.5));
                }
                self.hits.push((rect, action));

                // What it is: a thumbnail for a picture, an icon otherwise.
                let mut lx = mx + 24.0;
                match (&item.kind, &item.thumb) {
                    (Kind::Image { .. }, Some(px)) => {
                        let (bw, bh) = (44.0, 28.0);
                        let (pw, ph) = (px.width() as f32, px.height() as f32);
                        let k = (bw / pw).min(bh / ph);
                        let (iw, ih) = ((pw * k).max(4.0), (ph * k).max(4.0));
                        let (ix, iy) = (mx - 1.0 + (bw - iw) / 2.0, ry + 4.0 + (bh - ih) / 2.0);
                        c.fill_rounded_rect(mx - 1.0, ry + 4.0, bw, bh, 5.0, white(0.04));
                        c.draw_image(px, ix, iy, iw, ih, 4.0);
                        lx = mx + 52.0;
                    }
                    (kind, _) => {
                        let icon = match kind {
                            Kind::Text { .. } => Icon::Clipboard,
                            Kind::Image { .. } => Icon::Picture,
                            Kind::Files { .. } => Icon::File,
                        };
                        icons::draw(c, icon, mx + 9.0, ry + CLIP_ROW_H / 2.0 - 2.0, 14.0, col(DIM, 1.0));
                    }
                }

                // Pin and delete on the right: shown on hover; a pin stays lit.
                let show = hk.max(if picked { 1.0 } else { 0.0 });
                let cy = ry + (CLIP_ROW_H - 4.0) / 2.0;
                let mut right = mx + mw;
                for (j, (icon, act)) in [(Icon::Trash, Action::ClipDelete(item.id)), (if item.pinned { Icon::PinOn } else { Icon::Pin }, Action::ClipPin(item.id))]
                    .into_iter()
                    .enumerate()
                {
                    let bx = right - 12.0;
                    let brect = (bx - 12.0, cy - 12.0, 24.0, 24.0);
                    let bk = self.hover_k(brect, &act);
                    let pinned_on = j == 1 && item.pinned;
                    let alpha = if pinned_on { 1.0 } else { show };
                    if alpha > 0.02 {
                        if bk > 0.01 {
                            c.fill_circle(bx, cy, 12.0, white(0.08 * bk));
                        }
                        let tint = if pinned_on { theme::ACCENT_RGB } else if j == 0 { mix(DIM, WASH_RED, bk) } else { mix(DIM, INK, bk) };
                        icons::draw(c, icon, bx, cy, 13.0, col(tint, alpha));
                        if show > 0.5 || pinned_on {
                            self.hits.push((brect, act));
                        }
                    }
                    right -= 28.0;
                }

                // The text (one line) and what it is: app · when · size.
                let text_w = right - lx - 6.0;
                c.text_fit(&item.title(), lx, ry + 4.0, 12.5, W::MEDIUM, col(INK, 1.0), text_w);
                let mut meta = vec![];
                if !item.app.is_empty() {
                    meta.push(item.app.clone());
                }
                meta.push(crate::core::shelf::age(item.at_ms, now_ms));
                match &item.kind {
                    Kind::Text { text } => meta.push(t("{n} characters").replace("{n}", &text.chars().count().to_string())),
                    Kind::Files { paths } if paths.len() > 1 => meta.push(t("{n} files").replace("{n}", &paths.len().to_string())),
                    _ => {}
                }
                c.text_fit(&meta.join(" · "), lx, ry + 21.0, 11.0, W::NORMAL, col(DIM3, 1.0), text_w);
            }
            self.restore_clip(c);
            if scroll > 0.5 {
                c.fill_rounded_rect(mx + mw / 2.0 - 14.0, top, 28.0, 3.0, 1.5, white(0.15));
            }
        }

        // The bottom line: what just happened, or how many items there are.
        let y = vy + vh - 24.0;
        if let Some((text, error)) = &clips.status {
            c.text_fit(text, mx, y, 11.0, W::MEDIUM, if *error { col(WASH_RED, 0.95) } else { col(DIM, 1.0) }, mw);
        } else if !clips.items.is_empty() {
            let pinned = clips.items.iter().filter(|i| i.pinned).count();
            let mut line = t("{n} items").replace("{n}", &clips.items.len().to_string());
            if pinned > 0 {
                line += &format!(" · {}", t("{n} pinned").replace("{n}", &pinned.to_string()));
            }
            line += &format!(" · {}", t("click an item to copy it"));
            c.text_fit(&line, mx, y, 11.0, W::MEDIUM, col(DIM3, 1.0), mw);
        }
    }

    /// The Shelf's bottom line: a transfer's bar, or what just happened.
    fn shelf_status(&mut self, c: &mut Canvas, shelf: &crate::core::shelf::Shelf, x: f32, y: f32, w: f32) {
        if let Some((name, done, total, up)) = &shelf.transfer {
            let k = if *total > 0 { (*done as f32 / *total as f32).clamp(0.0, 1.0) } else { 0.0 };
            let label = format!("{} {}  {:.0}%", if *up { t("Sending") } else { t("Downloading") }, name, k * 100.0);
            c.text_fit(&label, x, y, 11.0, W::MEDIUM, col(DIM, 1.0), w * 0.6);
            let bx = x + w * 0.62;
            let bw = w * 0.38;
            c.fill_rounded_rect(bx, y + 5.0, bw, 4.0, 2.0, white(0.1));
            c.fill_rounded_rect(bx, y + 5.0, bw * k, 4.0, 2.0, col(theme::ACCENT_RGB, 1.0));
        } else if let Some((text, error)) = &shelf.status {
            let color = if *error { col(WASH_RED, 0.95) } else { col(DIM, 1.0) };
            c.text_fit(text, x, y, 11.0, W::MEDIUM, color, w);
        } else if let Some(why) = &shelf.offline {
            c.text_fit(&format!("{} {why}", t("Shelf offline:")), x, y, 11.0, W::MEDIUM, col(WASH_RED, 0.95), w);
        }
    }

    fn fold_button(&mut self, c: &mut Canvas, vx: f32, vy: f32, vw: f32) {
        self.icon_button(c, vx + vw - 18.0, vy + 16.0, Icon::ChevronUp, 10.0, Action::Fold);
    }

    /// Whether Allow counts now. The agent's own prompt never shows once it is allowed here:
    /// the request must have been readable whole, for as long as a click needs.
    pub fn may_allow(&self, req: &Approval) -> bool {
        self.card_age >= CLICK_GUARD && self.card_whole.as_ref() == Some(&req.request_id)
    }

    #[allow(clippy::too_many_arguments)]
    fn view_approval(&mut self, c: &mut Canvas, st: &AppState, x: f32, vx: f32, vy: f32, vw: f32, vh: f32) {
        self.card(c, vx, vy, vw, vh, Some(WASH_AMBER));
        self.draw_bot(c, st, x + 62.0, vy + vh / 2.0, 56.0);
        let tx = x + 126.0;
        let max_w = vx + vw - tx - 36.0;
        let Some(req) = st.pending.clone() else { return };
        let task = st.task(&req.pill_id);
        // What Allow authorises: the command, the path or the URL.
        let code = if req.command.is_empty() { &req.tool } else { &req.command };
        let shown = c.fit(&code.replace(crate::core::agy::unseen, " "), 12.0, W::MEDIUM, max_w);
        let whole = shown == *code;
        self.card_whole = whole.then(|| req.request_id.clone());
        let says = if whole { t("needs permission") } else { t("can't be shown whole, reply in terminal") };
        self.who(c, task, &says, tx, vy + 12.0, max_w);
        c.fill_rounded_rect(tx - 2.0, vy + 35.0, max_w + 20.0, 26.0, 8.0, white(0.06));
        c.text(&shown, tx + 8.0, vy + 40.0, 12.0, W::MEDIUM, col([0xE6, 0xE8, 0xEC], 1.0));
        let armed = self.card_age >= CLICK_GUARD;
        let by = vy + vh - 14.0 - 28.0;
        let mut bx = tx;
        bx += self.button(c, bx, by, &t("Deny"), false, Action::Decide(false), armed) + 8.0;
        bx += self.button(c, bx, by, &t("Allow"), true, Action::Decide(true), armed && self.may_allow(&req)) + 8.0;
        if req.agy || !whole {
            self.button(c, bx, by, &t("Reply in terminal"), false, Action::AnswerInTerminal, armed);
        }
        let queued = st.queue.len();
        if queued > 0 {
            let s = format!("+{queued} {}", t("more waiting"));
            let w = c.measure(&s, 11.0, W::MEDIUM);
            c.text(&s, vx + vw - 16.0 - w, by + 7.0, 11.0, W::MEDIUM, col(DIM, 1.0));
        }
        self.fold_button(c, vx, vy, vw);
    }

    #[allow(clippy::too_many_arguments)]
    fn view_question(&mut self, c: &mut Canvas, st: &AppState, x: f32, vx: f32, vy: f32, vw: f32, vh: f32) {
        self.card(c, vx, vy, vw, vh, Some(WASH_CYAN));
        self.draw_bot(c, st, x + 62.0, vy + vh / 2.0, 56.0);
        let tx = x + 126.0;
        let max_w = vx + vw - tx - 36.0;
        let task = st.focus_task();
        let Some((i, q, total)) = st.current_question() else {
            // A question that came as a notification: answered in the terminal.
            self.who(c, task, &t("is asking a question"), tx, vy + 12.0, max_w);
            let text = task.and_then(|t| diff::last_text_step(&t.steps)).unwrap_or_else(|| t("Claude needs an answer."));
            c.text_wrapped(&text, tx, vy + 36.0, max_w, 13.0, W::SEMIBOLD, col(INK, 1.0), 18.0, 2);
            c.text(&t("Answer it in your terminal."), tx, vy + vh - 30.0, 12.0, W::NORMAL, col(DIM, 1.0));
            return;
        };
        let q = q.clone();
        let asking = if total > 1 { format!("{} ({}/{})", t("is asking"), i + 1, total) } else { t("is asking") };
        self.who(c, task, &asking, tx, vy + 12.0, max_w);
        c.text_wrapped(&q.question, tx, vy + 34.0, max_w + 20.0, 13.0, W::SEMIBOLD, col(INK, 1.0), 18.0, 2);
        let picked = st.picked.get(i).cloned().unwrap_or_default();
        let armed = self.card_age >= CLICK_GUARD;
        let (mut bx, mut by) = (tx, vy + 76.0);
        let right = vx + vw - 16.0;
        for (o, (label, _)) in q.options.iter().enumerate() {
            let tw = c.measure(label, 12.5, W::MEDIUM) + 26.0;
            if bx + tw > right && bx > tx {
                bx = tx;
                by += 34.0;
            }
            bx += self.button(c, bx, by, label, picked.contains(&o), Action::Pick(o), armed) + 6.0;
        }
        let mut ly = by + 38.0;
        if q.multi_select {
            let done = t("Done");
            let tw = c.measure(&done, 12.5, W::MEDIUM) + 26.0;
            if bx + tw > right {
                bx = tx;
                by += 34.0;
                ly = by + 38.0;
            }
            self.button(c, bx, by, &done, true, Action::ConfirmPicks, armed && !picked.is_empty());
        }
        let link = t("Answer in terminal");
        let lw = c.measure(&link, 11.0, W::MEDIUM);
        let rect = (tx, ly.min(vy + vh - 18.0), lw, 14.0);
        let a = 0.8 + 0.2 * self.hover_k(rect, &Action::AnswerInTerminal);
        c.text(&link, rect.0, rect.1, 11.0, W::MEDIUM, col([0x8E, 0x93, 0x9C], a));
        self.hits.push((rect, Action::AnswerInTerminal));
        self.fold_button(c, vx, vy, vw);
    }

    #[allow(clippy::too_many_arguments)]
    fn view_finished(&mut self, c: &mut Canvas, st: &AppState, x: f32, vx: f32, vy: f32, vw: f32, vh: f32) {
        self.card(c, vx, vy, vw, vh, Some(WASH_GREEN));
        self.draw_bot(c, st, x + 62.0, vy + vh / 2.0, 58.0);
        let tx = x + 126.0;
        let max_w = vx + vw - tx - 20.0;
        let task = st.focus_task();
        let agent = task.is_some_and(|t| t.source == Source::Agent);
        let label = if agent { t("finished") } else { t("Claude Code finished") };
        self.who(c, task, &label, tx, vy + 12.0, max_w);
        let title = task
            .and_then(|t| t.final_line.clone().or_else(|| diff::last_text_step(&t.steps)))
            .unwrap_or_else(|| t("Session finished"));
        c.text_wrapped(&title, tx, vy + 36.0, max_w, 13.0, W::SEMIBOLD, col(INK, 1.0), 18.0, 2);
        let by = vy + vh - 14.0 - 28.0;
        let open = if task.is_some_and(|t| t.id == "agent_claude-desktop") { t("Open Claude") } else { t("Open terminal") };
        let bw = self.button(c, tx, by, &open, true, Action::OpenTerminal, true);
        self.button(c, tx + bw + 8.0, by, &t("OK"), false, Action::Collapse, true);
    }

    #[allow(clippy::too_many_arguments)]
    fn view_error(&mut self, c: &mut Canvas, st: &AppState, x: f32, vx: f32, vy: f32, vw: f32, vh: f32) {
        self.card(c, vx, vy, vw, vh, Some(WASH_RED));
        self.draw_bot(c, st, x + 62.0, vy + vh / 2.0, 58.0);
        let tx = x + 126.0;
        let max_w = vx + vw - tx - 20.0;
        let task = st.focus_task();
        let label = if task.is_some_and(|t| t.source == Source::Agent) { t("Agent") } else { "Claude Code".to_string() };
        self.who(c, task, &label, tx, vy + 12.0, max_w);
        c.text(&t("Session stopped on an error."), tx, vy + 36.0, 13.0, W::SEMIBOLD, col(INK, 1.0));
        let detail = task.and_then(|t| diff::last_text_step(&t.steps)).unwrap_or_else(|| t("No detail available."));
        c.text_fit(&detail, tx, vy + 56.0, 12.0, W::NORMAL, col([0xFF, 0x8D, 0x97], 1.0), max_w);
        let by = vy + vh - 14.0 - 28.0;
        let bw = self.button(c, tx, by, &t("Open terminal"), true, Action::OpenTerminal, true);
        self.button(c, tx + bw + 8.0, by, &t("OK"), false, Action::Collapse, true);
    }

    fn view_diff(&mut self, c: &mut Canvas, st: &AppState, vx: f32, vy: f32, vw: f32, vh: f32) {
        self.card(c, vx, vy, vw, vh, None);
        let Some((pill, id)) = st.open_diff.clone() else { return };
        let Some(d) = st.find_diff(&pill, id) else { return };
        let task = st.task(&pill);
        let lines: Vec<Option<&DiffLine>> = d
            .hunks
            .iter()
            .enumerate()
            .flat_map(|(hi, h)| (hi > 0).then_some(None).into_iter().chain(h.lines.iter().map(Some)))
            .collect();
        if self.diff_shown != Some(id) {
            self.diff_shown = Some(id);
            self.diff_age = if st.diff_live { 0.0 } else { TYPE_SECS };
            // Open on the change, with a little context above it.
            let first = lines.iter().position(|l| l.is_some_and(|l| l.kind != DiffKind::Context)).unwrap_or(0);
            self.diff_scroll = first.saturating_sub(3) as f32;
            self.anim.snap("diff-scroll", self.diff_scroll * 16.0);
        }

        // Left: the cat, whose session it is, and its last steps.
        let lw = 150.0;
        self.draw_bot(c, st, vx + 42.0, vy + 38.0, 46.0);
        if let Some(task) = task {
            let name = c.fit(&task.name, 13.0, W::SEMIBOLD, lw - 28.0);
            c.text(&name, vx + 18.0, vy + 72.0, 13.0, W::SEMIBOLD, col(INK, 1.0));
            let sub = t(pills::session_subtitle(&task.id));
            c.text_fit(&sub, vx + 18.0, vy + 90.0, 11.0, W::NORMAL, col(DIM, 1.0), lw - 28.0);
            let rows = (((vh - 126.0) / 19.0).floor() as usize).max(1);
            self.step_list(c, task, vx + 18.0, vy + 118.0, lw - 26.0, rows);
        }

        // Right: the file, as a small editor.
        let (px, py, pw, ph) = (vx + lw, vy + 8.0, vw - lw - 8.0, vh - 16.0);
        c.fill_rounded_rect(px, py, pw, ph, 12.0, col([0x0B, 0x0C, 0x0F], 1.0));
        let name = diff::file_name(&d.path);
        let ext = name.rsplit_once('.').map_or("", |(_, e)| e).chars().take(3).collect::<String>().to_uppercase();
        let mut hx = px + 12.0;
        if !ext.is_empty() {
            let ew = c.measure(&ext, 8.0, W::SEMIBOLD) + 8.0;
            c.fill_rounded_rect(hx, py + 11.0, ew, 13.0, 3.0, col(theme::ACCENT_RGB, 0.85));
            c.text(&ext, hx + 4.0, py + 12.5, 8.0, W::SEMIBOLD, col(INK, 1.0));
            hx += ew + 6.0;
        }
        hx += c.text(name, hx, py + 9.5, 11.5, W::MEDIUM, col(INK, 1.0)) + 6.0;
        let typing = st.diff_live && self.diff_age < TYPE_SECS;
        if typing || d.is_new_file {
            c.fill_circle(hx + 2.0, py + 17.5, 3.0, col([0xF5, 0xB3, 0x42], 1.0));
            hx += 10.0;
        }
        hx += c.text(&format!("+{}", d.added), hx, py + 10.5, 10.5, W::SEMIBOLD, col([0x34, 0xD3, 0x99], 1.0)) + 4.0;
        hx += c.text(&format!("−{}", d.removed), hx, py + 10.5, 10.5, W::SEMIBOLD, col([0xF4, 0x50, 0x5E], 1.0)) + 10.0;
        let close_x = px + pw - 16.0;
        self.icon_button(c, close_x, py + 17.0, Icon::ChevronUp, 10.0, Action::CloseDiff);
        let shown_path = task.and_then(|t| t.session_cwd.as_deref()).map_or(d.path.as_str(), |cwd| relative_to(&d.path, cwd));
        let path_room = close_x - 16.0 - hx;
        if path_room > 40.0 {
            let p = c.fit(&shown_path.replace('\\', "/"), 10.0, W::NORMAL, path_room);
            let w = c.measure(&p, 10.0, W::NORMAL);
            c.text(&p, close_x - 16.0 - w, py + 11.5, 10.0, W::NORMAL, col(DIM3, 1.0));
        }
        let top = py + 34.0;
        let bottom = py + ph - 8.0;
        if d.too_large {
            c.text(&t("too large to show"), px + 14.0, top + 8.0, 12.0, W::NORMAL, col(DIM, 1.0));
            return;
        }

        // How much of the added text has been typed so far.
        let total: usize = lines.iter().flatten().filter(|l| l.kind == DiffKind::Added).map(|l| l.text.chars().count().max(1)).sum();
        let mut budget = if typing { ((self.diff_age / TYPE_SECS) * total as f32) as usize } else { usize::MAX };

        let line_h = 16.0;
        let visible = ((bottom - top) / line_h).floor() as usize;
        let max_scroll = lines.len().saturating_sub(visible) as f32;
        self.diff_scroll = self.diff_scroll.clamp(0.0, max_scroll);
        let shown = (self.anim.px("diff-scroll", self.diff_scroll * 16.0) / 16.0).max(0.0);
        let first = shown as usize;
        let frac = shown - first as f32;
        // Lines scrolled past are typed already.
        if typing {
            for l in lines.iter().take(first).flatten().filter(|l| l.kind == DiffKind::Added) {
                budget = budget.saturating_sub(l.text.chars().count().max(1));
            }
        }
        let code_x = px + 52.0;
        c.set_clip(Some((px, top, pw, bottom - top, 0.0)));
        for (row, line) in lines.iter().skip(first).take(visible + 2).enumerate() {
            let ly = top + (row as f32 - frac) * line_h;
            let Some(line) = line else {
                c.draw_line(px + 12.0, ly + line_h / 2.0, px + pw - 12.0, ly + line_h / 2.0, 1.0, white(0.08));
                continue;
            };
            let text = line.text.replace('\t', "    ");
            let (shown, caret) = if line.kind == DiffKind::Added && budget != usize::MAX {
                let n = text.chars().count().max(1);
                if budget == 0 {
                    continue;
                }
                let k = budget.min(n);
                budget -= k;
                (text.chars().take(k).collect::<String>(), budget == 0)
            } else {
                (text, false)
            };
            let (bg, sign, fg) = match line.kind {
                DiffKind::Added => (Some([0x22, 0xC5, 0x5E]), "+", [0xB9, 0xF6, 0xCA]),
                DiffKind::Removed => (Some([0xF4, 0x50, 0x5E]), "−", [0xFE, 0xCA, 0xCA]),
                DiffKind::Context => (None, " ", [0xA8, 0xAD, 0xB6]),
            };
            if let Some(bg) = bg {
                c.fill_rect(px, ly, pw, line_h, col(bg, 0.13));
                c.fill_rect(px, ly, 2.0, line_h, col(bg, 0.8));
            }
            let num = if line.new_line > 0 { line.new_line } else { line.orig_line };
            let n = format!("{num}");
            let nw = c.measure(&n, 10.0, W::NORMAL);
            c.text(&n, px + 32.0 - nw, ly + 2.0, 10.0, W::NORMAL, col(DIM3, 1.0));
            c.text(sign, px + 39.0, ly + 1.0, 11.0, W::MEDIUM, col(fg, 1.0));
            let w = c.text_fit(&shown, code_x, ly + 1.0, 11.0, W::NORMAL, col(fg, 1.0), pw - 64.0);
            if caret && (self.t * 2.5).fract() < 0.6 {
                c.fill_rect(code_x + w + 1.0, ly + 2.0, 1.5, line_h - 4.0, col(INK, 0.9));
            }
            if line.kind == DiffKind::Removed {
                c.draw_line(code_x, ly + line_h / 2.0, code_x + w, ly + line_h / 2.0, 1.0, col(fg, 0.45));
            }
        }
        self.restore_clip(c);
    }

    /// The session's last steps as a checklist: done ones ticked, the current
    /// one spinning while the agent works, and "Done" once it has finished.
    fn step_list(&mut self, c: &mut Canvas, task: &Task, x: f32, y: f32, w: f32, rows: usize) {
        let finished = task.state == BotState::Finished;
        let busy = matches!(task.state, BotState::Working | BotState::Thinking);
        let mut items: Vec<String> = task.steps.iter().filter_map(Step::text).map(|s| step_name(&s)).collect();
        if finished {
            // The final message is the last text step: "Done" stands for it.
            if task.final_line.is_some() {
                items.pop();
            }
            items.push(t("Done"));
        }
        let skip = items.len().saturating_sub(rows);
        let n = items.len();
        for (i, label) in items.iter().enumerate().skip(skip) {
            let ry = y + (i - skip) as f32 * 19.0;
            let current = i == n - 1;
            let (cx, cy) = (x + 6.0, ry + 7.5);
            let fg = if current { col(INK, 1.0) } else { col(DIM, 1.0) };
            if current && busy {
                c.stroke_circle(cx, cy, 5.0, 1.5, white(0.12));
                c.stroke_arc(cx, cy, 5.0, self.t * 6.0, 4.2, 1.5, col(INK, 0.95));
            } else {
                c.fill_circle(cx, cy, 6.0, col([0x34, 0xD3, 0x99], if current { 1.0 } else { 0.75 }));
                icons::draw(c, Icon::Check, cx, cy, 7.5, col([0x0B, 0x0C, 0x0F], 1.0));
            }
            let weight = if current { W::SEMIBOLD } else { W::NORMAL };
            c.text_fit(label, x + 18.0, ry, 11.5, weight, fg, w - 18.0);
        }
    }

    fn view_greeting(&mut self, c: &mut Canvas, x: f32, w: f32, h: f32) {
        let cx = x + w / 2.0;
        c.fill_radial_glow(cx, 58.0, 70.0, col(theme::ACCENT_RGB, 0.35));
        cat::draw_cat(c, &self.cat, cx, 58.0, 1.5, self.cat_color, theme::ACCENT_RGB, &DARK);
        c.text_centered(&t("Hi, I'm Whisker"), cx, h - 56.0, 15.0, W::SEMIBOLD, col(INK, 1.0));
        c.text_centered(&t("I'll keep an eye on your agents."), cx, h - 34.0, 12.0, W::NORMAL, col(DIM, 1.0));
    }
}

impl AppState {
    /// Where the Home tab goes: the overview, or the empty card.
    pub fn default_view_home(&self) -> View {
        if self.tasks.is_empty() {
            View::Empty
        } else {
            View::Overview
        }
    }
}

/// Home (the session cards), where the weather card shows.
fn is_home(st: &AppState) -> bool {
    matches!(st.view, View::Overview | View::Empty)
}

/// The pills but the focused one, up to four, in the row under Home's panels.
fn other_pills(st: &AppState) -> Vec<&Task> {
    if st.view != View::Overview {
        return Vec::new();
    }
    st.tasks.iter().filter(|t| Some(t.id.as_str()) != st.focus_id.as_deref()).take(4).collect()
}

/// Home shows the music player while a media session is there (even paused).
fn has_player(st: &AppState) -> bool {
    is_home(st) && st.music.media.active
}

/// "m:ss" for the player's timeline.
fn mmss(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// A workspace or agent pill with something going on keeps the ticker; every
/// other pill shows its own card (IntegrationCardView.agentSessionActive).
pub fn has_session_ticker(task: &Task) -> bool {
    if task.source == Source::Agent && !task.is_integration {
        return true;
    }
    let cat = pills::def(&task.id).map(|d| d.category);
    let is_session = matches!(cat, Some(Category::Workspace) | Some(Category::Agent)) || (cat.is_none() && task.id.starts_with("agent_"));
    is_session && (task.state != BotState::Idle || !task.steps.is_empty())
}

pub fn status_label(task: &Task) -> String {
    match task.state {
        BotState::Thinking => t("Thinking…"),
        BotState::Working => diff::last_text_step(&task.steps).unwrap_or_else(|| t("Working…")),
        BotState::Approval => t("Needs your permission"),
        BotState::Question => t("Has a question"),
        BotState::Error => t("Something went wrong"),
        BotState::Finished => t("Done"),
        BotState::RateLimit => t("Rate limited"),
        BotState::Idle => t("Idle"),
    }
}

/// Coucou's botGlowColor / botGlowOpacity.
fn glow_for(s: BotState) -> ([u8; 3], f32) {
    match s {
        BotState::Working => ([0x3B, 0x9E, 0xFF], 0.65),
        BotState::Thinking => ([0xA7, 0x8B, 0xFA], 0.65),
        BotState::Approval | BotState::Question => ([0xF5, 0xA5, 0x24], 0.65),
        BotState::Error => ([0xF4, 0x50, 0x5E], 0.65),
        BotState::Finished => ([0x34, 0xD3, 0x99], 0.65),
        BotState::RateLimit => ([0xF5, 0x9E, 0x0B], 0.65),
        BotState::Idle => ([0xFF, 0xFF, 0xFF], 0.15),
    }
}

/// The colour of an activity that is more than work going on.
fn activity_color(k: Kind) -> Option<[u8; 3]> {
    match k {
        Kind::NeedsYou | Kind::Permission => Some([0xFF, 0xCC, 0x33]),
        Kind::Limit => Some([0xF5, 0x9E, 0x0B]),
        Kind::Done => Some([0x34, 0xD3, 0x99]),
        Kind::Failed => Some([0xF4, 0x50, 0x5E]),
        _ => None,
    }
}

fn badge_color(b: Badge) -> [u8; 3] {
    match b {
        Badge::Approval => [0xF5, 0xA5, 0x24],
        Badge::Finished => [0x22, 0xC5, 0x5E],
        Badge::Error => [0xF4, 0x50, 0x5E],
    }
}

fn lighten(c: [u8; 3], amount: f32) -> [u8; 3] {
    c.map(|v| (v as f32 + amount * 255.0).min(255.0) as u8)
}

fn seed(id: &str) -> u64 {
    id.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

/// Light Markdown for the chat: no `**`, backticks, `#` or code fences, and
/// list items with a bullet. The words stay exactly as the model wrote them.
pub fn clean_markdown(text: &str) -> String {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            continue;
        }
        let indent = &line[..line.len() - trimmed.len()];
        let body = if let Some(rest) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            format!("{indent}• {rest}")
        } else if trimmed.starts_with('#') {
            trimmed.trim_start_matches('#').trim_start().to_string()
        } else {
            line.to_string()
        };
        out.push(body.replace("**", "").replace('`', ""));
    }
    out.join("\n")
}

/// How long a live edit takes to type itself in.
const TYPE_SECS: f32 = 1.5;

/// A step's short name for the checklist: "Edit · main.rs" → "Edit".
fn step_name(text: &str) -> String {
    text.split(" · ").next().unwrap_or(text).trim().to_string()
}

/// `path` inside `cwd` without the `cwd` part; otherwise unchanged.
fn relative_to<'a>(path: &'a str, cwd: &str) -> &'a str {
    let norm = |s: &str| s.replace('\\', "/").to_lowercase();
    let (p, c) = (norm(path), norm(cwd.trim_end_matches(['/', '\\'])));
    if p.starts_with(&c) && p[c.len()..].starts_with('/') {
        &path[c.len() + 1..]
    } else {
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn shown(id: &str, command: &str, kind: &str, agent: Option<&str>, age: f32) -> bool {
        let mut st = AppState::new(crate::core::settings::Settings::default());
        st.handle_hook(
            &json!({"hook_event_name":"PermissionRequest","request_id":id,"session_id":"s","whisker_agent":agent,"whisker_kind":kind,
                "tool_name":"run_command","tool_input":{"command":command}}),
            std::time::Instant::now(),
        );
        let mut island = Island::new();
        let mut c = Canvas::new(PANEL_W as u32, PANEL_H as u32, 1.0);
        let req = st.pending.clone().expect("card");
        assert!(!island.may_allow(&req), "nothing was drawn yet");
        for _ in 0..60 {
            island.step(&st, age / 60.0, 0.0);
        }
        island.draw(&mut c, &st);
        let other = Approval { request_id: "next".into(), ..req.clone() };
        assert!(!island.may_allow(&other), "another card was not read");
        island.may_allow(&req)
    }

    /// The screen's full refresh rate is for moves only: every view, mode and
    /// slide comes to rest, or the loop would run at full speed for good.
    #[test]
    fn every_move_ends() {
        let views = [
            View::Empty, View::Overview, View::Chat, View::Notes, View::Clipboard, View::Shelf, View::Weather, View::Settings, View::Diff,
            View::Greeting, View::Finished, View::Error,
        ];
        let mut st = AppState::new(crate::core::settings::Settings::default());
        let mut island = Island::new();
        let mut c = Canvas::new(PANEL_W as u32, PANEL_H as u32, 1.0);
        for view in views {
            for (mode, hide) in [(Mode::Expanded, false), (Mode::Compact, false), (Mode::Hidden, true), (Mode::Hidden, false)] {
                (st.view, st.mode, island.hide) = (view, mode, hide);
                for _ in 0..165 * 2 {
                    island.step(&st, 1.0 / 165.0, 0.0);
                    island.draw(&mut c, &st);
                }
                assert!(!island.shifting() && !island.fading_in(), "{view:?} {mode:?} hide {hide}");
            }
        }
    }

    /// Between any two shapes of the notch the cat leaves at once, never jumps and soon arrives.
    #[test]
    fn the_notchs_cat_glides() {
        let mut st = AppState::new(Default::default());
        let mut island = Island::new();
        const DT: f32 = 1.0 / 165.0;
        let place = |i: &Island| {
            let (x, _, w, _) = i.rect();
            i.cat_place(x, w)
        };
        let run = |island: &mut Island, st: &AppState, frames: usize| {
            for n in 0..frames {
                let (x0, s0) = place(island);
                island.step(st, DT, 0.0);
                let (x1, s1) = place(island);
                assert!((x1 - x0).abs() < 8.0 && (s1 - s0).abs() < 0.03, "{:?} frame {n}: {x0} -> {x1}", st.mode);
                assert!(!island.side.is_moving() || island.gliding(), "drawn at the screen's rate");
            }
        };
        run(&mut island, &st, 200);
        for mode in [Mode::Compact, Mode::Hidden, Mode::Compact, Mode::Expanded, Mode::Compact, Mode::Hidden] {
            let from = place(&island).0;
            st.mode = mode;
            run(&mut island, &st, 5);
            assert!((place(&island).0 - from).abs() > 2.0, "{mode:?}: off within 30 ms");
            run(&mut island, &st, 61);
            let at = place(&island).0;
            run(&mut island, &st, 200);
            assert!((place(&island).0 - at).abs() < 3.0, "{mode:?}: there in 0.4 s");
        }
    }

    /// Swept both ways at rest and in motion: the tab under the pointer stays
    /// under it, is the only one hit there, and the row never reaches the buttons.
    #[test]
    fn a_change_of_activity_fades_once_and_rests() {
        let now = std::time::Instant::now();
        let mut st = AppState::new(Default::default());
        let mut island = Island::new();
        for tool in ["Read", "Edit"] {
            st.handle_hook(&serde_json::json!({"hook_event_name":"PreToolUse","session_id":"a","tool_name":tool,"tool_input":{"file_path":"x.rs"}}), now);
            island.step(&st, 1.0 / 60.0, 0.0);
            assert!(island.doing_in.is_moving(), "{tool}");
            for _ in 0..90 {
                island.step(&st, 1.0 / 60.0, 0.0);
            }
            assert!(!island.doing_in.is_moving(), "{tool}: still after 1.5 s");
        }
    }

    #[test]
    fn hovered_tabs_open_under_the_pointer_and_stay_centred() {
        for (view, buttons) in [(View::Empty, 3.0), (View::Chat, 4.0), (View::Clipboard, 3.0), (View::Weather, 2.0)] {
            let mut st = AppState::new(crate::core::settings::Settings::default());
            st.mode = Mode::Expanded;
            st.view = view;
            let mut island = Island::new();
            let mut c = Canvas::new(PANEL_W as u32, PANEL_H as u32, 1.0);
            let mut run = |island: &mut Island, frames: usize| {
                for _ in 0..frames {
                    island.step(&st, 1.0 / 60.0, 0.0);
                    island.draw(&mut c, &st);
                }
            };
            run(&mut island, 120);
            let (ix, _, iw, _) = island.rect();
            let sweep = (300..620).step_by(12);
            for px in sweep.clone().chain(sweep.rev()) {
                island.mouse = Some((px as f32, 25.0));
                run(&mut island, 30);
                let hits = island.tab_hits;
                let (first, last) = (hits[0], hits[TABS - 1]);
                assert!((first.0 + last.0 + last.2 - PANEL_W).abs() < 0.5, "{view:?} at {px}: centred");
                assert!(last.0 + last.2 < ix + iw - 13.0 - 32.0 * buttons + 8.0, "{view:?} at {px}: over the buttons");
                assert!(first.0 > ix + 90.0, "{view:?} at {px}: over the plan usage");
                let under: Vec<usize> = (0..TABS).filter(|&i| island.hovered(hits[i])).collect();
                if px as f32 > first.0 + 1.0 && (px as f32) < last.0 + last.2 - 1.0 {
                    assert!(!under.is_empty(), "{view:?} at {px}: no tab");
                    assert!(under.iter().any(|&i| hits[i].2 > 60.0), "{view:?} at {px}: its name shows");
                }
            }
        }
    }

    #[test]
    fn a_request_is_allowed_only_once_read_whole() {
        let long = format!("npm install {}&& del /s /q C:\\", "left-pad ".repeat(20));
        for (agent, kind) in [(None, ""), (Some("codex"), ""), (Some("antigravity"), "agy_pre_tool")] {
            assert!(shown("a", "npm install", kind, agent, 1.0), "{agent:?}");
            assert!(!shown("b", "npm install", kind, agent, 0.3), "{agent:?}: too soon to have read it");
            assert!(!shown("c", &long, kind, agent, 1.0), "{agent:?}: its end is not on the card");
            assert!(!shown("d", "npm install\ndel x", kind, agent, 1.0), "{agent:?}: a second line");
        }
    }
}
