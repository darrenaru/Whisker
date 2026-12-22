//! The island's state and what hook events do to it — port of Coucou's
//! core/state.ts, island/hooks.ts and the open/close half of island/island.ts
//! (HookServer.processEvent on the Mac). MIT, see THIRD-PARTY-LICENSES.md.
//!
//! Nothing here touches the OS: what must reach the relay (ack, decline, a
//! decision) or the speakers is queued as an `Effect`, which the UI loop
//! carries out. That keeps every rule testable.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::core::activity::{self, Activity, Board, Call, Kind};
use crate::core::diff::{self, FileDiff, Step};
use crate::core::fsm::{FsmState, IslandFsm};
use crate::core::i18n::t;
use crate::core::pills::{self, Source, CLAUDE_ID, CURSOR_ID};
use crate::core::settings::Settings;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Hidden,
    Compact,
    Expanded,
}

/// How long the compact island stays once its work is done, while it still says so.
const IDLE_FOLD: std::time::Duration = std::time::Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum View {
    Overview,
    Empty,
    Approval,
    Question,
    Error,
    Finished,
    Greeting,
    /// One file's diff, from the session ticker.
    Diff,
    Chat,
    /// Files shared with the other PCs in the room.
    Shelf,
    /// The clipboard history.
    Clipboard,
    /// Notes, the island's small word processor.
    Notes,
    /// The weather where the PC is (BMKG).
    Weather,
    /// Settings (the gear in the header).
    Settings,
}

/// The Notes island: normal and maximized (width, height).
pub const NOTES_W: f32 = 760.0;
pub const NOTES_H: f32 = 380.0;
pub const NOTES_MAX_W: f32 = 900.0;
pub const NOTES_MAX_H: f32 = 500.0;
/// The Weather island (width, height).
pub const WEATHER_W: f32 = 600.0;
pub const WEATHER_H: f32 = 312.0;

