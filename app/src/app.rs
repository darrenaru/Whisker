//! The UI thread: window, tray, shortcuts and the frame loop. Hook events
//! come from the pipe thread through `core::events`; clicks and keys come
//! from the window procedure through a small queue. Everything that changes
//! the island goes through `AppState`, and what it asks for (`Effect`) is
//! carried out here.

use std::cell::RefCell;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, GetLastInputInfo, RegisterHotKey, LASTINPUTINFO, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, VK_ESCAPE, VK_LEFT, VK_RIGHT,
};
use windows::Win32::UI::Shell::{DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DispatchMessageW, MessageBoxW, PeekMessageW, PostQuitMessage, TranslateMessage, IDYES, MA_NOACTIVATE,
    MB_ICONINFORMATION, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, MSG, PM_REMOVE, WM_DESTROY,
    WM_HOTKEY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_QUIT,
    WM_RBUTTONUP, WM_RBUTTONDOWN, WM_CONTEXTMENU, WM_LBUTTONDBLCLK, WM_CHAR, WM_DROPFILES, WM_SETCURSOR, SetCursor,
    WM_DISPLAYCHANGE, WM_DPICHANGED,
    LoadCursorW, IDC_IBEAM,
};

use crate::core::events::{self, AppEvent};
use crate::core::i18n::{self, t};
use crate::core::state::{AppState, Approval, Effect, Mode, View};
use crate::core::textfield::Edit;
use crate::core::{agents, agy, autohide, chat, clips, config_file, files, install, log, lyrics, notes, recap, session_window, settings, shelf};
use crate::core::notes::Focus;
use crate::platform::window::{self, FramePacer, Overlay, WM_TRAY};
use crate::platform::{audio, autostart, clipboard, filedialog, media, pipe, secrets, sound, tray, win};
use crate::ui::canvas::Canvas;
use crate::ui::island::{Action, Island, MenuCmd, NoteCmd, CLIP_LIST_H, CLIP_ROW_H, PANEL_H, PANEL_W};
use crate::ui::settings::{Field, Hookable, SettingsAction, Status, Tab};
use crate::ui::theme::hex;

#[derive(Debug)]
enum Input {
    Move(f32, f32),
    Down(f32, f32),
    Up(f32, f32),
    Right(f32, f32),
    Wheel(f32),
    Hotkey(i32),
    Tray(u32),
    Key(u32),
    /// A typed character (WM_CHAR).
    Char(u32),
    /// Files Windows delivered through a real drop on the island.
    Drop(Vec<std::path::PathBuf>),
    /// Something was copied (WM_CLIPBOARDUPDATE).
    ClipboardChanged,
    /// The resolution, the scaling or the primary monitor changed.
    DisplayChanged,
}

thread_local! {
    static INPUTS: RefCell<Vec<Input>> = const { RefCell::new(Vec::new()) };
    static SCALE: std::cell::Cell<f32> = const { std::cell::Cell::new(1.0) };
    /// The pointer is over the Notes page: a text cursor.
    static IBEAM: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Is this key held down now?
fn held(vk: u16) -> bool {
    (unsafe { GetKeyState(vk as i32) }) < 0
}

fn push(i: Input) {
    INPUTS.with(|q| q.borrow_mut().push(i));
}

fn lparam_xy(l: LPARAM) -> (f32, f32) {
    let s = SCALE.with(|s| s.get());
    let x = (l.0 & 0xFFFF) as i16 as f32;
    let y = ((l.0 >> 16) & 0xFFFF) as i16 as f32;
    (x / s, y / s)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => {
            let (x, y) = lparam_xy(lp);
            push(Input::Move(x, y));
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let (x, y) = lparam_xy(lp);
            push(Input::Down(x, y));
        }
        WM_LBUTTONUP => {
            let (x, y) = lparam_xy(lp);
            push(Input::Up(x, y));
        }
        WM_RBUTTONDOWN | WM_CONTEXTMENU => return LRESULT(0),
        WM_RBUTTONUP => {
            let (x, y) = lparam_xy(lp);
            push(Input::Right(x, y));
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => push(Input::Wheel(((wp.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0)),
        WM_HOTKEY => push(Input::Hotkey(wp.0 as i32)),
        WM_KEYDOWN => push(Input::Key(wp.0 as u32)),
        WM_CHAR => push(Input::Char(wp.0 as u32)),
        WM_DROPFILES => {
            let drop = HDROP(wp.0 as *mut _);
            let n = DragQueryFileW(drop, u32::MAX, None);
            let mut paths = Vec::new();
            for i in 0..n {
                let len = DragQueryFileW(drop, i, None) as usize;
                let mut buf = vec![0u16; len + 1];
                DragQueryFileW(drop, i, Some(&mut buf));
                paths.push(std::path::PathBuf::from(String::from_utf16_lossy(&buf[..len])));
            }
            DragFinish(drop);
            push(Input::Drop(paths));
            return LRESULT(0);
        }
        WM_SETCURSOR if IBEAM.with(|c| c.get()) => {
            if let Ok(cursor) = LoadCursorW(None, IDC_IBEAM) {
                SetCursor(Some(cursor));
                return LRESULT(1);
            }
        }
        WM_TRAY => push(Input::Tray(lp.0 as u32)),
        clipboard::WM_CLIPBOARDUPDATE => push(Input::ClipboardChanged),
        WM_DISPLAYCHANGE | WM_DPICHANGED => push(Input::DisplayChanged),
        WM_DESTROY => PostQuitMessage(0),
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

// Global shortcuts (Ctrl+Alt+…), as in Coucou's README.
const HK_TOGGLE: i32 = 1;
const HK_ALERT: i32 = 2;
const HK_TERMINAL: i32 = 3;
const HK_NEXT: i32 = 4;
const HK_PREV: i32 = 5;
const HK_MUTE: i32 = 6;
const HK_CHAT: i32 = 7;
const HK_CLIPBOARD: i32 = 8;

struct App {
    /// The island moves: pictures follow the screen's refresh.
    smooth: bool,
    /// Width and height the window's region keeps while the island moves.
    room: (f32, f32),
    st: AppState,
    island: Island,
    overlay: Overlay,
    canvas: Canvas,
    tray: Option<tray::Tray>,
    rx: Receiver<AppEvent>,
    pressed: Option<Action>,
    greet_started: Instant,
    greet_done: bool,
    quit: bool,
    shelf: shelf::Worker,
    shelf_cfg: shelf::Config,
    autohide: autohide::AutoHide,
    /// The active window reaches under the island (checked a few times a second).
    yielding: bool,
    yield_checked: Instant,
    /// The island is wholly off the screen, and the window shows it so.
    gone: bool,
    /// The window that was active before the clipboard search took the
    /// keyboard: it gets it back when the island folds.
    return_to: Option<isize>,
    /// Notes: selecting with the mouse, the last click on the page (for
    /// double and triple clicks), the last click on a tab (a double click
    /// renames), and half of a character typed as two UTF-16 units.
    notes_drag: bool,
    notes_click: Option<(Instant, f32, f32, u32)>,
    notes_tab_click: Option<(u64, Instant)>,
    high_surrogate: Option<u32>,
    /// Dragging the Notes tab strip: where the drag began, the scroll then,
    /// and whether it has moved enough to be a drag (not a click).
    tab_drag: Option<(f32, f32, bool)>,
    /// The player's timeline or volume, held by the mouse.
    slider: Option<Action>,
}

/// The Shelf's connection, from the settings and the Credential Manager.
fn shelf_config(s: &settings::Settings) -> shelf::Config {
    shelf::Config {
        server: s.shelf_server.trim().trim_end_matches('/').to_string(),
        room: shelf::normalize_room(&s.shelf_room),
        key: secrets::get(secrets::SHELF).unwrap_or_default(),
        device_name: shelf::device_name(),
        device_id: s.shelf_device_id.clone(),
    }
}

/// What is installed right now (reads files and runs schtasks).
fn read_status() -> Status {
    let home = win::home_dir();
    Status {
        claude: install::is_installed(),
        status_line: install::status_line_installed(),
        agents: agents::Agent::ALL.iter().map(|a| a.installed(&home)).collect(),
        agy_ready: agy::ready(&home),
        autostart: autostart::enabled(),
        key_present: false,
        claude_code: false,
    }
}

/// The Chat tab's part of the status, for the provider chosen now.
fn chat_status(status: &mut Status, provider: &str) {
    status.key_present = chat::secret_of(provider).is_some_and(secrets::present);
    status.claude_code = chat::claude_code_exe().is_some();
}

/// Only one Whisker per user session: a second start exits.
fn single_instance() -> bool {
    let sid = win::current_user_sid().unwrap_or_default();
    let name: Vec<u16> = format!("Local\\Whisker-{sid}").encode_utf16().chain(Some(0)).collect();
    unsafe {
        let handle = CreateMutexW(None, true, PCWSTR(name.as_ptr()));
        let first = handle.is_ok() && GetLastError() != ERROR_ALREADY_EXISTS;
        // The mutex lives as long as the process.
        std::mem::forget(handle);
        first
    }
}

fn message_box(text: &str, title: &str, yes_no: bool) -> bool {
    let t: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    let c: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
    let style = MB_TOPMOST | MB_SETFOREGROUND | if yes_no { MB_YESNO | MB_ICONINFORMATION } else { MB_OK | MB_ICONWARNING };
    unsafe { MessageBoxW(None, PCWSTR(t.as_ptr()), PCWSTR(c.as_ptr()), style) == IDYES }
}

/// What an install offer is about: Claude Code's hooks, its status line (plan
/// usage), or another agent's hooks.
#[derive(Clone, Copy)]
pub enum Target {
    Claude,
    StatusLine,
    Agent(agents::Agent),
}

impl Target {
    fn installed(self) -> bool {
        match self {
            Target::Claude => install::is_installed(),
            Target::StatusLine => install::status_line_installed(),
            Target::Agent(a) => a.installed(&win::home_dir()),
        }
    }
}

/// Shows what installing (or removing) would change and writes it only after
/// a click on Yes — with a dated backup, and only if the files are unchanged.
pub fn offer(target: Target, install_them: bool) {
    let plan = match target {
        Target::Claude => config_file::preview(&install::hook_edits(install_them)),
        Target::StatusLine => config_file::preview(&install::status_line_edits(install_them)),
        Target::Agent(a) => agents::preview(a, install_them),
    };
    let plan = match plan {
        Ok(p) => p,
        Err(e) => {
            message_box(&e, "Whisker", false);
            return;
        }
    };
    if !plan.changes {
        message_box(&t("Nothing to change."), "Whisker", false);
        return;
    }
    let mut diff = plan.diff.clone();
    if diff.lines().count() > 40 {
        diff = diff.lines().take(40).collect::<Vec<_>>().join("\n") + "\n…";
    }
    let question = match (target, install_them) {
        (Target::Claude, true) => t("Install Whisker's hooks into Claude Code?"),
        (Target::Claude, false) => t("Remove Whisker's hooks from Claude Code?"),
        (Target::StatusLine, true) => t("Show plan usage: let Whisker read Claude Code's status line?"),
        (Target::StatusLine, false) => t("Give Claude Code's status line back?"),
        (Target::Agent(a), true) => t("Install Whisker's hooks into {name}?").replace("{name}", a.name()),
        (Target::Agent(a), false) => t("Remove Whisker's hooks from {name}?").replace("{name}", a.name()),
    };
    let text = format!("{question}\n\n{}\n\n{diff}", t("A dated backup is made first. Other hooks are left as they are."));
    if !message_box(&text, "Whisker", true) {
        return;
    }
    let result = match target {
        Target::Claude => config_file::apply(&install::hook_edits(install_them), &plan.fingerprint),
        Target::StatusLine => install::status_line_apply(install_them, &plan.fingerprint),
        Target::Agent(a) => agents::apply(a, install_them, &plan.fingerprint),
    };
    match result {
        Ok(backups) => {
            let what = match target {
                Target::Claude => "claude hooks",
                Target::StatusLine => "status line",
                Target::Agent(a) => a.id(),
            };
            let list: Vec<String> = backups.iter().map(|b| b.display().to_string()).collect();
            log::line(format!("{what} {} (backups: {})", if install_them { "installed" } else { "removed" }, list.join(", ")));
            if let (Target::Agent(a), true) = (target, install_them) {
                message_box(&t(a.note()), "Whisker", false);
            }
        }
        Err(e) => {
            message_box(&e, "Whisker", false);
        }
    }
}

/// Brings the session's terminal forward, or opens one in its folder.
fn open_session_window(session: Option<&str>, cwd: Option<&str>) {
    let folder = cwd.map(session_window::folder_name).unwrap_or_default();
    if let Some(owners) = session.and_then(session_window::lookup) {
        if owners.iter().any(|pid| win::focus_process_window(*pid, folder)) {
            return;
        }
    }
    let Some(cwd) = cwd.filter(|c| std::path::Path::new(c).is_dir()) else { return };
    let mut cmd = match win::windows_terminal() {
        Some(wt) => {
            let mut c = std::process::Command::new(wt);
            c.args(["-d", cwd]);
            c
        }
        None => {
            let mut c = std::process::Command::new("cmd");
            c.args(["/C", "start", "", "cmd", "/K", "cd", "/d", cwd]);
            c
        }
    };
    if let Err(e) = cmd.spawn() {
        log::line(format!("open terminal: {e}"));
    }
}

fn idle_secs() -> f32 {
    let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe {
        if GetLastInputInfo(&mut info).as_bool() {
            return GetTickCount().wrapping_sub(info.dwTime) as f32 / 1000.0;
        }
    }
    0.0
}

impl App {
    fn save_settings(&self) {
        if let Err(e) = settings::save(&self.st.settings) {
            log::line(format!("settings save: {e}"));
        }
    }

    fn run_effects(&mut self) {
        for e in std::mem::take(&mut self.st.effects) {
            match e {
                Effect::Ack(id) => pipe::acknowledge(&id),
                Effect::Decline(id) => pipe::decline(&id),
                Effect::Answer(id, d) => {
                    recap::record_decision(&id, d);
                    pipe::answer(&id, d);
                    sound::play(if d == "allow" { "approve" } else { "blip" });
                }
                Effect::AnswerQuestion(id, answers) => {
                    recap::record_decision(&id, "answer");
                    pipe::answer_question(&id, &answers);
                    sound::play("approve");
                }
                Effect::Sound(name) => sound::play(name),
                Effect::Emote(name) => self.island.emote(name),
            }
        }
    }

    fn handle_event(&mut self, ev: AppEvent, now: Instant) {
        match ev {
            AppEvent::Hook(payload) => self.st.handle_hook(&payload, now),
            AppEvent::ChatDone(epoch, result) => {
                let ok = result.is_ok();
                if let Err(e) = &result {
                    log::line(format!("chat: {e}"));
                }
                self.st.chat.finish(epoch, result);
                self.st.chat_scroll = 0.0;
                sound::play(if ok { "pop" } else { "error" });
                self.island.emote(if ok { "happy" } else { "sad" });
            }
            AppEvent::Shelf(e) => self.shelf_event(e, now),
            AppEvent::Media(info) => {
                if self.slider.is_some() {
                    self.st.music.touch();
                }
                if let Some(f) = self.st.music.set_media(info, self.st.settings.lyrics_in_notch) {
                    lyrics::fetch_async(f.0, f.1, f.2, f.3);
                }
            }
            AppEvent::Audio(levels) => self.st.music.levels = levels,
            AppEvent::Lyrics { key, result } => self.st.music.lyrics_fetched(key, result),
            AppEvent::Weather(result) => self.st.weather.finished(*result, now),
            AppEvent::ApprovalExpired(id) => self.st.approval_expired(&id, now),
            AppEvent::PipeError(e) => {
                if let Some(e) = e {
                    log::line(format!("pipe: {e}"));
                }
            }
        }
    }

    fn action(&mut self, a: Action, now: Instant) {
        // An open dropdown closes on any click but its own items.
        if !matches!(a, Action::NotesPick(_) | Action::NotesMenu(_)) {
            self.st.notes.menu = None;
        }
        let st = &mut self.st;
        match a {
            Action::OpenNotes => self.open_notes(now),
            Action::NotesNew | Action::NotesNewTab => {
                st.notes.commit_rename();
                st.notes.create(now);
                st.notes.search.clear();
                st.notes.focus = Focus::Editor;
                self.island.notes_follow = true;
                sound::play("blip");
                self.overlay.take_keyboard();
            }
            Action::NotesOpen(id) => {
                st.notes.commit_rename();
                st.notes.open(id);
                st.notes.focus = Focus::Editor;
                self.overlay.take_keyboard();
            }
            Action::NotesTab(id) => {
                let twice = self.notes_tab_click.is_some_and(|(t, at)| t == id && now.duration_since(at) < Duration::from_millis(450));
                self.notes_tab_click = Some((id, now));
                if twice && st.notes.active == Some(id) {
                    st.notes.start_rename(id);
                } else if st.notes.rename.as_ref().is_none_or(|(r, _)| *r != id) {
                    st.notes.commit_rename();
                    st.notes.open(id);
                    st.notes.focus = Focus::Editor;
                }
                self.overlay.take_keyboard();
            }
            Action::NotesCloseTab(id) => {
                st.notes.flush();
                st.notes.close_tab(id);
            }
            Action::NotesPin(id) => {
                st.notes.toggle_pin(id);
                sound::play("blip");
            }
            Action::NotesTrash(id) => {
                st.notes.trash(id);
                st.notes.status = Some((t("Moved to the trash."), false));
                sound::play("blip");
            }
            Action::NotesRestore(id) => {
                st.notes.restore(id);
                st.notes.status = Some((t("Note restored."), false));
                sound::play("blip");
            }
            Action::NotesDeleteForever(id) => {
                let n = &mut st.notes;
                if n.delete_armed.is_some_and(|(a, at)| a == id && now.duration_since(at) < Duration::from_secs(3)) {
                    n.delete_armed = None;
                    n.delete_forever(id);
                    n.status = Some((t("Note deleted forever."), false));
                    sound::play("blip");
                } else {
                    n.delete_armed = Some((id, now));
                }
            }
            Action::NotesToggleTrash => {
                st.notes.show_trash = !st.notes.show_trash;
                self.island.notes_list_scroll = 0.0;
            }
            Action::NotesFocusSearch => {
                st.notes.commit_rename();
                st.notes.focus = Focus::Search;
                self.overlay.take_keyboard();
            }
            // The caret was placed when the button went down.
            Action::NotesEditor | Action::NotesNoop | Action::NotesCloseMenu => {}
            Action::NotesCmd(cmd) => self.notes_cmd(cmd, now),
            Action::NotesMenu(m) => {
                st.notes.menu = if st.notes.menu == Some(m) { None } else { Some(m) };
            }
            Action::NotesPick(cmd) => self.notes_pick(cmd, now),
            Action::NotesMaximize => {
                let on = !st.notes.maximized;
                st.notes.set_maximized(on);
                self.island.notes_follow = true;
            }
            Action::Media(cmd) => {
                st.fsm.user_interacted(now);
                // Show the new state at once; the session confirms it a moment later.
                if cmd == media::Command::PlayPause {
                    st.music.media.playing = !st.music.media.playing;
                }
                media::command(cmd);
            }
            Action::PlayerShuffle => {
                st.fsm.user_interacted(now);
                if let Some(on) = st.music.media.shuffle {
                    st.music.media.shuffle = Some(!on);
                    st.music.touch();
                    media::command(media::Command::Shuffle(!on));
                }
            }
            Action::PlayerRepeat => {
                st.fsm.user_interacted(now);
                if let Some(r) = st.music.media.repeat {
                    st.music.media.repeat = Some(r.next());
                    st.music.touch();
                    media::command(media::Command::Repeat(r.next()));
                }
            }
            // Followed from the press on (see `slide`).
            Action::PlayerSeek | Action::PlayerVolume => {}
            Action::TogglePlayerLyrics => {
                st.fsm.user_interacted(now);
                st.settings.player_lyrics = !st.settings.player_lyrics;
                self.save_settings();
            }
            Action::Island => match st.mode {
                Mode::Hidden => {
                    st.pointer_entered(now);
                    st.click_island(now);
                }
                Mode::Compact => st.click_island(now),
                Mode::Expanded => st.fsm.user_interacted(now),
            },
            Action::Collapse | Action::Fold => st.collapse(now),
            Action::ToggleSound => {
                st.settings.sound_enabled = !st.settings.sound_enabled;
                sound::set_enabled(st.settings.sound_enabled);
                self.save_settings();
            }
            Action::SetView(v) => {
                sound::play("blip");
                st.set_view(v, now);
                st.fsm.pinned = st.is_pinned;
            }
            Action::OpenChat | Action::FocusChat => self.open_chat(now),
            Action::SendChat => self.send_chat(),
            Action::NewChat => {
                st.chat.reset();
                st.chat_input.clear();
                st.chat_scroll = 0.0;
                sound::play("blip");
            }
            Action::DetachFile => st.chat.file = None,
            Action::Focus(id) => {
                sound::play("blip");
                st.set_focus(&id);
                let pending_view = st.pending.as_ref().filter(|p| p.pill_id == id).map(Approval::view);
                if let Some(v) = pending_view {
                    st.set_view(v, now);
                } else {
                    st.set_view(View::Overview, now);
                    if st.settings.click_opens_window {
                        if let Some(t) = st.task(&id) {
                            open_session_window(t.session_id.as_deref(), t.session_cwd.as_deref());
                        }
                    }
                }
            }
            Action::Decide(true) => self.allow(now),
            Action::Decide(false) => st.decide(false, now),
            Action::AnswerInTerminal => {
                let target = st.pending.as_ref().and_then(|p| st.task(&p.pill_id)).map(|t| (t.session_id.clone(), t.session_cwd.clone()));
                st.answer_in_terminal(now);
                if let Some((s, c)) = target {
                    open_session_window(s.as_deref(), c.as_deref());
                }
            }
            Action::Pick(i) => st.pick_option(i, now),
            Action::ConfirmPicks => st.confirm_picks(now),
            Action::OpenTerminal => {
                if let Some(t) = st.focus_task() {
                    if t.id == "agent_claude-desktop" {
                        win::focus_app("claude.exe");
                    } else {
                        open_session_window(t.session_id.as_deref(), t.session_cwd.as_deref());
                    }
                }
                st.collapse(now);
            }
            Action::OpenTarget => {
                let Some(t) = st.focus_task() else { return };
                let url = match t.id.as_str() {
                    "integration_resend" => Some("https://resend.com/emails"),
                    "integration_vercel" => Some("https://vercel.com/dashboard"),
                    "integration_github" => Some("https://github.com/pulls"),
                    "integration_stripe" => Some("https://dashboard.stripe.com/payments"),
                    "integration_notion" => Some("https://notion.so"),
                    "integration_calcom" => Some("https://app.cal.com/bookings"),
                    "integration_gitlab" => Some("https://gitlab.com/dashboard/merge_requests"),
                    "integration_spotify" => Some("spotify:"),
                    "integration_whatsapp" => Some("whatsapp:"),
                    _ => None,
                };
                if let Some(url) = url {
                    win::open(url);
                } else {
                    open_session_window(t.session_id.as_deref(), t.session_cwd.as_deref());
                }
            }
            Action::OpenDiff(id) => {
                sound::play("blip");
                if let Some(f) = st.focus_id.clone() {
                    st.open_diff = Some((f, id));
                    st.diff_live = false;
                    self.island.diff_scroll = 0.0;
                    st.set_view(View::Diff, now);
                }
            }
            Action::CloseDiff => {
                st.open_diff = None;
                st.set_view(View::Overview, now);
            }
            Action::OpenSettings => self.open_settings(now),
            Action::Settings(a) => self.settings_action(a),
            Action::OpenShelf => {
                if st.view != View::Shelf {
                    sound::play("blip");
                }
                st.set_view(View::Shelf, now);
                // It stays open while files are dragged over from Explorer.
                st.fsm.pinned = true;
                st.shelf.unseen = false;
                self.shelf.sync();
            }
            Action::ShelfSend => {
                let title = t("Send to the Shelf");
                std::thread::spawn(move || {
                    let picked = filedialog::pick_files(&title);
                    if !picked.is_empty() {
                        events::send(AppEvent::Shelf(shelf::Event::Picked(picked)));
                    }
                });
            }
            Action::OpenClipboard => {
                if st.view != View::Clipboard {
                    sound::play("blip");
                    st.clips.status = None;
                    st.clips.selected = 0;
                }
                st.set_view(View::Clipboard, now);
                st.fsm.pinned = st.is_pinned;
            }
            Action::OpenWeather => {
                if st.view != View::Weather {
                    sound::play("blip");
                }
                st.set_view(View::Weather, now);
                st.fsm.pinned = st.is_pinned;
            }
            Action::WeatherRefresh => {
                sound::play("blip");
                st.weather.refresh(now);
            }
            Action::FocusClipSearch => self.clip_search(),
            Action::ClipCopy(id) => self.clip_copy(id, now),
            Action::ClipPin(id) => {
                st.clips.toggle_pin(id);
                sound::play("blip");
            }
            Action::ClipDelete(id) => {
                st.clips.delete(id);
                st.clips.status = None;
                sound::play("blip");
            }
            Action::ClipClear => {
                let c = &mut st.clips;
                if c.clear_armed.is_some_and(|t| t.elapsed() < Duration::from_secs(3)) {
                    c.clear_armed = None;
                    let n = c.clear();
                    let pinned = c.items.len();
                    let mut msg = t("Cleared {n} items.").replace("{n}", &n.to_string());
                    if pinned > 0 {
                        msg += &format!(" {}", t("Pinned ones stay."));
                    }
                    c.status = Some((msg, false));
                    sound::play("blip");
                } else {
                    c.clear_armed = Some(now);
                }
            }
            Action::ShelfOpen(id) => self.shelf_open(&id),
            Action::ShelfPasteInvite => self.shelf_paste_invite(),
            Action::ShelfCopyInvite => {
                st.shelf.status = Some(if clipboard::set_text(&self.shelf_cfg.invite()) {
                    (t("Invite copied. Paste it into the Shelf on the other PC."), false)
                } else {
                    (t("Could not copy the invite."), true)
                });
            }
        }
    }

    fn shelf_event(&mut self, e: shelf::Event, now: Instant) {
        let sh = &mut self.st.shelf;
        match e {
            shelf::Event::Synced(Ok(snap)) => {
                sh.offline = None;
                let mut seen = self.st.settings.shelf_seen_ms;
                let arrived = sh.apply(snap, &self.shelf_cfg, &mut seen);
                if seen != self.st.settings.shelf_seen_ms {
                    self.st.settings.shelf_seen_ms = seen;
                    self.save_settings();
                }
                if !arrived.is_empty() {
                    self.shelf_incoming(&arrived, now);
                }
            }
            shelf::Event::Synced(Err(e)) => {
                if sh.offline.is_none() {
                    log::line(format!("shelf: {e}"));
                }
                sh.offline = Some(e);
            }
            shelf::Event::Progress(name, done, total, up) => sh.transfer = Some((name, done, total, up)),
            shelf::Event::Uploaded(path, result) => {
                sh.transfer = None;
                match result {
                    Ok(f) => {
                        log::line(format!("shelf: sent {} ({})", f.name, files::human_size(f.size_bytes)));
                        sh.status = Some((t("Sent: {name}. The others in the room are told.").replace("{name}", &f.name), false));
                        sh.sent(&f, path);
                        sound::play("approve");
                        self.island.emote("happy");
                    }
                    Err(e) => {
                        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                        log::line(format!("shelf: sending {name}: {e}"));
                        sh.status = Some((format!("{} {name}: {}", t("Could not send"), t(&e)), true));
                        sound::play("error");
                    }
                }
            }
            shelf::Event::Downloaded { id, name, result, open } => {
                sh.fetching.remove(&id);
                sh.transfer = None;
                match result {
                    Ok(p) => {
                        sh.status = Some((t("Saved to Downloads\\Whisker: {name}").replace("{name}", &name), false));
                        if open {
                            win::open(&p.to_string_lossy());
                        }
                        sh.local.insert(id, p);
                    }
                    Err(e) => {
                        log::line(format!("shelf: downloading {name}: {e}"));
                        sh.status = Some((format!("{} {name}: {}", t("Could not download"), t(&e)), true));
                        sound::play("error");
                    }
                }
            }
            shelf::Event::Picked(paths) => self.shelf_send(paths),
        }
    }

    /// Files came in from another PC: the island opens on the Shelf to say so,
    /// unless a card or the chat is using it (then a dot on the Shelf tab).
    fn shelf_incoming(&mut self, arrived: &[shelf::RemoteFile], now: Instant) {
        let f = &arrived[0];
        for a in arrived {
            log::line(format!("shelf: {} sent {}", a.sender, a.name));
        }
        let text = if arrived.len() == 1 {
            t("{who} sent you {name}").replace("{who}", &f.sender).replace("{name}", &f.name)
        } else {
            t("{n} files came in, the newest from {who}").replace("{n}", &arrived.len().to_string()).replace("{who}", &f.sender)
        };
        self.st.shelf.status = Some((text, false));
        sound::play("pop");
        self.island.emote("surprised");
        let busy = self.st.pending.is_some() || self.st.showing(View::Chat);
        if busy || self.st.paused {
            self.st.shelf.unseen = true;
        } else if !self.st.showing(View::Shelf) {
            self.st.shelf.scroll = 0.0;
            self.st.alert(View::Shelf, now);
        }
    }

    /// Sends files to the room (from a drop or the Open dialog).
    fn shelf_send(&mut self, paths: Vec<std::path::PathBuf>) {
        let sh = &mut self.st.shelf;
        if !sh.ready {
            sh.status = Some((t("Connect the Shelf first: paste an invite."), true));
            return;
        }
        let paths: Vec<_> = paths.into_iter().filter(|p| p.is_file()).collect();
        let Some(first) = paths.first() else {
            sh.status = Some((t("Folders can't be sent yet."), true));
            return;
        };
        let name = first.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let size = std::fs::metadata(first).map(|m| m.len()).unwrap_or(0);
        sh.transfer = Some((name, 0, size, true));
        sh.status = None;
        sound::play("send");
        self.shelf.upload(paths);
    }

    /// A click on a file: open the copy here, or fetch it first.
    fn shelf_open(&mut self, id: &str) {
        let sh = &mut self.st.shelf;
        if sh.incoming.as_deref() == Some(id) {
            sh.incoming = None;
        }
        if let Some(p) = sh.local.get(id).filter(|p| p.exists()) {
            win::open(&p.to_string_lossy());
            return;
        }
        if sh.fetching.contains(id) {
            return;
        }
        let Some(f) = sh.files.iter().find(|f| f.id == id).cloned() else { return };
        sh.fetching.insert(f.id.clone());
        sh.transfer = Some((f.name.clone(), 0, f.size_bytes, false));
        sh.status = None;
        sound::play("blip");
        self.shelf.download(f, true);
    }

    /// Joins the room of an invite copied from another PC.
    fn shelf_paste_invite(&mut self) {
        let Some((server, room, key)) = clipboard::text().and_then(|t| shelf::parse_invite(&t)) else {
            self.st.shelf.status = Some((t("The clipboard holds no Shelf invite (whisker-share://…)."), true));
            return;
        };
        if let Err(e) = secrets::set(secrets::SHELF, &key) {
            self.st.shelf.status = Some((e, true));
            return;
        }
        self.st.settings.shelf_server = server;
        self.st.settings.shelf_room = room;
        // Files already in the new room are not news.
        self.st.settings.shelf_seen_ms = 0;
        self.save_settings();
        self.shelf_cfg = shelf_config(&self.st.settings);
        self.st.shelf = shelf::Shelf::default();
        self.st.shelf.ready = self.shelf_cfg.ready();
        self.st.shelf.room = self.shelf_cfg.room.clone();
        self.st.shelf.status = Some((t("Connected to room {room}.").replace("{room}", &self.shelf_cfg.room), false));
        self.shelf.configure(self.shelf_cfg.clone());
        self.shelf.sync();
        sound::play("approve");
    }

    fn show_menu(&mut self) {
        let Some(tray) = &self.tray else { return };
        let s = &self.st.settings;
        let hooks = install::is_installed();
        let lang = if i18n::language() == i18n::Lang::Id { "Language: Bahasa Indonesia" } else { "Language: English" };
        let home = win::home_dir();
        let mut items = vec![
            (tray::ID_SHOW, t("Show Whisker"), None),
            (tray::ID_SETTINGS, t("Settings…"), None),
            (tray::ID_PAUSE, t("Pause"), Some(self.st.paused)),
            (tray::ID_MUTE, t("Mute"), Some(!s.sound_enabled)),
            (0, String::new(), None),
            (tray::ID_OPEN_ON_HOVER, t("Open on hover"), Some(s.open_on_hover)),
            (tray::ID_CLOCK, t("Show the clock"), Some(s.show_clock)),
            (tray::ID_LANGUAGE, lang.to_string(), None),
            (0, String::new(), None),
            (tray::ID_HOOKS, if hooks { t("Remove Claude Code hooks…") } else { t("Install Claude Code hooks…") }, Some(hooks)),
            (tray::ID_STATUS_LINE, t("Plan usage (Claude Code status line)…"), Some(install::status_line_installed())),
            (tray::SUBMENU, t("Other agents"), None),
        ];
        for (i, a) in agents::Agent::ALL.iter().enumerate() {
            items.push((tray::ID_AGENT_BASE + i as u32, a.name().to_string(), Some(a.installed(&home))));
        }
        items.extend([
            (tray::SUBMENU_END, String::new(), None),
            (tray::ID_SETTINGS_FILE, t("Open the settings file"), None),
            (tray::ID_LOG, t("Open the log"), None),
            (0, String::new(), None),
            (tray::ID_QUIT, t("Quit Whisker"), None),
        ]);
        let chosen = tray.menu(&items);
        self.menu_command(chosen);
    }

    fn menu_command(&mut self, id: u32) {
        let now = Instant::now();
        match id {
            tray::ID_SHOW => {
                self.st.paused = false;
                let v = self.st.default_view();
                self.st.alert(v, now);
            }
            tray::ID_PAUSE => {
                self.st.paused = !self.st.paused;
                if self.st.paused {
                    self.st.fsm.force_hidden();
                    self.st.apply_transitions(now);
                }
            }
            tray::ID_SETTINGS => self.open_settings(Instant::now()),
            tray::ID_MUTE => self.action(Action::ToggleSound, now),
            tray::ID_OPEN_ON_HOVER => {
                self.st.settings.open_on_hover = !self.st.settings.open_on_hover;
                self.st.fsm.open_on_hover = self.st.settings.open_on_hover;
                self.save_settings();
            }
            tray::ID_CLOCK => {
                self.st.settings.show_clock = !self.st.settings.show_clock;
                self.save_settings();
            }
            tray::ID_LANGUAGE => {
                let next = if i18n::language() == i18n::Lang::Id { "en" } else { "id" };
                self.st.settings.language = next.into();
                i18n::set_language(next);
                self.save_settings();
            }
            tray::ID_HOOKS => offer(Target::Claude, !Target::Claude.installed()),
            tray::ID_STATUS_LINE => offer(Target::StatusLine, !Target::StatusLine.installed()),
            id if (tray::ID_AGENT_BASE..tray::ID_AGENT_BASE + agents::Agent::ALL.len() as u32).contains(&id) => {
                let a = Target::Agent(agents::Agent::ALL[(id - tray::ID_AGENT_BASE) as usize]);
                offer(a, !a.installed());
            }
            tray::ID_SETTINGS_FILE => {
                self.save_settings();
                win::open(&settings::path().to_string_lossy());
            }
            tray::ID_LOG => win::open(&win::local_dir().join("whisker.log").to_string_lossy()),
            tray::ID_QUIT => self.quit = true,
            _ => {}
        }
    }

    fn hotkey(&mut self, id: i32, now: Instant) {
        match id {
            HK_TOGGLE => {
                if self.st.mode == Mode::Expanded {
                    self.st.collapse(now);
                } else {
                    self.st.paused = false;
                    let v = self.st.default_view();
                    self.st.alert(v, now);
                    self.overlay.take_keyboard();
                }
            }
            HK_ALERT => {
                if let Some(p) = self.st.pending.clone() {
                    self.st.set_focus(&p.pill_id);
                    self.st.alert(p.view(), now);
                    self.overlay.take_keyboard();
                }
            }
            HK_TERMINAL => {
                if let Some(t) = self.st.focus_task() {
                    open_session_window(t.session_id.as_deref(), t.session_cwd.as_deref());
                }
            }
            HK_NEXT | HK_PREV => {
                let n = self.st.tasks.len();
                if n == 0 {
                    return;
                }
                let i = self.st.tasks.iter().position(|t| Some(&t.id) == self.st.focus_id.as_ref()).unwrap_or(0);
                let j = if id == HK_NEXT { (i + 1) % n } else { (i + n - 1) % n };
                let next = self.st.tasks[j].id.clone();
                self.action(Action::Focus(next), now);
                if self.st.mode != Mode::Expanded {
                    self.st.alert(View::Overview, now);
                }
            }
            HK_MUTE => self.action(Action::ToggleSound, now),
            HK_CLIPBOARD => {
                if self.st.showing(View::Clipboard) {
                    self.st.collapse(now);
                } else {
                    self.st.paused = false;
                    self.st.clips.status = None;
                    self.st.clips.selected = 0;
                    self.st.set_view(View::Clipboard, now);
                    self.clip_search();
                }
            }
            HK_CHAT => {
                if self.st.showing(View::Chat) {
                    self.st.collapse(now);
                } else {
                    self.open_chat(now);
                }
            }
            _ => {}
        }
    }

    /// Allow, by a click or Y, once the card has shown the request whole.
    fn allow(&mut self, now: Instant) {
        if self.st.pending.as_ref().is_some_and(|p| self.island.may_allow(p)) {
            self.st.decide(true, now);
        }
    }

    /// Keys while the island has the keyboard: Y / N on a card, 1–9 for options, Esc.
    fn key(&mut self, vk: u32, now: Instant) {
        if self.st.showing(View::Notes) && self.notes_key(vk, now) {
            return;
        }
        // A Settings field has the keyboard: Esc only lets go of it.
        if self.st.showing(View::Settings) && self.island.settings.focus.is_some() {
            if vk == VK_ESCAPE.0 as u32 {
                self.island.settings.focus = None;
            } else if let Some((_, f)) = self.island.settings.field_mut() {
                f.key(vk);
            }
            return;
        }
        if vk == VK_ESCAPE.0 as u32 {
            if self.st.view == View::Diff {
                self.action(Action::CloseDiff, now);
            } else {
                self.st.collapse(now);
            }
            return;
        }
        if self.st.mode != Mode::Expanded {
            return;
        }
        if self.st.view == View::Chat {
            self.st.chat_input.key(vk);
            return;
        }
        if self.st.view == View::Clipboard {
            match vk {
                0x26 | 0x28 => {
                    self.st.clips.step(if vk == 0x26 { -1 } else { 1 });
                    // Keep the picked row in sight.
                    let c = &mut self.st.clips;
                    let top = c.selected as f32 * CLIP_ROW_H;
                    c.scroll = c.scroll.clamp((top + CLIP_ROW_H - CLIP_LIST_H).max(0.0), top);
                }
                _ => {
                    if self.st.clips.query.key(vk) == Edit::Changed {
                        self.st.clips.selected = 0;
                    }
                }
            }
            return;
        }
        match (self.st.view, vk) {
            (View::Approval, 0x59) => self.allow(now),
            (View::Approval, 0x4E) => self.st.decide(false, now),
            (View::Question, k @ 0x31..=0x39) => self.st.pick_option((k - 0x31) as usize, now),
            (View::Question, 0x0D) => self.st.confirm_picks(now),
            _ => {}
        }
    }

    /// The player's timeline or volume follows the pointer while it is held;
    /// the song jumps once it is let go.
    fn slide(&mut self, x: f32, down: bool, now: Instant) {
        let Some(slider) = self.slider.clone() else { return };
        self.st.fsm.user_interacted(now);
        let music = &mut self.st.music;
        let at = self.island.slider_at(&slider, x);
        if slider == Action::PlayerVolume {
            let percent = (at * 100.0).round();
            if music.media.volume.is_some_and(|v| (v * 100.0).round() != percent) {
                music.media.volume = Some(percent / 100.0);
                music.touch();
                media::command(media::Command::Volume(percent as u8));
            }
        } else if down {
            music.scrub = Some(music.media.duration_secs * at as f64);
        } else if let Some(to) = music.scrub.take() {
            music.media.position_secs = to;
            music.touch();
            media::command(media::Command::Seek((to * 1000.0) as u32));
        }
        if !down {
            self.slider = None;
        }
    }

    fn input(&mut self, i: Input, now: Instant) {
        match i {
            Input::Move(x, y) => {
                self.island.mouse = Some((x, y));
                if let Some((x0, s0, moved)) = self.tab_drag.as_mut() {
                    if !held(0x01) {
                        self.tab_drag = None;
                        self.island.notes_hold_tabs(false);
                    } else {
                        let dx = x - *x0;
                        if dx.abs() > 4.0 {
                            *moved = true;
                        }
                        if *moved {
                            self.island.notes_tab_scroll = (*s0 - dx).max(0.0);
                        }
                    }
                }
                if self.notes_drag {
                    if held(0x01) {
                        let pos = self.island.notes_pos_at(x, y);
                        if let (Some(pos), Some((paras, ed))) = (pos, self.st.notes.view()) {
                            ed.move_to(paras, pos, true);
                            self.island.notes_follow = true;
                        }
                    } else {
                        self.notes_drag = false;
                    }
                }
                if !self.st.pointer_inside && self.island.contains(x, y) {
                    self.st.pointer_entered(now);
                }
            }
            Input::Down(x, y) => {
                self.pressed = self.island.hit(x, y);
                if matches!(self.pressed, Some(Action::PlayerSeek | Action::PlayerVolume)) {
                    self.slider = self.pressed.clone();
                    self.slide(x, true, now);
                }
                let on_tabs = self.st.showing(View::Notes) && self.st.notes.menu.is_none();
                if on_tabs && self.island.over_notes_tabs(x, y) {
                    self.tab_drag = Some((x, self.island.notes_tab_scroll, false));
                    self.island.notes_hold_tabs(true);
                }
                if self.pressed == Some(Action::NotesEditor) && self.st.notes.menu.is_none() {
                    self.notes_press(x, y, now);
                }
            }
            Input::Up(x, y) if self.tab_drag.is_some() => {
                // Let go: a flick glides on (a click has no speed).
                self.island.notes_hold_tabs(false);
                // A drag scrolled the tabs; a click (no drag) still picks one.
                if let Some((_, _, false)) = self.tab_drag.take() {
                    let hit = self.island.hit(x, y);
                    if let Some(a) = self.pressed.take().filter(|p| Some(p) == hit.as_ref()) {
                        self.action(a, now);
                    }
                }
                self.pressed = None;
            }
            Input::Up(_, _) if self.notes_drag => {
                self.notes_drag = false;
                self.pressed = None;
            }
            Input::Up(x, y) => {
                let hit = self.island.hit(x, y);
                if let Some(a) = self.pressed.take().filter(|p| Some(p) == hit.as_ref()) {
                    self.action(a, now);
                }
            }
            Input::Right(x, y) => {
                if self.island.contains(x, y) {
                    self.island.emote("surprised");
                    self.show_menu();
                }
            }
            Input::Wheel(d) => {
                if self.st.view == View::Diff {
                    self.island.diff_scroll -= d * 3.0;
                } else if self.st.view == View::Shelf {
                    self.st.shelf.scroll = (self.st.shelf.scroll - d * 36.0).max(0.0);
                } else if self.st.view == View::Chat {
                    self.st.chat_scroll = (self.st.chat_scroll + d * 40.0).max(0.0);
                } else if self.st.view == View::Notes {
                    self.island.notes_wheel(d);
                } else if self.st.view == View::Settings {
                    self.island.settings.wheel(d);
                } else if self.st.view == View::Clipboard {
                    let n = self.st.clips.visible().len() as f32;
                    let max = (n * CLIP_ROW_H - CLIP_LIST_H).max(0.0);
                    self.st.clips.scroll = (self.st.clips.scroll - d * CLIP_ROW_H).clamp(0.0, max);
                }
            }
            Input::Hotkey(id) => self.hotkey(id, now),
            Input::Key(vk) => self.key(vk, now),
            Input::Char(ch) if self.st.showing(View::Clipboard) => {
                let c = &mut self.st.clips;
                match c.query.char(ch) {
                    Edit::Submit => {
                        if let Some(id) = c.selected_id() {
                            self.clip_copy(id, now);
                        }
                    }
                    Edit::Paste => {
                        if let Some(text) = clipboard::text() {
                            c.query.insert(&text);
                            c.selected = 0;
                            c.scroll = 0.0;
                        }
                    }
                    Edit::Changed => {
                        c.selected = 0;
                        c.scroll = 0.0;
                    }
                    Edit::None => {}
                }
            }
            Input::Char(ch) if self.st.showing(View::Notes) => self.notes_char(ch, now),
            Input::Char(ch) if self.st.showing(View::Settings) => self.settings_char(ch),
            Input::Char(ch) => {
                if self.st.showing(View::Chat) {
                    match self.st.chat_input.char(ch) {
                        Edit::Submit => self.send_chat(),
                        Edit::Paste => {
                            if let Some(text) = clipboard::text() {
                                self.st.chat_input.insert(&text);
                            }
                        }
                        _ => {}
                    }
                }
            }
            Input::Drop(paths) => self.dropped(paths, now),
            Input::ClipboardChanged => self.clipboard_changed(),
            Input::DisplayChanged => {
                if self.overlay.refit() {
                    SCALE.with(|s| s.set(self.overlay.scale));
                    self.rebuild_canvas();
                }
            }
            Input::Tray(msg) => match msg {
                // WM_LBUTTONUP: show the island; WM_RBUTTONUP: the menu.
                0x0202 => self.menu_command(tray::ID_SHOW),
                0x0205 => self.show_menu(),
                _ => {}
            },
        }
    }

    /// The clipboard search takes the keyboard; the window that had it gets
    /// it back when the island folds.
    fn clip_search(&mut self) {
        if !self.st.clips.typing {
            let fg = win::foreground();
            if fg != self.overlay.hwnd.0 as isize {
                self.return_to = Some(fg);
            }
        }
        self.st.clips.typing = true;
        self.st.fsm.pinned = true;
        self.overlay.take_keyboard();
    }

    /// Puts an item back on the clipboard. From the search (keyboard), the
    /// island then folds so Ctrl+V lands in the window the user came from.
    fn clip_copy(&mut self, id: u64, now: Instant) {
        let Some(content) = self.st.clips.content(id) else {
            self.st.clips.status = Some((t("That picture's file is gone."), true));
            return;
        };
        let ok = match &content {
            clipboard::Content::Text(text) => clipboard::set_text(text),
            clipboard::Content::Image { w, h, rgba } => clipboard::set_image(*w, *h, rgba),
            clipboard::Content::Files(paths) => clipboard::set_files(paths),
        };
        let c = &mut self.st.clips;
        if !ok {
            c.status = Some((t("Could not reach the clipboard. Try again."), true));
            sound::play("error");
            return;
        }
        // This change is Whisker's own, not a new copy.
        c.own_seq = Some(clipboard::sequence());
        c.flash = Some((id, now));
        c.status = Some((t("Copied. Paste it with Ctrl+V."), false));
        sound::play("pop");
        self.island.emote("happy");
        if c.typing {
            self.st.collapse(now);
        }
    }

    /// The clipboard changed: keep what was copied (unless Whisker put it there).
    fn clipboard_changed(&mut self) {
        let seq = clipboard::sequence();
        if !self.st.settings.clipboard_history || self.st.clips.own_seq == Some(seq) {
            return;
        }
        let Some(content) = clipboard::read() else { return };
        let app = clipboard::source_app().unwrap_or_default();
        let max = self.st.settings.clipboard_max.max(1);
        self.st.clips.add(content, app, clips::now_ms(), max);
        self.st.clips.status = None;
    }

    /// Opens Notes (on the note last open, else the newest) and gives it the keyboard.
    fn open_notes(&mut self, now: Instant) {
        if self.st.view != View::Notes {
            sound::play("blip");
        }
        self.st.set_view(View::Notes, now);
        self.st.fsm.pinned = true;
        let n = &mut self.st.notes;
        if n.active.is_none() && !n.show_trash {
            if let Some(id) = n.listed().first().map(|d| d.id) {
                n.open(id);
            }
        }
        if n.active.is_some() {
            n.focus = Focus::Editor;
            self.island.notes_follow = true;
        }
        self.overlay.take_keyboard();
    }

    /// The button went down on the page: the caret goes there (a double
    /// click picks the word, a triple click the paragraph; Shift extends).
    fn notes_press(&mut self, x: f32, y: f32, now: Instant) {
        self.st.notes.commit_rename();
        self.st.notes.focus = Focus::Editor;
        self.overlay.take_keyboard();
        let count = match self.notes_click {
            Some((at, px, py, n)) if now.duration_since(at) < Duration::from_millis(450) && (px - x).abs() < 5.0 && (py - y).abs() < 5.0 => n % 3 + 1,
            _ => 1,
        };
        self.notes_click = Some((now, x, y, count));
        let Some(pos) = self.island.notes_pos_at(x, y) else { return };
        let shift = held(0x10);
        let Some((paras, ed)) = self.st.notes.view() else { return };
        ed.goal_x = None;
        match count {
            1 => {
                ed.move_to(paras, pos, shift);
                self.notes_drag = true;
            }
            2 => ed.select_word(paras, pos),
            _ => ed.select_para(paras, pos.p),
        }
        self.island.notes_follow = true;
    }

    /// A toolbar button (or its shortcut).
    fn notes_cmd(&mut self, cmd: NoteCmd, now: Instant) {
        let n = &mut self.st.notes;
        n.focus = Focus::Editor;
        let Some((paras, ed)) = n.edit(now) else { return };
        match cmd {
            NoteCmd::Undo => {
                ed.undo(paras);
            }
            NoteCmd::Redo => {
                ed.redo(paras);
            }
            NoteCmd::Attr(a) => ed.toggle(paras, a, now),
            NoteCmd::Block(b) => ed.set_block(paras, b, now),
            NoteCmd::Align(a) => ed.set_align(paras, a, now),
        }
        self.island.notes_follow = true;
        self.overlay.take_keyboard();
    }

    /// An item in a toolbar dropdown.
    fn notes_pick(&mut self, cmd: MenuCmd, now: Instant) {
        let n = &mut self.st.notes;
        n.menu = None;
        let Some(id) = n.active else { return };
        match cmd {
            MenuCmd::Rename => n.start_rename(id),
            MenuCmd::Pin => n.toggle_pin(id),
            MenuCmd::Trash => {
                n.trash(id);
                n.status = Some((t("Moved to the trash."), false));
            }
            MenuCmd::CopyText => {
                let text = n.doc(id).map(|d| d.plain_text()).unwrap_or_default();
                n.status = Some(if clipboard::set_text(&text) { (t("Copied as plain text."), false) } else { (t("Could not reach the clipboard. Try again."), true) });
            }
            _ => {
                n.focus = Focus::Editor;
                let Some((paras, ed)) = n.edit(now) else { return };
                match cmd {
                    MenuCmd::Block(b) => ed.set_block(paras, b, now),
                    MenuCmd::Font(f) => ed.set_font(paras, f, now),
                    MenuCmd::Size(s) => ed.set_size(paras, s, now),
                    MenuCmd::Color(c) => ed.set_color(paras, c, now),
                    _ => {}
                }
            }
        }
        self.overlay.take_keyboard();
    }

    /// A key in the Notes view. False: not Notes' (Esc on the page folds the island).
    fn notes_key(&mut self, vk: u32, now: Instant) -> bool {
        let (ctrl, shift, alt) = (held(0x11), held(0x10), held(0x12));
        let n = &mut self.st.notes;
        if vk == VK_ESCAPE.0 as u32 {
            if n.menu.take().is_some() {
                return true;
            }
            if n.rename.is_some() {
                n.cancel_rename();
                return true;
            }
            if n.focus == Focus::Search {
                n.focus = if n.active.is_some() { Focus::Editor } else { Focus::None };
                return true;
            }
            return false;
        }
        // Shift, Ctrl and Alt alone do nothing (and keep a dropdown open).
        if matches!(vk, 0x10..=0x12) {
            return true;
        }
        n.menu = None;
        n.status = None;
        match n.focus {
            Focus::Rename => {
                if let Some((_, f)) = n.rename.as_mut() {
                    f.key(vk);
                }
                return true;
            }
            Focus::Search => {
                if vk == 0x28 {
                    n.focus = Focus::Editor;
                } else if n.search.key(vk) == Edit::Changed {
                    self.island.notes_list_scroll = 0.0;
                }
                return true;
            }
            _ => {}
        }
        // Shortcuts that work without an open note.
        if ctrl && !alt {
            match vk {
                0x4E => {
                    self.action(Action::NotesNew, now);
                    return true;
                }
                0x46 => {
                    self.action(Action::NotesFocusSearch, now);
                    return true;
                }
                0x57 => {
                    if let Some(id) = n.active {
                        n.flush();
                        n.close_tab(id);
                    }
                    return true;
                }
                0x09 => {
                    n.cycle_tab(if shift { -1 } else { 1 });
                    return true;
                }
                _ => {}
            }
        }
        if n.active.is_none() {
            return true;
        }
        n.focus = Focus::Editor;
        self.island.notes_follow = true;
        if ctrl && !alt {
            let cmd = match (vk, shift) {
                (0x42, _) => Some(NoteCmd::Attr(notes::Attr::Bold)),
                (0x49, _) => Some(NoteCmd::Attr(notes::Attr::Italic)),
                (0x55, _) => Some(NoteCmd::Attr(notes::Attr::Underline)),
                (0x58, true) | (0x35, true) => Some(NoteCmd::Attr(notes::Attr::Strike)),
                (0x5A, false) => Some(NoteCmd::Undo),
                (0x59, _) | (0x5A, true) => Some(NoteCmd::Redo),
                (0x30, _) => Some(NoteCmd::Block(notes::Block::Normal)),
                (0x31, false) => Some(NoteCmd::Block(notes::Block::H1)),
                (0x32, false) => Some(NoteCmd::Block(notes::Block::H2)),
                (0x33, false) => Some(NoteCmd::Block(notes::Block::H3)),
                (0x37, true) => Some(NoteCmd::Block(notes::Block::Number)),
                (0x38, true) => Some(NoteCmd::Block(notes::Block::Bullet)),
                (0x4C, _) => Some(NoteCmd::Align(notes::Align::Left)),
                (0x45, _) => Some(NoteCmd::Align(notes::Align::Center)),
                (0x52, _) => Some(NoteCmd::Align(notes::Align::Right)),
                _ => None,
            };
            if let Some(cmd) = cmd {
                self.notes_cmd(cmd, now);
                return true;
            }
            match vk {
                // Ctrl+A, C, X, V.
                0x41 => {
                    if let Some((paras, ed)) = n.view() {
                        ed.select_all(paras);
                    }
                    return true;
                }
                0x43 | 0x58 => {
                    let text = n.view().map(|(p, e)| if e.has_sel() { e.selected_text(p) } else { String::new() }).unwrap_or_default();
                    if !text.is_empty() && clipboard::set_text(&text) && vk == 0x58 {
                        if let Some((paras, ed)) = n.edit(now) {
                            ed.delete_selection(paras, now);
                        }
                    }
                    return true;
                }
                0x56 => {
                    if let Some(text) = clipboard::text() {
                        if let Some((paras, ed)) = n.edit(now) {
                            ed.insert(paras, &text, now);
                        }
                    }
                    return true;
                }
                _ => {}
            }
        }
        match vk {
            // ← → (Ctrl: by word), ↑ ↓, Home / End (Ctrl: the note's ends), Page Up / Down.
            0x25 | 0x27 => {
                let Some((paras, ed)) = n.view() else { return true };
                if vk == 0x25 {
                    ed.left(paras, ctrl, shift);
                } else {
                    ed.right(paras, ctrl, shift);
                }
            }
            0x26 | 0x28 | 0x21 | 0x22 => {
                let dir = if vk == 0x26 || vk == 0x21 { -1 } else { 1 };
                let steps = if vk == 0x21 || vk == 0x22 { self.island.notes_page_lines() } else { 1 };
                let Some((paras, ed)) = self.st.notes.view() else { return true };
                let (mut pos, mut goal) = (ed.caret, ed.goal_x);
                for _ in 0..steps {
                    match self.island.notes_vertical(pos, dir, goal) {
                        Some((p, g)) => {
                            pos = p;
                            goal = Some(g);
                        }
                        None => break,
                    }
                }
                ed.move_to(paras, pos, shift);
                ed.goal_x = goal;
            }
            0x24 | 0x23 => {
                let end = vk == 0x23;
                let Some((paras, ed)) = self.st.notes.view() else { return true };
                let to = if ctrl {
                    if end {
                        Some(notes::Pos::new(paras.len() - 1, paras[paras.len() - 1].len()))
                    } else {
                        Some(notes::Pos::new(0, 0))
                    }
                } else {
                    self.island.notes_line_edge(ed.caret, end)
                };
                if let Some(to) = to {
                    ed.goal_x = None;
                    ed.move_to(paras, to, shift);
                }
            }
            0x08 => {
                if let Some((paras, ed)) = n.edit(now) {
                    ed.backspace(paras, ctrl, now);
                }
            }
            0x2E => {
                if let Some((paras, ed)) = n.edit(now) {
                    ed.delete(paras, ctrl, now);
                }
            }
            0x0D => {
                if let Some((paras, ed)) = n.edit(now) {
                    ed.enter(paras, now);
                }
            }
            0x09 if !ctrl => {
                if let Some((paras, ed)) = n.edit(now) {
                    ed.insert(paras, "    ", now);
                }
            }
            _ => {}
        }
        true
    }

    /// A typed character in the Notes view.
    fn notes_char(&mut self, ch: u32, now: Instant) {
        let n = &mut self.st.notes;
        // Characters past U+FFFF (emoji) come as two halves.
        let ch = match ch {
            0xD800..=0xDBFF => {
                self.high_surrogate = Some(ch);
                return;
            }
            0xDC00..=0xDFFF => match self.high_surrogate.take() {
                Some(hi) => 0x10000 + ((hi - 0xD800) << 10) + (ch - 0xDC00),
                None => return,
            },
            c => c,
        };
        match n.focus {
            Focus::Rename => {
                let Some((_, f)) = n.rename.as_mut() else { return };
                match f.char(ch) {
                    Edit::Submit => n.commit_rename(),
                    Edit::Paste => {
                        if let Some(text) = clipboard::text() {
                            f.insert(&text);
                        }
                    }
                    _ => {}
                }
            }
            Focus::Search => match n.search.char(ch) {
                Edit::Submit => {
                    if let Some(id) = n.listed().first().filter(|_| !n.show_trash).map(|d| d.id) {
                        n.open(id);
                        n.focus = Focus::Editor;
                    }
                }
                Edit::Paste => {
                    if let Some(text) = clipboard::text() {
                        n.search.insert(&text);
                    }
                }
                Edit::Changed => self.island.notes_list_scroll = 0.0,
                Edit::None => {}
            },
            _ => {
                // Control keys come as WM_KEYDOWN (see notes_key); Ctrl+letter too.
                if ch < 0x20 || ch == 0x7F || (held(0x11) && !held(0x12)) {
                    return;
                }
                let Some(c) = char::from_u32(ch) else { return };
                n.focus = Focus::Editor;
                if let Some((paras, ed)) = n.edit(now) {
                    ed.insert(paras, &c.to_string(), now);
                    ed.goal_x = None;
                }
                self.island.notes_follow = true;
            }
        }
    }

    /// Opens the chat and gives its field the keyboard. It stays open until closed.
    fn open_chat(&mut self, now: Instant) {
        if self.st.view != View::Chat {
            sound::play("open");
        }
        self.st.set_view(View::Chat, now);
        self.st.fsm.pinned = true;
        self.overlay.take_keyboard();
    }

    /// Sends what is in the chat field; the answer comes back as ChatDone.
    fn send_chat(&mut self) {
        let text = self.st.chat_input.text.clone();
        let Some(turn) = self.st.chat.begin(&self.st.settings, &text) else { return };
        self.st.chat_input.clear();
        self.st.chat_scroll = 0.0;
        sound::play("send");
        std::thread::spawn(move || {
            let epoch = turn.epoch;
            events::send(AppEvent::ChatDone(epoch, chat::run_turn(turn)));
        });
    }

    /// A file dropped on the island: copied to the inbox, then asked about.
    fn dropped(&mut self, paths: Vec<std::path::PathBuf>, now: Instant) {
        // On the open Shelf, a drop is sent to the room.
        if self.st.showing(View::Shelf) {
            self.shelf_send(paths);
            return;
        }
        let Some(path) = paths.into_iter().next() else { return };
        match files::ingest(&path) {
            Ok(d) => {
                log::line(format!("dropped {} ({})", d.file.name, files::human_size(d.size)));
                if self.st.chat.busy || !self.st.chat.shown.is_empty() {
                    self.st.chat.reset();
                }
                self.st.chat.file = Some(d.file);
                self.island.emote("surprised");
                self.open_chat(now);
            }
            Err(e) => {
                message_box(&t(&e), "Whisker", false);
            }
        }
    }

    /// Opens Settings in the island; from Settings, the gear goes back Home.
    fn open_settings(&mut self, now: Instant) {
        let st = &mut self.st;
        if st.mode == Mode::Expanded && st.view == View::Settings {
            sound::play("blip");
            st.set_view(st.default_view_home(), now);
            st.fsm.pinned = st.is_pinned;
            return;
        }
        // What is installed is read now (files, schtasks), never every frame.
        let v = &mut self.island.settings;
        let mut status = read_status();
        chat_status(&mut status, chat::provider_of(&st.settings));
        v.status = status;
        v.load_chat_fields(&st.settings);
        st.paused = false;
        if st.view != View::Settings {
            sound::play("blip");
        }
        st.set_view(View::Settings, now);
        // It stays open while things are being set.
        st.fsm.pinned = true;
    }

    fn settings_action(&mut self, a: SettingsAction) {
        let s = &mut self.st.settings;
        let w = &mut self.island.settings;
        match a {
            SettingsAction::Tab(tab) => {
                w.set_tab(tab);
                if tab == Tab::Chat {
                    w.load_chat_fields(s);
                    chat_status(&mut w.status, chat::provider_of(s));
                }
                if tab == Tab::Agents || tab == Tab::General {
                    w.status = read_status();
                }
                return;
            }
            SettingsAction::ToggleSound => {
                s.sound_enabled = !s.sound_enabled;
                sound::set_enabled(s.sound_enabled);
                sound::play("blip");
            }
            SettingsAction::Volume(d) => {
                s.sound_volume = ((s.sound_volume / 0.025).round() + d as f32).clamp(0.0, 10.0) * 0.025;
                sound::set_volume(s.sound_volume);
                sound::play("blip");
            }
            SettingsAction::ToggleHover => {
                s.open_on_hover = !s.open_on_hover;
                self.st.fsm.open_on_hover = s.open_on_hover;
            }
            SettingsAction::ToggleClock => s.show_clock = !s.show_clock,
            SettingsAction::ToggleMusic => s.music_in_notch = !s.music_in_notch,
            SettingsAction::ToggleSmartHide => s.smart_hide = !s.smart_hide,
            SettingsAction::ToggleClipboard => s.clipboard_history = !s.clipboard_history,
            SettingsAction::ClipboardMax(d) => s.clipboard_max = (s.clipboard_max as i32 + d).clamp(25, 500) as usize,
            SettingsAction::ToggleLyrics => {
                s.lyrics_in_notch = !s.lyrics_in_notch;
                if let Some(f) = self.st.music.refresh_lyrics(s.lyrics_in_notch) {
                    lyrics::fetch_async(f.0, f.1, f.2, f.3);
                }
            }
            SettingsAction::ToggleClickOpens => s.click_opens_window = !s.click_opens_window,
            SettingsAction::ToggleAllAlerts => s.alerts_from_all_pills = !s.alerts_from_all_pills,
            SettingsAction::AutoClose(d) => {
                s.auto_close_interval = (s.auto_close_interval as i64 + d as i64).clamp(5, 120) as u64;
                self.st.fsm.set_home_to_petit(Duration::from_secs(s.auto_close_interval), Instant::now());
            }
            SettingsAction::Language(code) => {
                s.language = code.into();
                i18n::set_language(code);
            }
            SettingsAction::ToggleAgyApprovals => {
                s.agy_approvals_enabled = !s.agy_approvals_enabled;
                pipe::set_agy_approvals(s.agy_approvals_enabled);
            }
            SettingsAction::ToggleAutostart => {
                let on = !w.status.autostart;
                if let Err(e) = autostart::set(on) {
                    message_box(&t(&e), "Whisker", false);
                }
                s.autostart = autostart::enabled();
                w.status.autostart = s.autostart;
            }
            SettingsAction::CatColor(i) => {
                let rgb = crate::ui::cat::CAT_COLORS[i];
                s.cat_color = crate::ui::settings::to_hex(rgb);
                w.poke();
                self.island.cat_color = rgb;
            }
            SettingsAction::Provider(id) => {
                s.chat_provider = id.into();
                w.load_chat_fields(s);
                chat_status(&mut w.status, id);
            }
            SettingsAction::Focus(f) => {
                w.focus = Some(f);
                self.overlay.take_keyboard();
                return;
            }
            SettingsAction::SaveKey | SettingsAction::ClearKey => {
                let p = chat::provider_of(s);
                if let Some(key) = chat::secret_of(p) {
                    let value = if a == SettingsAction::SaveKey { w.key.text.clone() } else { String::new() };
                    if let Err(e) = secrets::set(key, &value) {
                        message_box(&e, "Whisker", false);
                    }
                }
                w.key.clear();
                w.focus = None;
                chat_status(&mut w.status, p);
                return;
            }
            SettingsAction::Toggle(what) => {
                let target = match what {
                    Hookable::Claude => Target::Claude,
                    Hookable::StatusLine => Target::StatusLine,
                    Hookable::Agent(i) => Target::Agent(agents::Agent::ALL[i]),
                };
                offer(target, !target.installed());
                w.status = read_status();
                return;
            }
        }
        self.save_settings();
    }

    /// A character typed into one of Settings' fields.
    fn settings_char(&mut self, ch: u32) {
        let w = &mut self.island.settings;
        let Some((which, f)) = w.field_mut() else { return };
        match f.char(ch) {
            Edit::Paste => {
                if let Some(text) = clipboard::text() {
                    f.insert(text.trim());
                }
            }
            Edit::Submit if which == Field::Key => {
                self.settings_action(SettingsAction::SaveKey);
                return;
            }
            Edit::Submit => w.focus = None,
            _ => {}
        }
        // Model and address are settings: kept as they are typed.
        let s = &mut self.st.settings;
        let p = chat::provider_of(s).to_string();
        match which {
            Field::Model if p == chat::ANTHROPIC => s.model = w.model.text.trim().to_string(),
            Field::Model => {
                s.chat_models.insert(p, w.model.text.trim().to_string());
            }
            Field::Server if p == "ollama" => s.ollama_url = w.server.text.trim().to_string(),
            Field::Server => s.lmstudio_url = w.server.text.trim().to_string(),
            Field::Key => return,
        }
        self.save_settings();
    }

    /// The island's window is the active one: what is typed comes here.
    fn has_keyboard(&self) -> bool {
        win::foreground() == self.overlay.hwnd.0 as isize
    }

    /// A new graphics device and canvas (the old one was lost, or the window's
    /// size changed).
    fn rebuild_canvas(&mut self) {
        self.gone = false;
        match self.overlay.rebuild() {
            Ok(canvas) => self.canvas = canvas,
            Err(e) => log::line(format!("graphics device: {e}")),
        }
    }

    fn frame(&mut self, dt: f32) -> Duration {
        let now = Instant::now();
        // Greeting at launch: the cat says hello, then folds to the compact island.
        if !self.greet_done && self.greet_started.elapsed() > Duration::from_millis(2600) {
            self.greet_done = true;
            self.st.fsm.greet_complete(now);
        }
        for i in INPUTS.with(|q| std::mem::take(&mut *q.borrow_mut())) {
            self.input(i, now);
        }
        while let Ok(ev) = self.rx.try_recv() {
            self.handle_event(ev, now);
        }
        self.st.tick(now);
        self.st.music.advance(dt);
        // BMKG's forecast: at launch, then every half hour.
        if self.st.weather.due(now) {
            self.st.weather.refresh(now);
        }
        let music = self.st.music_shown();
        // The spectrum also lights the Home player.
        audio::set_listening(self.st.music.playing() && (music || self.st.mode == Mode::Expanded));

        let (cx, cy) = win::cursor_physical();
        let (lx, ly) = self.overlay.to_logical(cx, cy);
        self.island.set_cursor(lx, ly);
        self.slide(lx, held(0x01), now);
        let inside_window = lx >= 0.0 && ly >= 0.0 && lx <= PANEL_W && ly <= PANEL_H;
        if !inside_window {
            self.island.mouse = None;
        }
        // The pointer left the island (no WM_MOUSELEAVE on transparent pixels).
        if self.st.pointer_inside && !self.island.contains(lx, ly) {
            self.st.pointer_left(now);
            self.island.mouse = None;
        }
        self.run_effects();

        // The clipboard search lost the keyboard (the island folded, another
        // view or window took it): the window from before gets it back.
        if self.st.clips.typing {
            let folded = self.st.mode != Mode::Expanded;
            if folded || self.st.view != View::Clipboard || !self.has_keyboard() {
                self.st.clips.typing = false;
                self.st.fsm.pinned = self.st.is_pinned;
                if let Some(h) = self.return_to.take().filter(|_| folded) {
                    win::give_back(h);
                }
            }
        }

        // Notes: lose the keyboard with the view or the window; write changes
        // once typing pauses (at once when the island folds).
        let notes_open = self.st.showing(View::Notes);
        if self.st.notes.focus != Focus::None && (!notes_open || !self.has_keyboard()) {
            self.st.notes.commit_rename();
            self.st.notes.focus = Focus::None;
            self.st.notes.menu = None;
            self.notes_drag = false;
        }
        if !notes_open && self.st.notes.pending() {
            self.st.notes.flush();
        } else {
            self.st.notes.autosave(now);
        }
        // A Settings field lets go of the keyboard with the view or the window.
        let settings_open = self.st.showing(View::Settings);
        if self.island.settings.focus.is_some() && (!settings_open || !self.has_keyboard()) {
            self.island.settings.focus = None;
        }
        let ibeam = notes_open && self.st.notes.menu.is_none() && self.island.mouse.is_some_and(|(mx, my)| self.island.over_notes_page(mx, my));
        IBEAM.with(|c| c.set(ibeam));

        // Smart auto-hide: is the active window under the folded island?
        let folded = matches!(self.st.mode, Mode::Hidden | Mode::Compact) && !self.st.is_pinned;
        let (sw, sh, _) = self.island.target(&self.st);
        let sx = (PANEL_W - sw) / 2.0;
        if !self.st.settings.smart_hide || !folded {
            self.yielding = false;
        } else if self.yield_checked.elapsed() >= Duration::from_millis(250) {
            self.yield_checked = now;
            let s = self.overlay.scale;
            let band = RECT {
                left: self.overlay.pos_x + ((sx - 8.0) * s).round() as i32,
                top: self.overlay.pos_y,
                right: self.overlay.pos_x + ((sx + sw + 8.0) * s).round() as i32,
                bottom: self.overlay.pos_y + ((sh + 14.0) * s).round() as i32,
            };
            self.yielding = win::foreground_overlaps(band);
        }
        self.island.hide = self.autohide.update(now, self.yielding, (lx, ly), (sx, sw, sh));

        let animating = self.island.step(&self.st, dt, idle_secs());
        let (radius, ear, glow) = self.island.outline(&self.st);
        let (rect, lift) = (self.island.rect(), self.island.lift());
        // A region follows the picture a refresh or more late and costs as much
        // as drawing: while the island moves it stays one roomy box.
        let shifting = self.island.shifting();
        if shifting {
            let (tw, th, _) = self.island.target(&self.st);
            self.room = (self.room.0.max(rect.2).max(tw * 1.1), self.room.1.max(rect.3).max(th * 1.1));
            let (w, h) = self.room;
            self.overlay.set_shape(((PANEL_W - w) / 2.0, 0.0, w, h), 0.0, 20.0, 4.0, 0.0);
        } else {
            self.room = (0.0, 0.0);
            self.overlay.set_shape(rect, radius, ear, glow, lift);
        }
        // Slid off the screen: once that is shown there is nothing more to draw.
        let gone = !shifting && lift > rect.3 + glow + 2.0;
        self.smooth = shifting || self.island.fading_in() || self.island.gliding();
        if !(gone && self.gone) {
            self.island.draw(&mut self.canvas, &self.st);
            if let Err(e) = self.overlay.present(&self.canvas, lift, self.smooth) {
                log::line(format!("graphics device lost: {e}"));
                self.smooth = false;
                self.rebuild_canvas();
                return Duration::from_millis(500);
            }
        }
        self.gone = gone;

        // `present` has waited for the screen already.
        if self.smooth {
            return Duration::ZERO;
        }
        let frame = match self.st.mode {
            Mode::Expanded => Duration::from_millis(16),
            Mode::Compact if animating => Duration::from_millis(16),
            Mode::Compact => Duration::from_millis(33),
            Mode::Hidden if animating => Duration::from_millis(33),
            Mode::Hidden => Duration::from_millis(100),
        };
        // The spectrum and the lyrics move all the time while a song plays.
        let frame = if music && !gone { frame.min(Duration::from_millis(16)) } else { frame };
        // Under a window that needs the top, the pointer is watched closely.
        let frame = if self.yielding { frame.min(Duration::from_millis(33)) } else { frame };
        match self.st.next_deadline() {
            Some(d) => frame.min(d.saturating_duration_since(Instant::now())),
            None => frame,
        }
    }
}

/// Pictures are at least this far apart. Messages wake the loop much more
/// often (a mouse reports up to 1000 times a second, the spectrum 28); they
/// are gathered and drawn together.
const MIN_FRAME: Duration = Duration::from_millis(15);
/// While the island moves the screen sets the pace; this only keeps the loop
/// from spinning when it does not (screen off, nothing composed).
const MIN_SMOOTH_FRAME: Duration = Duration::from_millis(2);

pub fn run() {
    window::enable_dpi_awareness();
    if !single_instance() {
        return;
    }
    log::line("Whisker starting");
    let settings = settings::load();
    i18n::set_language(&settings.language);
    sound::set_enabled(settings.sound_enabled);
    sound::set_volume(settings.sound_volume);
    pipe::set_agy_approvals(settings.agy_approvals_enabled);
    recap::load();
    let rx = events::init();
    events::set_waker(window::wake);
    if let Err(e) = install::ensure_hook_exe() {
        log::line(format!("relay copy: {e}"));
    }
    pipe::start();
    media::start();
    audio::start();

    let overlay = match Overlay::create(Some(wndproc), PANEL_W, PANEL_H) {
        Ok(o) => o,
        Err(e) => {
            log::line(format!("window: {e}"));
            message_box(&e, "Whisker", false);
            return;
        }
    };
    SCALE.with(|s| s.set(overlay.scale));
    let tray = tray::Tray::add(overlay.hwnd);
    unsafe {
        let mods = MOD_CONTROL | MOD_ALT | MOD_NOREPEAT;
        for (id, vk) in [
            (HK_TOGGLE, 0x4E),
            (HK_ALERT, 0x41),
            (HK_TERMINAL, 0x54),
            (HK_NEXT, VK_RIGHT.0 as u32),
            (HK_PREV, VK_LEFT.0 as u32),
            (HK_MUTE, 0x53),
            (HK_CHAT, 0x43),
            (HK_CLIPBOARD, 0x56),
        ] {
            if RegisterHotKey(Some(overlay.hwnd), id, mods, vk).is_err() {
                log::line(format!("shortcut {id} is taken by another app"));
            }
        }
    }

    let mut settings = settings;
    if settings.shelf_device_id.len() < 4 {
        settings.shelf_device_id = shelf::new_device_id();
        if let Err(e) = settings::save(&settings) {
            log::line(format!("settings save: {e}"));
        }
    }
    let shelf_cfg = shelf_config(&settings);
    let shelf = shelf::Worker::start(shelf_cfg.clone(), |e| events::send(AppEvent::Shelf(e)));
    shelf.sync();

    let first_run = !settings.hooks_offered;
    let mut canvas = match overlay.canvas() {
        Ok(c) => c,
        Err(e) => {
            log::line(format!("canvas: {e}"));
            message_box(&e.to_string(), "Whisker", false);
            return;
        }
    };
    Island::warm_up(&mut canvas);
    let mut island = Island::new();
    island.cat_color = hex(&settings.cat_color);
    let mut st = AppState::new(settings);
    st.clips = clips::Clips::load(clips::default_dir());
    st.notes = notes::Notes::load(notes::default_dir());
    if !clipboard::listen(overlay.hwnd) {
        log::line("clipboard: could not listen for copies");
    }
    st.shelf.ready = shelf_cfg.ready();
    st.shelf.room = shelf_cfg.room.clone();
    let now = Instant::now();
    st.fsm.launch();
    st.apply_transitions(now);
    st.effects.clear();
    sound::play("open");

    let mut app = App { smooth: false, room: (0.0, 0.0), st, island, overlay, canvas, tray, rx, pressed: None, greet_started: now, greet_done: false, quit: false, shelf, shelf_cfg, autohide: Default::default(), yielding: false, yield_checked: now, gone: false, return_to: None, notes_drag: false, notes_click: None, notes_tab_click: None, high_surrogate: None, tab_drag: None, slider: None };

    if first_run && !install::is_installed() {
        app.st.settings.hooks_offered = true;
        app.save_settings();
        offer(Target::Claude, true);
    }

    let pacer = FramePacer::new();
    let mut last = Instant::now();
    let mut topmost_check = Instant::now();
    loop {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    app.quit = true;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if app.quit {
            break;
        }
        let least = if app.smooth { MIN_SMOOTH_FRAME } else { MIN_FRAME };
        let early = least.saturating_sub(last.elapsed());
        if !early.is_zero() {
            pacer.wait(early.as_micros() as i64);
            continue;
        }
        let now = Instant::now();
        let dt = now.duration_since(last).as_secs_f32().min(0.1);
        last = now;
        if topmost_check.elapsed() > Duration::from_secs(2) {
            topmost_check = now;
            app.overlay.ensure_topmost();
        }
        let wait = app.frame(dt);
        pacer.wait(wait.as_micros() as i64);
    }
    // Nobody will answer the requests still waiting: hand them back.
    if let Some(p) = app.st.pending.take() {
        pipe::decline(&p.request_id);
    }
    for q in std::mem::take(&mut app.st.queue) {
        pipe::decline(&q.request_id);
    }
    shelf::leave(&app.shelf_cfg);
    app.st.notes.flush();
    log::line("Whisker quitting");
}