impl View {
    /// Height of the open island for this view (Coucou's VIEW_LAYOUTS).
    pub fn height(self) -> f32 {
        match self {
            View::Question => 200.0,
            View::Chat => 300.0,
            View::Diff => 300.0,
            View::Greeting => 150.0,
            // Two lines of text above the buttons.
            View::Finished | View::Error => 182.0,
            View::Shelf => 250.0,
            View::Clipboard => 300.0,
            View::Notes => NOTES_H,
            View::Weather => WEATHER_H,
            View::Settings => crate::ui::settings::SETTINGS_H,
            _ => 160.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotState {
    Idle,
    Working,
    Thinking,
    Approval,
    Question,
    Error,
    Finished,
    RateLimit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Badge {
    Approval,
    Finished,
    Error,
}

#[derive(Debug, Clone)]
pub struct Task {
    pub id: String,
    pub name: String,
    pub color: String,
    pub state: BotState,
    pub steps: Vec<Step>,
    /// Position of the newest step in the whole session (steps are capped).
    pub step_seq: u64,
    pub source: Source,
    pub is_integration: bool,
    pub badge: Option<Badge>,
    pub session_cwd: Option<String>,
    pub session_id: Option<String>,
    /// The agent's final message after Stop, one line; cleared by the next turn.
    pub final_line: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AskedQuestion {
    pub question: String,
    /// (label, description)
    pub options: Vec<(String, String)>,
    pub multi_select: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Approval {
    pub request_id: String,
    pub session_id: String,
    pub pill_id: String,
    pub tool: String,
    /// What Allow really authorises: `Bash · rm -rf build`.
    pub command: String,
    pub questions: Option<Vec<AskedQuestion>>,
    /// Antigravity's command card: it always offers "Reply in terminal".
    pub agy: bool,
}

impl Approval {
    /// The view its card shows on.
    pub fn view(&self) -> View {
        if self.questions.is_some() { View::Question } else { View::Approval }
    }
}

/// Something the UI loop must do outside this module.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// Tell the relay the card is on screen.
    Ack(String),
    /// Hand the request back to the terminal.
    Decline(String),
    /// A click on Allow / Deny.
    Answer(String, &'static str),
    /// Picked options for a question: question text → label(s).
    AnswerQuestion(String, Map<String, Value>),
    Sound(&'static str),
    /// The cat reacts (emote name).
    Emote(&'static str),
}

/// Live diffs kept per pill, oldest dropped first; forgotten after an hour.
pub const MAX_DIFFS_PER_PILL: usize = 50;
pub const DIFF_TTL: Duration = Duration::from_secs(3600);
pub const MAX_STEPS: usize = 20;
/// Most requests waiting at once, the one on the card included.
pub const MAX_PENDING: usize = 5;
/// Each request gives up on its own clock.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(110);
/// The relay's clock for a request and ours may differ by this much.
const RELAY_SLACK: Duration = Duration::from_secs(3);
/// Stop → back to idle.
pub const STOP_TO_IDLE: Duration = Duration::from_millis(5200);

const TURN_OVER: &[&str] = &["Stop", "StopFailure", "UserPromptSubmit", "SessionEnd", "Interrupt"];

pub struct AppState {
    pub mode: Mode,
    pub view: View,
    pub fsm: IslandFsm,
    pub tasks: Vec<Task>,
    pub focus_id: Option<String>,
    pub pending: Option<Approval>,
    pub queue: Vec<Approval>,
    focus_before_approval: Option<String>,
    focus_before_alert: Option<String>,
    alert_pill: Option<String>,
    pub is_pinned: bool,
    pub paused: bool,
    pub settings: Settings,
    pub pointer_inside: bool,
    diffs: HashMap<String, Vec<FileDiff>>,
    diff_expiry: HashMap<String, Instant>,
    next_diff_id: u64,
    stop_timers: HashMap<String, (Instant, bool)>,
    request_deadlines: HashMap<String, Instant>,
    pub effects: Vec<Effect>,
    /// The diff open in the Diff view: (pill, diff id).
    pub open_diff: Option<(String, u64)>,
    /// The open diff arrived live (it types itself in); false once picked by hand.
    pub diff_live: bool,
    /// When the compact island ran out of work (it folds back into the notch soon after).
    idle_since: Option<Instant>,
    /// Options picked so far on the question card, per question.
    pub picked: Vec<Vec<usize>>,
    pub question_index: usize,
    /// Claude plan usage from the status line relay: (5 h %, weekly %).
    pub plan_usage: Option<(f64, f64)>,
    /// The chat in the island, its input line and how far it is scrolled up.
    pub chat: crate::core::chat::Conversation,
    pub chat_input: crate::core::textfield::TextField,
    pub chat_scroll: f32,
    pub shelf: crate::core::shelf::Shelf,
    pub clips: crate::core::clips::Clips,
    /// BMKG's forecast for where the PC is (the Weather tab, the Home card).
    pub weather: crate::core::weather::Weather,
    pub notes: crate::core::notes::Notes,
    pub last_activity: Instant,
    /// What every session does now, for the notch.
    pub board: Board,
    pub music: crate::core::music::Music,
}

impl AppState {
    pub fn new(settings: Settings) -> Self {
        let mut fsm = IslandFsm::default();
        fsm.home_to_petit = Duration::from_secs(settings.auto_close_interval);
        fsm.open_on_hover = settings.open_on_hover;
        let mut s = Self {
            mode: Mode::Hidden,
            view: View::Empty,
            fsm,
            tasks: vec![],
            focus_id: None,
            pending: None,
            queue: vec![],
            focus_before_approval: None,
            focus_before_alert: None,
            alert_pill: None,
            is_pinned: false,
            paused: false,
            settings,
            pointer_inside: false,
            diffs: HashMap::new(),
            diff_expiry: HashMap::new(),
            next_diff_id: 0,
            stop_timers: HashMap::new(),
            request_deadlines: HashMap::new(),
            effects: vec![],
            open_diff: None,
            diff_live: false,
            idle_since: None,
            picked: vec![],
            question_index: 0,
            plan_usage: None,
            chat: Default::default(),
            chat_input: crate::core::textfield::TextField::new(4000),
            chat_scroll: 0.0,
            shelf: Default::default(),
            clips: crate::core::clips::Clips::new(),
            weather: Default::default(),
            notes: crate::core::notes::Notes::new(),
            last_activity: Instant::now(),
            board: Board::default(),
            music: Default::default(),
        };
        s.load_integration_tasks();
        s.view = s.default_view();
        s
    }

    // ── Pills ───────────────────────────────────────────────────────────────

    pub fn task(&self, id: &str) -> Option<&Task> {
        self.tasks.iter().find(|t| t.id == id)
    }

    fn task_mut(&mut self, id: &str) -> Option<&mut Task> {
        self.tasks.iter_mut().find(|t| t.id == id)
    }

    pub fn focus_task(&self) -> Option<&Task> {
        self.focus_id.as_deref().and_then(|id| self.task(id)).or_else(|| self.tasks.first())
    }

    /// Something is going on: an agent working or waiting, a card, a chat answer.
    pub fn has_activity(&self) -> bool {
        self.pending.is_some()
            || self.chat.busy
            || self.board.busy()
            || self.tasks.iter().any(|t| matches!(t.state, BotState::Working | BotState::Thinking | BotState::Approval | BotState::Question | BotState::RateLimit))
    }

    /// A song plays and the notch shows it (Settings → Music).
    pub fn music_shown(&self) -> bool {
        self.settings.music_in_notch && self.music.playing()
    }

    /// Whether the island is open on this view.
    pub fn showing(&self, view: View) -> bool {
        self.mode == Mode::Expanded && self.view == view
    }

    pub fn effective_state(&self) -> BotState {
        self.focus_task().map_or(BotState::Idle, |t| t.state)
    }

    pub fn main_pill(&self) -> String {
        pills::sanitize(&self.settings.main_pill, &self.settings.active_integrations).0
    }

    /// A pill that stays when its session ends: the main pill and the declared ones.
    pub fn is_kept(&self, id: &str) -> bool {
        let (main, declared) = pills::sanitize(&self.settings.main_pill, &self.settings.active_integrations);
        id == main || declared.iter().any(|d| d == id)
    }

    pub fn pill_color(&self, id: &str, fallback: &str) -> String {
        self.settings
            .pill_colors
            .get(id)
            .filter(|c| c.len() == 7 && c.starts_with('#'))
            .cloned()
            .unwrap_or_else(|| fallback.to_string())
    }

    fn task_for(&self, d: &pills::PillDef, name: &str) -> Task {
        Task {
            id: d.id.into(),
            name: name.into(),
            color: self.pill_color(d.id, d.color),
            state: BotState::Idle,
            steps: vec![],
            step_seq: 0,
            source: d.source,
            is_integration: true,
            badge: None,
            session_cwd: None,
            session_id: None,
            final_line: None,
        }
    }

    /// The main pill always, the declared ones, none of the others — a pill
    /// mid-session stays until its session ends.
    pub fn load_integration_tasks(&mut self) {
        let (main, declared) = pills::sanitize(&self.settings.main_pill, &self.settings.active_integrations);
        self.settings.main_pill = main.clone();
        self.settings.active_integrations = declared.clone();
        for d in pills::CATALOG {
            let load = d.id == main || declared.iter().any(|x| x == d.id);
            let idx = self.tasks.iter().position(|t| t.id == d.id);
            match idx {
                None if load => {
                    let t = self.task_for(d, d.name);
                    self.tasks.push(t);
                }
                Some(i) if !load && self.tasks[i].state == BotState::Idle && self.tasks[i].steps.is_empty() => {
                    self.tasks.remove(i);
                }
                _ => {}
            }
        }
        let colors: Vec<(usize, String)> = self
            .tasks
            .iter()
            .enumerate()
            .filter_map(|(i, t)| pills::def(&t.id).map(|d| (i, self.pill_color(d.id, d.color))))
            .collect();
        for (i, c) in colors {
            self.tasks[i].color = c;
        }
        self.order_tasks();
        if self.focus_id.as_ref().is_none_or(|f| self.task(f).is_none()) {
            self.focus_id = Some(main);
        }
    }

    fn order_tasks(&mut self) {
        let main = self.main_pill();
        // Stable: equal ranks keep their order.
        self.tasks.sort_by_key(|t| pills::order_rank(&t.id, &main));
    }

    pub fn set_focus(&mut self, id: &str) {
        if let Some(t) = self.task_mut(id) {
            t.badge = None;
            self.focus_id = Some(id.to_string());
        }
    }

    fn update_task(&mut self, id: &str, state: BotState) {
        if let Some(t) = self.task_mut(id) {
            t.state = state;
        }
    }

    fn append_step(&mut self, id: &str, step: Step) {
        if let Some(t) = self.task_mut(id) {
            t.steps.push(step);
            if t.steps.len() > MAX_STEPS {
                t.steps.remove(0);
            }
            t.step_seq += 1;
        }
    }

    fn set_badge(&mut self, id: &str, badge: Option<Badge>) {
        if let Some(t) = self.task_mut(id) {
            t.badge = badge;
        }
    }

    fn insert_after_main(&mut self, t: Task) {
        let main = self.main_pill();
        let at = self.tasks.iter().position(|x| x.id == main).map_or(0, |i| i + 1);
        if self.focus_id.is_none() {
            self.focus_id = Some(t.id.clone());
        }
        self.tasks.insert(at, t);
    }

    /// The pill of a tagged agent, made on its first event.
    fn upsert_external_agent(&mut self, id: &str, name: &str, color: &str) {
        if self.task(id).is_some() {
            return;
        }
        let color = pills::def(id).map_or_else(|| color.to_string(), |d| self.pill_color(d.id, d.color));
        self.insert_after_main(Task {
            id: id.into(),
            name: name.into(),
            color,
            state: BotState::Idle,
            steps: vec![],
            step_seq: 0,
            source: Source::Agent,
            is_integration: false,
            badge: None,
            session_cwd: None,
            session_id: None,
            final_line: None,
        });
    }

    /// The pill a Claude Code session belongs to, named after its project.
    fn upsert_workspace_pill(&mut self, id: &str, name: &str, cwd: &str, session: &str) {
        if self.task(id).is_none() {
            let Some(d) = pills::def(id) else { return };
            let t = self.task_for(d, name);
            self.insert_after_main(t);
        }
        if let Some(t) = self.task_mut(id) {
            t.name = name.into();
            if !cwd.is_empty() {
                t.session_cwd = Some(cwd.into());
            }
            if !session.is_empty() {
                t.session_id = Some(session.into());
            }
        }
    }

    /// A session is over: kept pills go back as they were, others go away.
    fn remove_task(&mut self, id: &str) {
        let Some(idx) = self.tasks.iter().position(|t| t.id == id) else { return };
        self.clear_session_diffs(id);
        if self.is_kept(id) {
            let t = &mut self.tasks[idx];
            t.state = BotState::Idle;
            t.steps.clear();
            t.step_seq = 0;
            t.badge = None;
            t.final_line = None;
            t.session_id = None;
            if let Some(d) = pills::def(id) {
                t.name = d.name.into();
            }
            return;
        }
        self.tasks.remove(idx);
        if self.focus_id.as_deref() == Some(id) {
            self.focus_id = self.tasks.first().map(|t| t.id.clone()).or_else(|| Some(self.main_pill()));
        }
    }

    // ── Diffs ───────────────────────────────────────────────────────────────

    fn append_session_diff(&mut self, pill: &str, mut d: FileDiff, now: Instant) -> u64 {
        let id = self.next_diff_id;
        self.next_diff_id += 1;
        d.id = id;
        let list = self.diffs.entry(pill.to_string()).or_default();
        list.push(d);
        if list.len() > MAX_DIFFS_PER_PILL {
            list.remove(0);
        }
        self.diff_expiry.insert(pill.to_string(), now + DIFF_TTL);
        id
    }

    pub fn find_diff(&self, pill: &str, id: u64) -> Option<&FileDiff> {
        self.diffs.get(pill)?.iter().find(|d| d.id == id)
    }

    fn clear_session_diffs(&mut self, pill: &str) {
        self.diffs.remove(pill);
        self.diff_expiry.remove(pill);
    }

    // ── Approvals ───────────────────────────────────────────────────────────

    fn begin_approval(&mut self, info: Approval) {
        self.picked = info.questions.as_ref().map(|q| vec![vec![]; q.len()]).unwrap_or_default();
        self.question_index = 0;
        let pill = info.pill_id.clone();
        self.pending = Some(info);
        self.is_pinned = true;
        if self.focus_before_approval.is_none() {
            self.focus_before_approval = self.focus_id.clone();
        }
        self.set_focus(&pill);
    }

    /// The card has its answer or is withdrawn: the next in line comes up, or
    /// the pill you were on comes back.
    fn end_approval(&mut self) {
        let Some(req) = self.pending.take() else { return };
        self.is_pinned = false;
        self.update_task(&req.pill_id, BotState::Working);
        self.set_badge(&req.pill_id, None);
        if !self.queue.is_empty() {
            let next = self.queue.remove(0);
            let st = if next.questions.is_some() { BotState::Question } else { BotState::Approval };
            let pill = next.pill_id.clone();
            self.begin_approval(next);
            self.update_task(&pill, st);
            return;
        }
        let previous = self.focus_before_approval.take();
        if let Some(prev) = previous {
            if self.focus_id.as_deref() == Some(req.pill_id.as_str()) && self.task(&prev).is_some() {
                self.focus_id = Some(prev);
            }
        }
    }

    /// Takes the card down and gives the island back.
    pub fn drop_pending_card(&mut self, now: Instant) {
        if self.pending.is_none() {
            return;
        }
        self.end_approval();
        if let Some(p) = &self.pending {
            let view = p.view();
            self.effects.push(Effect::Sound(if view == View::Question { "question" } else { "approval" }));
            self.alert(view, now);
            return;
        }
        self.drop_pin(now);
        if matches!(self.view, View::Approval | View::Question) {
            let v = self.default_view();
            self.set_view(v, now);
        }
    }

    fn drop_queued(&mut self, matches: impl Fn(&Approval) -> bool) -> Vec<Approval> {
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.queue).into_iter().partition(|x| matches(x));
        self.queue = kept;
        for pill in gone.iter().map(|x| x.pill_id.clone()).collect::<std::collections::HashSet<_>>() {
            if !self.queue.iter().any(|x| x.pill_id == pill) {
                self.set_badge(&pill, None);
            }
        }
        gone
    }

    /// The relay stopped waiting: a card for that request would be lying.
    pub fn approval_expired(&mut self, request_id: &str, now: Instant) {
        // Out of time, the terminal still asks; before that it had its answer there.
        if self.request_deadlines.remove(request_id).is_some_and(|at| at <= now + RELAY_SLACK) {
            self.board.back_to_terminal(request_id);
        } else {
            self.board.relay_gone(request_id);
        }
        self.drop_queued(|x| x.request_id == request_id);
        if self.pending.as_ref().is_some_and(|p| p.request_id == request_id) {
            self.drop_pending_card(now);
        }
    }

    /// Allow or Deny clicked on the card.
    pub fn decide(&mut self, allow: bool, now: Instant) {
        let Some(p) = &self.pending else { return };
        if p.questions.is_some() {
            return;
        }
        let id = p.request_id.clone();
        self.request_deadlines.remove(&id);
        self.board.answered(&id);
        self.effects.push(Effect::Answer(id, if allow { "allow" } else { "deny" }));
        if allow {
            self.effects.push(Effect::Emote("happy"));
        }
        self.close_approval(now);
    }

    /// "Reply in terminal": the request goes back to the agent's own prompt.
    pub fn answer_in_terminal(&mut self, now: Instant) {
        let Some(p) = &self.pending else { return };
        let id = p.request_id.clone();
        self.request_deadlines.remove(&id);
        self.board.back_to_terminal(&id);
        self.effects.push(Effect::Decline(id));
        self.close_approval(now);
    }

    /// The question on screen (several are asked one after the other).
    pub fn current_question(&self) -> Option<(usize, &AskedQuestion, usize)> {
        let qs = self.pending.as_ref()?.questions.as_ref()?;
        let i = self.question_index.min(qs.len().saturating_sub(1));
        qs.get(i).map(|q| (i, q, qs.len()))
    }

    /// Clicks an option of the question on screen: a single-select question
    /// takes it as its answer and moves on; a multi-select one ticks it.
    pub fn pick_option(&mut self, option: usize, now: Instant) {
        let Some((i, q, _)) = self.current_question() else { return };
        if option >= q.options.len() || self.picked.len() <= i {
            return;
        }
        let multi = q.multi_select;
        let picks = &mut self.picked[i];
        if multi {
            if let Some(at) = picks.iter().position(|x| *x == option) {
                picks.remove(at);
            } else {
                picks.push(option);
            }
            return;
        }
        *picks = vec![option];
        self.next_question(now);
    }

    /// "Done" on a multi-select question.
    pub fn confirm_picks(&mut self, now: Instant) {
        let Some((i, _, _)) = self.current_question() else { return };
        if self.picked.get(i).is_some_and(|p| !p.is_empty()) {
            self.next_question(now);
        }
    }

    fn next_question(&mut self, now: Instant) {
        let total = self.current_question().map_or(0, |(_, _, n)| n);
        self.question_index += 1;
        if self.question_index >= total {
            self.submit_answers(now);
        }
    }

    /// Sends what was picked, if every question has an answer.
    fn submit_answers(&mut self, now: Instant) {
        let Some(p) = &self.pending else { return };
        let Some(questions) = &p.questions else { return };
        if self.picked.len() != questions.len() || self.picked.iter().any(Vec::is_empty) {
            return;
        }
        let mut answers = Map::new();
        for (asked, picks) in questions.iter().zip(&self.picked) {
            let labels: Vec<Value> = picks.iter().map(|i| Value::String(asked.options[*i].0.clone())).collect();
            let v = if asked.multi_select { Value::Array(labels) } else { labels.into_iter().next().unwrap() };
            answers.insert(asked.question.clone(), v);
        }
        let id = p.request_id.clone();
        self.request_deadlines.remove(&id);
        self.board.answered(&id);
        self.effects.push(Effect::AnswerQuestion(id, answers));
        self.effects.push(Effect::Emote("happy"));
        self.close_approval(now);
    }

    fn close_approval(&mut self, now: Instant) {
        self.end_approval();
        if let Some(p) = &self.pending {
            let view = p.view();
            self.effects.push(Effect::Sound(if view == View::Question { "question" } else { "approval" }));
            self.set_view(view, now);
            return;
        }
        self.fsm.pinned = false;
        let v = self.default_view();
        self.set_view(v, now);
    }

    // ── Island open / close (island.ts) ─────────────────────────────────────

    /// What the island opens on: a waiting card first.
    pub fn default_view(&self) -> View {
        match &self.pending {
            Some(p) if p.questions.is_some() => View::Question,
            Some(_) => View::Approval,
            None if self.tasks.is_empty() => View::Empty,
            None => View::Overview,
        }
    }

    /// Applies the state machine's transitions to the island's mode and view.
    pub fn apply_transitions(&mut self, now: Instant) {
        for (from, to) in self.fsm.take_transitions() {
            match to {
                FsmState::Hidden => self.set_mode(Mode::Hidden),
                FsmState::Petit => {
                    if from == FsmState::Hidden {
                        self.effects.push(Effect::Sound("peek"));
                    }
                    self.set_mode(Mode::Compact);
                    if from == FsmState::Greeting {
                        self.view = self.default_view();
                    }
                    if !self.pointer_inside {
                        self.fsm.mouse_left(now);
                    }
                }
                FsmState::Home => {
                    let v = self.default_view();
                    self.expand(v);
                    if !self.pointer_inside {
                        self.fsm.mouse_left(now);
                    }
                }
                FsmState::Greeting => self.expand(View::Greeting),
            }
        }
    }

    fn set_mode(&mut self, mode: Mode) {
        let prev = self.mode;
        if mode == prev {
            return;
        }
        self.mode = mode;
        if mode == Mode::Expanded {
            self.effects.push(Effect::Sound("open"));
        }
        if prev == Mode::Expanded {
            self.effects.push(Effect::Sound("close"));
            if self.pending.is_none() {
                self.is_pinned = false;
            }
            self.restore_alert_focus();
            self.open_diff = None;
        }
    }

    fn expand(&mut self, view: View) {
        self.view = view;
        self.set_mode(Mode::Expanded);
    }

    pub fn set_view(&mut self, view: View, now: Instant) {
        if self.mode != Mode::Expanded {
            self.fsm.force_home();
            self.apply_transitions(now);
        }
        self.view = view;
        self.last_activity = now;
    }

    /// Alert: open on this view. Pinned alerts never auto-close.
    pub fn alert(&mut self, view: View, now: Instant) {
        self.fsm.pinned = self.is_pinned;
        self.fsm.force_home();
        self.apply_transitions(now);
        self.expand(view);
    }

    pub fn reveal(&mut self, now: Instant) {
        self.fsm.reveal(now);
        self.apply_transitions(now);
    }

    /// An alert stopped waiting for an answer: the island may auto-close again.
    pub fn drop_pin(&mut self, now: Instant) {
        self.fsm.pinned = false;
        if !self.pointer_inside {
            self.fsm.mouse_left(now);
        }
    }

    /// ✕ / Esc: fold to the compact island. A waiting card is only folded.
    pub fn collapse(&mut self, now: Instant) {
        if self.pending.is_some() {
            self.is_pinned = true;
            self.fsm.pinned = true;
        } else {
            self.is_pinned = false;
            self.fsm.pinned = false;
        }
        self.fsm.force_petit();
        self.apply_transitions(now);
    }

    pub fn click_island(&mut self, now: Instant) {
        self.fsm.user_interacted(now);
        self.fsm.click();
        self.apply_transitions(now);
    }

    pub fn pointer_entered(&mut self, now: Instant) {
        self.pointer_inside = true;
        self.fsm.mouse_entered(now);
        self.apply_transitions(now);
    }

    pub fn pointer_left(&mut self, now: Instant) {
        self.pointer_inside = false;
        self.fsm.mouse_left(now);
        self.apply_transitions(now);
    }

    fn shows_alert(&mut self, pill: &str, focused: bool) -> bool {
        if self.pending.is_some() {
            return false;
        }
        if focused {
            return true;
        }
        if !self.settings.alerts_from_all_pills {
            return false;
        }
        if self.mode == Mode::Expanded && !matches!(self.view, View::Overview | View::Finished | View::Error | View::Empty) {
            return false;
        }
        if self.focus_before_alert.is_none() {
            self.focus_before_alert = self.focus_id.clone();
        }
        self.alert_pill = Some(pill.to_string());
        self.set_focus(pill);
        true
    }

    fn restore_alert_focus(&mut self) {
        let Some(prev) = self.focus_before_alert.take() else { return };
        let borrowed = self.alert_pill.take();
        if self.pending.is_none()
            && self.focus_id == borrowed
            && borrowed.as_deref() != Some(prev.as_str())
            && self.task(&prev).is_some()
        {
            self.set_focus(&prev);
        }
    }

    /// Fires every timer that is due: the state machine's, Stop → idle,
    /// requests the relay has given up on, and diffs an hour old.
    pub fn tick(&mut self, now: Instant) {
        self.board.tick(now);
        self.fsm.busy = self.board.busy();
        self.fsm.tick(now);
        self.apply_transitions(now);

        let due: Vec<(String, bool)> =
            self.stop_timers.iter().filter(|(_, (at, _))| *at <= now).map(|(id, (_, ext))| (id.clone(), *ext)).collect();
        for (id, external) in due {
            self.stop_timers.remove(&id);
            if external || self.mode != Mode::Expanded {
                self.restore_alert_focus();
            }
            if external {
                self.remove_task(&id);
            } else {
                self.update_task(&id, BotState::Idle);
                self.set_badge(&id, None);
            }
        }

        let expired: Vec<String> =
            self.request_deadlines.iter().filter(|(_, at)| **at <= now).map(|(id, _)| id.clone()).collect();
        for id in expired {
            self.approval_expired(&id, now);
        }

        let old: Vec<String> = self.diff_expiry.iter().filter(|(_, at)| **at <= now).map(|(p, _)| p.clone()).collect();
        for p in old {
            self.clear_session_diffs(&p);
        }

        // The compact island shows work in progress only: with nothing going on
        // it folds back into the default notch (after a moment, so "finished" reads).
        if self.mode == Mode::Compact && !self.pointer_inside && !self.has_activity() {
            let since = *self.idle_since.get_or_insert(now);
            // Without words it would only be an empty notch.
            let says = self.board.shown().is_some() || self.settings.show_clock;
            if !says || now.duration_since(since) >= IDLE_FOLD {
                self.idle_since = None;
                self.fsm.force_hidden();
                self.apply_transitions(now);
            }
        } else {
            self.idle_since = None;
        }
    }

    /// The earliest timer, so the UI loop knows how long it may sleep.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.fsm
            .next_deadline()
            .into_iter()
            .chain(self.stop_timers.values().map(|(at, _)| *at))
            .chain(self.request_deadlines.values().copied())
            .chain(self.idle_since.map(|t| t + IDLE_FOLD))
            .chain(self.board.next_deadline())
            .min()
    }

    // ── Hook events (hooks.ts) ──────────────────────────────────────────────

    pub fn handle_hook(&mut self, payload: &Value, now: Instant) {
        let s = |k: &str| payload.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        let name = s("hook_event_name");

        // Account-wide numbers from the status line relay: keep the latest only.
        if name == "StatusLine" {
            if let Some(u) = parse_plan(payload.get("rate_limits")) {
                self.plan_usage = Some(u);
            }
            return;
        }

        let request_id = s("request_id");
        if self.paused {
            // Silence would cost the agent two minutes: say so at once.
            if !request_id.is_empty() {
                self.effects.push(Effect::Decline(request_id));
            }
            return;
        }

        let cwd = s("cwd");
        let raw = diff::file_name(&cwd);
        let project = if raw.is_empty() { "Session".to_string() } else { raw.to_string() };
        let agent_raw = payload.get("whisker_agent").and_then(Value::as_str);
        let valid_agent = pills::validate_agent(agent_raw).map(str::to_string);
        let workspace_id = if s("term_editor") == "cursor" { CURSOR_ID } else { CLAUDE_ID };
        let agent_id = valid_agent.as_ref().map_or_else(|| workspace_id.to_string(), |a| format!("agent_{a}"));
        let external = valid_agent.is_some();
        let session_id = s("session_id");
        let tool = payload.get("tool_name").and_then(Value::as_str);
        let empty = Value::Object(Map::new());
        let input = payload.get("tool_input").filter(|v| v.is_object()).unwrap_or(&empty);

        let target = approval_target(tool.unwrap_or("Tool"), input);
        let (call_id, sub) = (s("tool_use_id"), s("agent_id"));
        let call = Call { id: if call_id.is_empty() { tool.unwrap_or("Tool") } else { &call_id }, agent: &sub, target: &target };

        // Requests of a turn that is over still in line are moot.
        if TURN_OVER.contains(&name.as_str()) {
            let moot = self.drop_queued(|x| x.pill_id == agent_id && x.session_id == session_id);
            for x in moot {
                self.request_deadlines.remove(&x.request_id);
                self.effects.push(Effect::Decline(x.request_id));
            }
        }
        // The turn that asked is over, or the very tool call ran: answered elsewhere.
        if let Some(p) = &self.pending {
            if settled_elsewhere(p, &name, &agent_id, &session_id, tool, input) {
                let id = p.request_id.clone();
                self.request_deadlines.remove(&id);
                self.effects.push(Effect::Decline(id));
                self.drop_pending_card(now);
            }
        }

        let focused = self.focus_id.as_deref() == Some(agent_id.as_str());

        if (name == "SessionStart" || name == "UserPromptSubmit") && agent_raw.is_none() && !cwd.is_empty() {
            self.remember_project(&cwd);
        }

        let ensure_pill = |st: &mut Self| {
            if let Some(a) = &valid_agent {
                st.upsert_external_agent(&agent_id, &pills::agent_name(a), pills::agent_color(a));
                if let Some(t) = st.task_mut(&agent_id) {
                    if !cwd.is_empty() {
                        t.session_cwd = Some(cwd.clone());
                    }
                    if !session_id.is_empty() {
                        t.session_id = Some(session_id.clone());
                    }
                }
            } else {
                st.upsert_workspace_pill(&agent_id, &project, &cwd, &session_id);
            }
        };
        let supersede_stop = |st: &mut Self| {
            if st.stop_timers.remove(&agent_id).is_some() {
                st.set_badge(&agent_id, None);
            }
        };
        let clear_final = |st: &mut Self| {
            if let Some(t) = st.task_mut(&agent_id) {
                t.final_line = None;
            }
        };
        // Alerts force the island open; work events only reveal the compact island.
        let surface = |st: &mut Self, view: View, is_alert: bool| match (st.mode, is_alert) {
            (Mode::Expanded, true) => st.set_view(view, now),
            (Mode::Expanded, false) => {}
            (_, true) => st.alert(view, now),
            (Mode::Hidden, false) => st.reveal(now),
            _ => {}
        };

        match name.as_str() {
            "SessionStart" => {
                ensure_pill(self);
                clear_final(self);
                if valid_agent.as_deref() == Some("hermes") {
                    let platform = s("platform");
                    if !platform.is_empty() && platform != "cli" {
                        let mut c = platform.chars();
                        let cap = c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default();
                        self.append_step(&agent_id, Step::Text(cap));
                    }
                }
                if s("source") == "compact" {
                    self.board.compacted(&agent_id, &session_id, now);
                }
                surface(self, View::Overview, false);
                self.effects.push(Effect::Sound("work"));
            }
            "PreCompact" => {
                ensure_pill(self);
                self.board.compacting(&agent_id, &session_id, s("trigger") == "manual", now);
                surface(self, View::Overview, false);
            }
            "UserPromptSubmit" => {
                ensure_pill(self);
                supersede_stop(self);
                clear_final(self);
                self.update_task(&agent_id, BotState::Thinking);
                self.board.turn(&agent_id, &session_id, now);
                let prompt = payload.get("prompt").or_else(|| payload.get("message")).and_then(Value::as_str);
                if let Some(step) = prompt.and_then(prompt_step) {
                    self.append_step(&agent_id, Step::Text(step));
                }
                if self.mode == Mode::Expanded && self.view == View::Finished && focused {
                    self.view = View::Overview;
                }
                surface(self, View::Overview, false);
            }
            "PreToolUse" => {
                ensure_pill(self);
                supersede_stop(self);
                clear_final(self);
                let tool = tool.unwrap_or("Tool");
                let is_question = tool == "ask_question" || tool.ends_with(":ask_question");
                let doing = activity::of_tool(tool, input);
                self.board.tool_started(&agent_id, &session_id, &call, doing.clone(), now);
                self.update_task(&agent_id, if is_question { BotState::Question } else { BotState::Working });
                self.append_step(&agent_id, Step::Tool(doing));
                if is_question {
                    self.effects.push(Effect::Sound("question"));
                    surface(self, View::Overview, true);
                } else {
                    surface(self, View::Overview, false);
                }
            }
            "PostToolUse" => {
                supersede_stop(self);
                self.board.tool_ended(&agent_id, &session_id, &call, false, now);
                let answered_question = tool == Some("AskUserQuestion")
                    && self.pending.as_ref().is_some_and(|p| p.questions.is_some() && p.session_id == session_id);
                if answered_question {
                    self.drop_pending_card(now);
                }
                self.update_task(&agent_id, BotState::Working);
                self.record_diff(&agent_id, payload, now);
            }
            "PostToolUseFailure" => {
                supersede_stop(self);
                // Esc stops the turn, and no Stop follows.
                if payload.get("is_interrupt").and_then(Value::as_bool) == Some(true) {
                    self.board.remove(&agent_id, &session_id);
                    self.update_task(&agent_id, BotState::Idle);
                    return;
                }
                self.board.tool_ended(&agent_id, &session_id, &call, true, now);
                self.update_task(&agent_id, BotState::Working);
                self.append_step(&agent_id, Step::Tool(Activity::new(Kind::Failed, t("Failed"))));
            }
            "Notification" => {
                let message = s("message");
                let lower = message.to_lowercase();
                if lower.contains("rate limit") {
                    supersede_stop(self);
                    self.update_task(&agent_id, BotState::RateLimit);
                    self.effects.push(Effect::Sound("rate"));
                } else if message.ends_with('?') {
                    supersede_stop(self);
                    self.update_task(&agent_id, BotState::Question);
                    self.board.asks(&agent_id, &session_id, "", true, &sub, "", true, now);
                    self.append_step(&agent_id, Step::Text(message));
                }
            }
            "Stop" => {
                self.update_task(&agent_id, BotState::Finished);
                self.board.finished(&agent_id, &session_id, Some(STOP_TO_IDLE), now);
                let last = payload.get("last_assistant_message").or_else(|| payload.get("message")).and_then(Value::as_str);
                let final_text = diff::to_one_line(last.unwrap_or_default(), 200);
                if !final_text.is_empty() {
                    self.append_step(&agent_id, Step::Text(final_text.clone()));
                    if let Some(t) = self.task_mut(&agent_id) {
                        t.final_line = Some(final_text);
                    }
                }
                self.effects.push(Effect::Sound("finish"));
                self.effects.push(Effect::Emote("proud"));
                if self.shows_alert(&agent_id, focused) {
                    surface(self, View::Finished, true);
                } else {
                    self.set_badge(&agent_id, Some(Badge::Finished));
                }
                self.stop_timers.insert(agent_id.clone(), (now + STOP_TO_IDLE, external));
            }
            "Interrupt" => {
                supersede_stop(self);
                self.board.remove(&agent_id, &session_id);
                self.update_task(&agent_id, BotState::Idle);
                self.set_badge(&agent_id, None);
            }
            "StopFailure" => {
                supersede_stop(self);
                self.update_task(&agent_id, BotState::Error);
                if s("error") == "rate_limit" {
                    self.board.limited(&agent_id, &session_id, now);
                } else {
                    self.board.finished(&agent_id, &session_id, None, now);
                }
                self.effects.push(Effect::Sound("error"));
                if self.shows_alert(&agent_id, focused) {
                    surface(self, View::Error, true);
                } else {
                    self.set_badge(&agent_id, Some(Badge::Error));
                }
            }
            "SessionEnd" => {
                self.stop_timers.remove(&agent_id);
                self.clear_session_diffs(&agent_id);
                self.board.remove(&agent_id, &session_id);
                self.remove_task(&agent_id);
            }
            "SubagentStart" => self.append_step(&agent_id, Step::Tool(Activity::new(Kind::Subagent, t("+ subagent")))),
            "SubagentStop" => {
                // Claude Code's own helpers end with an empty agent_type: not shown.
                if payload.get("agent_type").and_then(Value::as_str) != Some("") {
                    self.append_step(&agent_id, Step::Tool(Activity::new(Kind::Subagent, t("• subagent done"))));
                }
            }
            "PermissionRequest" => {
                let kind = payload.get("whisker_kind").and_then(Value::as_str);
                if external && !pills::takes_card(valid_agent.as_deref(), kind) {
                    if !request_id.is_empty() {
                        self.effects.push(Effect::Decline(request_id));
                    }
                    return;
                }
                let already =
                    self.pending.as_ref().is_some_and(|p| p.request_id == request_id) || self.queue.iter().any(|x| x.request_id == request_id);
                if already {
                    if !request_id.is_empty() {
                        self.effects.push(Effect::Ack(request_id));
                    }
                    return;
                }
                let total = usize::from(self.pending.is_some()) + self.queue.len();
                let asks = tool.is_some_and(activity::is_question);
                self.board.asks(&agent_id, &session_id, &request_id, asks, &sub, &target, total >= MAX_PENDING, now);
                if total >= MAX_PENDING {
                    if !request_id.is_empty() {
                        self.effects.push(Effect::Decline(request_id));
                    }
                    return;
                }
                ensure_pill(self);
                supersede_stop(self);
                let tool = tool.unwrap_or("Tool").to_string();
                let is_claude = !external || valid_agent.as_deref() == Some("claude-desktop");
                let questions = if is_claude { asked_questions(&tool, input) } else { None };
                let view = if questions.is_some() { View::Question } else { View::Approval };
                let info = Approval {
                    request_id: request_id.clone(),
                    session_id: session_id.clone(),
                    pill_id: agent_id.clone(),
                    command: approval_target(&tool, input),
                    tool,
                    questions,
                    agy: kind == Some(pills::AGY_CARD_KIND),
                };
                self.request_deadlines.insert(request_id.clone(), now + REQUEST_TIMEOUT);
                self.effects.push(Effect::Sound(if view == View::Question { "question" } else { "approval" }));
                if self.pending.is_some() {
                    self.queue.push(info);
                    self.set_badge(&agent_id, Some(Badge::Approval));
                    self.effects.push(Effect::Ack(request_id));
                    return;
                }
                self.begin_approval(info);
                self.effects.push(Effect::Ack(request_id));
                self.update_task(&agent_id, if view == View::Question { BotState::Question } else { BotState::Approval });
                self.effects.push(Effect::Emote("surprised"));
                self.alert(view, now);
            }
            _ => {}
        }
    }

    /// A finished Edit / MultiEdit / Write → a stored diff and a ticker step.
    fn record_diff(&mut self, pill: &str, payload: &Value, now: Instant) {
        if payload.get("whisker_diff_truncated").and_then(Value::as_bool) == Some(true) || self.task(pill).is_none() {
            return;
        }
        let tool = payload.get("tool_name").and_then(Value::as_str).unwrap_or_default();
        let Some(input) = payload.get("tool_input") else { return };
        let Some(d) = diff::build_file_diff(tool, input) else { return };
        let (file, added, removed) = (diff::file_name(&d.path).to_string(), d.added, d.removed);
        let id = self.append_session_diff(pill, d, now);
        self.append_step(pill, Step::Diff { file, added, removed, diff_id: id });
        // Someone watching this session in the open island sees the edit as it lands.
        let watching = self.mode == Mode::Expanded
            && matches!(self.view, View::Overview | View::Diff)
            && self.focus_id.as_deref() == Some(pill);
        if watching {
            self.open_diff = Some((pill.to_string(), id));
            self.diff_live = true;
            self.view = View::Diff;
            self.last_activity = now;
        }
    }

    /// Projects the launch card offers, most recent first (at most 8).
    pub fn remember_project(&mut self, cwd: &str) {
        let list = &mut self.settings.recent_projects;
        list.retain(|p| !p.eq_ignore_ascii_case(cwd));
        list.insert(0, cwd.to_string());
        list.truncate(8);
    }
}

/// True when `name` shows the pending card was settled somewhere else.
pub fn settled_elsewhere(p: &Approval, name: &str, agent: &str, session: &str, tool: Option<&str>, input: &Value) -> bool {
    if p.pill_id != agent || p.session_id != session {
        return false;
    }
    if TURN_OVER.contains(&name) {
        return true;
    }
    if name != "PostToolUse" && name != "PostToolUseFailure" {
        return false;
    }
    let t = tool.unwrap_or("Tool");
    t == p.tool && approval_target(t, input) == p.command
}

/// A prompt as the session's step line; text the user never typed shows as
/// its summary or command, or not at all.
pub fn prompt_step(raw: &str) -> Option<String> {
    fn tag<'a>(raw: &'a str, name: &str) -> Option<&'a str> {
        let open = format!("<{name}>");
        let close = format!("</{name}>");
        let start = raw.find(&open)? + open.len();
        let end = raw[start..].find(&close)? + start;
        Some(raw[start..end].trim())
    }
    if raw.contains("<task-notification>") {
        return tag(raw, "summary").map(str::to_string);
    }
    if let Some(c) = tag(raw, "command-name").filter(|c| !c.is_empty()) {
        return Some(c.to_string());
    }
    // Drop system reminders and local command output, then any other tag.
    let mut text = raw.to_string();
    for block in ["system-reminder", "local-command-stdout", "local-command-stderr", "local-command-caveat"] {
        let (open, close) = (format!("<{block}>"), format!("</{block}>"));
        while let Some(s) = text.find(&open) {
            let Some(e) = text[s..].find(&close) else { break };
            text.replace_range(s..s + e + close.len(), "");
        }
    }
    let mut plain = String::new();
    let mut in_tag = false;
    for c in text.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => plain.push(c),
            _ => {}
        }
    }
    let collapsed = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    (!collapsed.is_empty()).then(|| collapsed.chars().take(60).collect())
}

const APPROVAL_FIELDS: &[&str] = &["command", "file_path", "path", "url", "query", "pattern", "prompt"];

/// What the Allow button actually authorises.
pub fn approval_target(tool: &str, input: &Value) -> String {
    for f in APPROVAL_FIELDS {
        if let Some(v) = input.get(*f).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()) {
            return format!("{tool} · {v}");
        }
    }
    tool.to_string()
}

/// The questions of an AskUserQuestion call, if the island can show all of
/// them as options to pick from. Anything else is left to the terminal.
pub fn asked_questions(tool: &str, input: &Value) -> Option<Vec<AskedQuestion>> {
    if tool != "AskUserQuestion" {
        return None;
    }
    let mut out = vec![];
    for raw in input.get("questions")?.as_array()? {
        let question = raw.get("question").and_then(Value::as_str).unwrap_or_default().to_string();
        let options: Vec<(String, String)> = raw
            .get("options")
            .and_then(Value::as_array)
            .map(|opts| {
                opts.iter()
                    .filter_map(|o| {
                        let label = o.get("label").and_then(Value::as_str).filter(|l| !l.is_empty())?;
                        let desc = o.get("description").and_then(Value::as_str).unwrap_or_default();
                        Some((label.to_string(), desc.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        // A question cut short by the relay would be answered under the wrong text.
        if question.is_empty() || question.ends_with('…') || options.len() < 2 {
            return None;
        }
        let multi_select = raw.get("multiSelect").and_then(Value::as_bool) == Some(true);
        out.push(AskedQuestion { question, options, multi_select });
    }
    (!out.is_empty()).then_some(out)
}

/// Claude Code's status line `rate_limits` → (5 h %, weekly %).
pub fn parse_plan(v: Option<&Value>) -> Option<(f64, f64)> {
    let v = v?;
    let pct = |k: &str| v.get(k).and_then(|w| w.get("used_percentage")).and_then(Value::as_f64);
    let five = pct("five_hour");
    let week = pct("seven_day");
    (five.is_some() || week.is_some()).then(|| (five.unwrap_or(0.0), week.unwrap_or(0.0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn state() -> AppState {
        AppState::new(Settings::default())
    }

    fn ev(v: Value) -> Value {
        v
    }

    #[test]
    fn the_compact_island_folds_back_once_the_work_is_done() {
        let now = Instant::now();
        let mut s = state();
        s.handle_hook(&ev(json!({"hook_event_name":"UserPromptSubmit","session_id":"a","cwd":"C:\\code\\whisker","prompt":"go"})), now);
        assert_eq!(s.mode, Mode::Compact);
        s.tick(now + Duration::from_secs(30));
        assert_eq!(s.mode, Mode::Compact, "stays while the agent works");
        s.handle_hook(&ev(json!({"hook_event_name":"Stop","session_id":"a","cwd":"C:\\code\\whisker"})), now + Duration::from_secs(31));
        // The finished card opens; OK folds it into the compact island.
        s.collapse(now + Duration::from_secs(32));
        s.tick(now + Duration::from_secs(32));
        assert_eq!(s.mode, Mode::Compact, "a moment to read that it finished");
        s.tick(now + Duration::from_secs(35));
        assert_eq!(s.mode, Mode::Hidden, "then back to the default notch");
    }

    #[test]
    fn an_empty_compact_notch_folds_at_once() {
        let now = Instant::now();
        let mut s = state();
        s.fsm.force_home();
        s.apply_transitions(now);
        s.collapse(now);
        assert_eq!(s.mode, Mode::Compact);
        s.tick(now);
        assert_eq!(s.mode, Mode::Hidden);
    }

    #[test]
    fn the_open_island_follows_a_watched_sessions_edits() {
        let now = Instant::now();
        let mut s = state();
        let edit = |s: &mut AppState, sid: &str| {
            s.handle_hook(
                &ev(json!({"hook_event_name":"PostToolUse","session_id":sid,"cwd":"C:\\code\\whisker","tool_name":"Edit","tool_input":{"file_path":"C:\\code\\whisker\\a.rs","old_string":"x","new_string":"y"}})),
                now,
            )
        };
        s.handle_hook(&ev(json!({"hook_event_name":"UserPromptSubmit","session_id":"a","cwd":"C:\\code\\whisker","prompt":"go"})), now);
        // Folded: nobody is watching, the island stays as it is.
        edit(&mut s, "a");
        assert_ne!(s.view, View::Diff);
        assert!(s.open_diff.is_none());
        // Open on the session: the edit shows, typing itself in.
        s.set_focus(CLAUDE_ID);
        s.set_view(View::Overview, now);
        edit(&mut s, "a");
        assert_eq!(s.view, View::Diff);
        assert!(s.diff_live);
        let first = s.open_diff.clone().unwrap().1;
        edit(&mut s, "a");
        assert!(s.open_diff.clone().unwrap().1 > first, "the newest edit replaces it");
        // Another view (the chat) is left alone.
        s.set_view(View::Chat, now);
        edit(&mut s, "a");
        assert_eq!(s.view, View::Chat);
    }

    #[test]
    fn a_session_shows_its_steps_on_the_workspace_pill() {
        let now = Instant::now();
        let mut s = state();
        s.handle_hook(&ev(json!({"hook_event_name":"SessionStart","session_id":"a","cwd":"C:\\code\\whisker"})), now);
        assert_eq!(s.mode, Mode::Compact);
        s.handle_hook(&ev(json!({"hook_event_name":"UserPromptSubmit","session_id":"a","cwd":"C:\\code\\whisker","prompt":"fix the <b>bug</b>"})), now);
        let t = s.task(CLAUDE_ID).unwrap();
        assert_eq!(t.name, "whisker");
        assert_eq!(t.state, BotState::Thinking);
        assert_eq!(t.steps.last(), Some(&Step::Text("fix the bug".into())));
        s.handle_hook(&ev(json!({"hook_event_name":"PreToolUse","session_id":"a","tool_name":"Bash","tool_input":{"command":"cargo test"}})), now);
        assert_eq!(diff::last_text_step(&s.task(CLAUDE_ID).unwrap().steps), Some("Bash · cargo test".to_string()));
        s.handle_hook(
            &ev(json!({"hook_event_name":"PostToolUse","session_id":"a","tool_name":"Edit","tool_input":{"file_path":"C:\\code\\a.rs","old_string":"x","new_string":"y"}})),
            now,
        );
        let last = s.task(CLAUDE_ID).unwrap().steps.last().cloned().unwrap();
        let Step::Diff { file, added, removed, diff_id } = last else { panic!() };
        assert_eq!((file.as_str(), added, removed), ("a.rs", 1, 1));
        assert!(s.find_diff(CLAUDE_ID, diff_id).is_some());
    }

    fn shown(s: &AppState) -> Option<Kind> {
        s.board.shown().map(|a| a.kind)
    }

    #[test]
    fn needing_you_is_never_covered_by_other_events() {
        let now = Instant::now();
        let mut s = state();
        let ask = json!({"hook_event_name":"PermissionRequest","request_id":"r1","session_id":"a","tool_name":"Bash","tool_input":{"command":"rm x"}});
        let other = |s: &mut AppState| {
            for ev in ["PreToolUse", "PostToolUse", "PostToolUseFailure"] {
                for session in ["a", "b"] {
                    s.handle_hook(&json!({"hook_event_name":ev,"session_id":session,"agent_id":"helper","tool_name":"Read","tool_input":{"file_path":"x"}}), now);
                }
            }
            s.handle_hook(&json!({"hook_event_name":"Stop","session_id":"b"}), now);
        };
        s.handle_hook(&ask, now);
        other(&mut s);
        assert_eq!(shown(&s), Some(Kind::Permission));
        // Sent back to the terminal it still waits, also once the relay is gone.
        s.answer_in_terminal(now);
        s.approval_expired("r1", now);
        other(&mut s);
        assert_eq!(shown(&s), Some(Kind::Permission));
        assert!(s.has_activity());
        // The command ran: it was allowed there.
        s.handle_hook(&json!({"hook_event_name":"PostToolUse","session_id":"a","tool_name":"Bash","tool_input":{"command":"rm x"}}), now);
        assert_ne!(shown(&s), Some(Kind::Permission));
    }

    #[test]
    fn the_notch_stays_open_through_a_long_silent_step() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut s = state();
        s.handle_hook(&json!({"hook_event_name":"UserPromptSubmit","session_id":"a","prompt":"go"}), t0);
        for i in 1..=200 {
            s.tick(at(i));
            assert_eq!(s.mode, Mode::Compact, "thinking, {i} s");
        }
        s.handle_hook(&json!({"hook_event_name":"PreToolUse","session_id":"a","tool_name":"Bash","tool_input":{"command":"cargo build"}}), at(200));
        // Opened by a hover meanwhile, it folds to the activity, not away.
        s.fsm.open_on_hover = true;
        s.pointer_entered(at(201));
        s.tick(at(202));
        assert_eq!(s.mode, Mode::Expanded);
        s.pointer_left(at(203));
        for i in 204..=780 {
            s.tick(at(i));
            assert_eq!(s.mode, Mode::Compact, "a ten minute build, {i} s");
        }
        // Esc sends nothing: silence folds it in the end.
        s.handle_hook(&json!({"hook_event_name":"PostToolUse","session_id":"a","tool_name":"Bash","tool_input":{"command":"cargo build"}}), at(780));
        for i in 781..=1200 {
            s.tick(at(i));
        }
        assert_eq!(s.mode, Mode::Hidden);
    }

    #[test]
    fn compacting_shows_until_the_session_starts_again() {
        let now = Instant::now();
        for (trigger, after) in [("auto", Kind::Thinking), ("manual", Kind::Done)] {
            let mut s = state();
            s.handle_hook(&json!({"hook_event_name":"UserPromptSubmit","session_id":"a","prompt":"go"}), now);
            s.handle_hook(&json!({"hook_event_name":"PreCompact","session_id":"a","trigger":trigger}), now);
            s.tick(now + Duration::from_secs(120));
            assert_eq!(shown(&s), Some(Kind::Compact));
            assert_eq!(s.mode, Mode::Compact);
            let end = now + Duration::from_secs(121);
            s.handle_hook(&json!({"hook_event_name":"SessionStart","session_id":"a","source":"compact"}), end);
            assert_eq!(shown(&s), Some(after));
        }
        // Stopped by the user: nothing tells, silence ends it.
        let mut s = state();
        s.handle_hook(&json!({"hook_event_name":"PreCompact","session_id":"a","trigger":"manual"}), now);
        s.tick(now + Duration::from_secs(301));
        assert_eq!(shown(&s), None);
    }

    #[test]
    fn a_usage_limit_is_told_from_an_error() {
        let now = Instant::now();
        for (error, kind) in [("rate_limit", Kind::Limit), ("server_error", Kind::Failed)] {
            let mut s = state();
            s.handle_hook(&json!({"hook_event_name":"StopFailure","session_id":"a","error":error}), now);
            assert_eq!(shown(&s), Some(kind));
            s.tick(now + Duration::from_secs(31));
            assert_eq!(shown(&s), None);
        }
    }

    #[test]
    fn needing_you_ends_with_the_answer() {
        let now = Instant::now();
        let ask = json!({"hook_event_name":"PermissionRequest","request_id":"r1","session_id":"a","tool_name":"Bash","tool_input":{"command":"rm x"}});
        let mut s = state();
        s.handle_hook(&ask, now);
        s.decide(true, now);
        assert_eq!(shown(&s), Some(Kind::Thinking));
        // Answered in the terminal: the relay goes early.
        let mut s = state();
        s.handle_hook(&ask, now);
        s.approval_expired("r1", now + Duration::from_secs(5));
        assert_eq!(shown(&s), Some(Kind::Thinking));
        // Nobody answered: the terminal still asks.
        let mut s = state();
        s.handle_hook(&ask, now);
        s.tick(now + Duration::from_secs(111));
        s.approval_expired("r1", now + Duration::from_secs(111));
        assert_eq!(shown(&s), Some(Kind::Permission));
        // A question waits from its tool call on, and is one with its card.
        let mut s = state();
        let q = json!({"questions":[{"question":"Which?","options":[{"label":"A"},{"label":"B"}]}]});
        s.handle_hook(&json!({"hook_event_name":"PreToolUse","session_id":"a","tool_name":"AskUserQuestion","tool_input":q}), now);
        assert_eq!(shown(&s), Some(Kind::NeedsYou));
        s.handle_hook(&json!({"hook_event_name":"PermissionRequest","request_id":"q","session_id":"a","tool_name":"AskUserQuestion","tool_input":q}), now);
        s.pick_option(0, now);
        assert_eq!(shown(&s), Some(Kind::Thinking));
    }

    #[test]
    fn a_permission_request_puts_a_card_up_and_the_click_answers_it() {
        let now = Instant::now();
        let mut s = state();
        s.handle_hook(
            &ev(json!({"hook_event_name":"PermissionRequest","request_id":"r1","session_id":"a","tool_name":"Bash","tool_input":{"command":"rm -rf build"}})),
            now,
        );
        assert_eq!(s.mode, Mode::Expanded);
        assert_eq!(s.view, View::Approval);
        assert!(s.effects.contains(&Effect::Ack("r1".into())));
        assert_eq!(s.pending.as_ref().unwrap().command, "Bash · rm -rf build");
        // Leaving the pointer away never folds a pinned card.
        s.pointer_left(now);
        s.tick(now + Duration::from_secs(60));
        assert_eq!(s.view, View::Approval);
        s.effects.clear();
        s.decide(true, now);
        assert!(s.effects.contains(&Effect::Answer("r1".into(), "allow")));
        assert!(s.pending.is_none());
        assert_eq!(s.view, View::Overview);
    }

    #[test]
    fn requests_queue_and_the_next_one_takes_the_card() {
        let now = Instant::now();
        let mut s = state();
        for (id, sess) in [("r1", "a"), ("r2", "b")] {
            s.handle_hook(
                &ev(json!({"hook_event_name":"PermissionRequest","request_id":id,"session_id":sess,"tool_name":"Write","tool_input":{"file_path":"x"}})),
                now,
            );
        }
        assert_eq!(s.pending.as_ref().unwrap().request_id, "r1");
        assert_eq!(s.queue.len(), 1);
        s.decide(false, now);
        assert_eq!(s.pending.as_ref().unwrap().request_id, "r2");
        assert_eq!(s.view, View::Approval);
    }

    #[test]
    fn a_request_answered_in_the_terminal_goes_away() {
        let now = Instant::now();
        let mut s = state();
        s.handle_hook(
            &ev(json!({"hook_event_name":"PermissionRequest","request_id":"r1","session_id":"a","tool_name":"Bash","tool_input":{"command":"ls"}})),
            now,
        );
        s.handle_hook(&ev(json!({"hook_event_name":"PostToolUse","session_id":"a","tool_name":"Bash","tool_input":{"command":"ls"}})), now);
        assert!(s.pending.is_none());
        assert!(s.effects.contains(&Effect::Decline("r1".into())));
        // And the relay hanging up does the same.
        s.handle_hook(
            &ev(json!({"hook_event_name":"PermissionRequest","request_id":"r2","session_id":"a","tool_name":"Bash","tool_input":{"command":"ls"}})),
            now,
        );
        s.approval_expired("r2", now);
        assert!(s.pending.is_none());
    }

    #[test]
    fn a_request_gives_up_after_110_seconds() {
        let now = Instant::now();
        let mut s = state();
        s.handle_hook(
            &ev(json!({"hook_event_name":"PermissionRequest","request_id":"r1","session_id":"a","tool_name":"Bash","tool_input":{"command":"ls"}})),
            now,
        );
        s.tick(now + Duration::from_secs(111));
        assert!(s.pending.is_none());
    }

    #[test]
    fn questions_are_answered_with_the_picked_labels() {
        let now = Instant::now();
        let mut s = state();
        let q = json!({"questions":[{"question":"Which one?","options":[{"label":"A"},{"label":"B","description":"bee"}]}]});
        s.handle_hook(
            &ev(json!({"hook_event_name":"PermissionRequest","request_id":"q1","session_id":"a","tool_name":"AskUserQuestion","tool_input":q})),
            now,
        );
        assert_eq!(s.view, View::Question);
        s.pick_option(1, now);
        let answered = s.effects.iter().find_map(|e| match e {
            Effect::AnswerQuestion(id, a) => Some((id.clone(), a.clone())),
            _ => None,
        });
        let (id, a) = answered.expect("answered");
        assert_eq!(id, "q1");
        assert_eq!(a["Which one?"], "B");
        // An agent other than Claude Code never gets the question card.
        assert!(asked_questions("Bash", &json!({})).is_none());
    }

    #[test]
    fn agents_get_their_own_pill_and_lose_it_after_stop() {
        let now = Instant::now();
        let mut s = state();
        s.handle_hook(&ev(json!({"hook_event_name":"UserPromptSubmit","whisker_agent":"gemini","session_id":"g","prompt":"hi"})), now);
        assert!(s.task("agent_gemini").is_some());
        s.handle_hook(&ev(json!({"hook_event_name":"Stop","whisker_agent":"gemini","session_id":"g","last_assistant_message":"**Done**"})), now);
        assert_eq!(s.task("agent_gemini").unwrap().final_line.as_deref(), Some("Done"));
        s.tick(now + Duration::from_secs(6));
        assert!(s.task("agent_gemini").is_none());
        // A request from an agent that takes no decisions goes back at once.
        s.handle_hook(&ev(json!({"hook_event_name":"PermissionRequest","whisker_agent":"gemini","request_id":"x"})), now);
        assert!(s.effects.contains(&Effect::Decline("x".into())));
    }

    #[test]
    fn claude_code_goes_back_to_idle_after_stop() {
        let now = Instant::now();
        let mut s = state();
        s.handle_hook(&ev(json!({"hook_event_name":"Stop","session_id":"a","last_assistant_message":"ok"})), now);
        assert_eq!(s.task(CLAUDE_ID).unwrap().state, BotState::Finished);
        assert_eq!(s.view, View::Finished);
        s.tick(now + Duration::from_secs(6));
        assert_eq!(s.task(CLAUDE_ID).unwrap().state, BotState::Idle);
    }

    #[test]
    fn paused_declines_at_once() {
        let now = Instant::now();
        let mut s = state();
        s.paused = true;
        s.handle_hook(&ev(json!({"hook_event_name":"PermissionRequest","request_id":"p"})), now);
        assert_eq!(s.effects, vec![Effect::Decline("p".into())]);
        assert!(s.pending.is_none());
    }

    #[test]
    fn prompts_lose_their_tags() {
        assert_eq!(prompt_step("<command-name>/clear</command-name>").as_deref(), Some("/clear"));
        assert_eq!(prompt_step("<task-notification><summary>done</summary></task-notification>").as_deref(), Some("done"));
        assert_eq!(prompt_step("<system-reminder>x</system-reminder>  hi  there").as_deref(), Some("hi there"));
        assert_eq!(prompt_step("<system-reminder>x</system-reminder>"), None);
    }

    #[test]
    fn the_plan_line_is_read() {
        let v = json!({"five_hour":{"used_percentage":42.0},"seven_day":{"used_percentage":10.5}});
        assert_eq!(parse_plan(Some(&v)), Some((42.0, 10.5)));
        assert_eq!(parse_plan(Some(&json!({}))), None);
    }
}
