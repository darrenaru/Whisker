//! What each agent session is doing right now, as an icon and a few words for
//! the notch: which tool maps to which icon, what may be said about it (never
//! a whole command, a secret or a full path), and which session is shown when
//! there are several.

use std::time::{Duration, Instant};

use serde_json::Value;

use crate::core::diff::file_name;
use crate::core::i18n::t;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Thinking,
    Read,
    Search,
    /// A whole file.
    Write,
    Edit,
    Run,
    Web,
    /// A page driven through a browser tool.
    Browser,
    Subagent,
    Skill,
    Plan,
    /// The list of tasks.
    Todo,
    /// The conversation is being summed up.
    Compact,
    /// Any other tool.
    Other,
    /// A question waits for the user.
    NeedsYou,
    /// A permission waits for the user.
    Permission,
    Done,
    Failed,
    /// The turn stopped at a usage limit.
    Limit,
}

/// `Edit` + `canvas.rs`: the tool's own name and what it works on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Activity {
    pub kind: Kind,
    pub label: String,
    pub detail: String,
}

impl Activity {
    pub fn new(kind: Kind, label: String) -> Self {
        Self { kind, label, detail: String::new() }
    }

    /// The words beside the icon in the notch.
    pub fn short(&self) -> String {
        match (self.kind, self.detail.as_str()) {
            (_, "") => self.label.clone(),
            // A file's name reads on; words of their own don't.
            (Kind::Read | Kind::Search | Kind::Write | Kind::Edit, d) => format!("{} {d}", self.label),
            (_, d) => format!("{}: {d}", self.label),
        }
    }

    /// The line in a session's list of steps.
    pub fn line(&self) -> String {
        if self.detail.is_empty() {
            self.label.clone()
        } else {
            format!("{} · {}", self.label, self.detail)
        }
    }
}

/// The icon of a tool (Claude Code's names, and Antigravity's).
fn tool_kind(tool: &str) -> Kind {
    if is_question(tool) {
        return Kind::NeedsYou;
    }
    match tool {
        "Bash" | "PowerShell" | "run_command" => Kind::Run,
        "Read" | "view_file" => Kind::Read,
        "Glob" | "Grep" | "LS" => Kind::Search,
        "Write" | "write_to_file" => Kind::Write,
        "TodoWrite" | "TaskCreate" | "TaskUpdate" | "TaskList" | "TaskGet" => Kind::Todo,
        "Edit" | "MultiEdit" | "replace_file_content" | "NotebookEdit" => Kind::Edit,
        "WebSearch" | "search_web" | "WebFetch" | "read_url_content" => Kind::Web,
        "Agent" | "Task" => Kind::Subagent,
        "Skill" => Kind::Skill,
        "EnterPlanMode" | "ExitPlanMode" => Kind::Plan,
        _ if tool.starts_with("mcp__") && ["chrome", "browser", "playwright", "puppeteer"].iter().any(|b| tool.to_lowercase().contains(b)) => Kind::Browser,
        _ => Kind::Other,
    }
}

/// The tool's own name: `Read`; `mcp__server__do_this` → `do this`.
fn tool_name(tool: &str) -> String {
    let name = tool.rsplit("__").next().unwrap_or(tool);
    name.rsplit(':').next().unwrap_or(name).replace('_', " ")
}

/// A tool that asks the user something.
pub fn is_question(tool: &str) -> bool {
    tool == "AskUserQuestion" || tool == "ask_question" || tool.ends_with(":ask_question")
}

pub fn of_tool(tool: &str, input: &Value) -> Activity {
    let s = |k: &str| input.get(k).and_then(Value::as_str).filter(|v| !v.trim().is_empty());
    let kind = tool_kind(tool);
    let detail = match kind {
        Kind::Run => {
            let said = s("description").map(scrub).filter(|d| !d.is_empty());
            said.or_else(|| s("command").and_then(command_name)).unwrap_or_else(|| t("Running a command"))
        }
        Kind::Web => s("url").map(host).or_else(|| s("query").map(scrub)).unwrap_or_default(),
        Kind::Subagent => s("description").map(scrub).unwrap_or_default(),
        Kind::NeedsYou => input.pointer("/questions/0/question").and_then(Value::as_str).map(scrub).unwrap_or_default(),
        Kind::Skill => s("skill").map(scrub).unwrap_or_default(),
        Kind::Other | Kind::Browser | Kind::Plan | Kind::Todo | Kind::Compact => String::new(),
        _ => ["file_path", "notebook_path", "path"].into_iter().find_map(s).map(|p| file_name(p).to_string()).unwrap_or_default(),
    };
    Activity { kind, label: tool_name(tool), detail }
}

// ── What may be shown ────────────────────────────────────────────────────────

const HIDDEN: &str = "•••";
const MAX_WORDS: usize = 60;
const SECRET_NAMES: &[&str] = &["password", "passwd", "passphrase", "pwd", "token", "secret", "apikey", "api_key", "api-key", "credential", "authorization", "bearer", "sandi"];
const SECRET_STARTS: &[&str] = &["sk-", "sk_", "pk_", "rk_", "ghp_", "gho_", "ghs_", "ghu_", "github_pat_", "glpat-", "xox", "AKIA", "ASIA", "AIza", "eyJ", "npm_", "hf_", "sbp_"];

fn names_secret(word: &str) -> bool {
    let w = word.to_lowercase();
    SECRET_NAMES.iter().any(|n| w.contains(n))
}

/// Looks like a key or a token: a known start, or long with letters and digits mixed.
fn looks_secret(w: &str) -> bool {
    let n = w.chars().count();
    (n >= 8 && SECRET_STARTS.iter().any(|p| w.starts_with(p)))
        || (n >= 20
            && w.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=_-.".contains(&b))
            && w.bytes().any(|b| b.is_ascii_digit())
            && w.bytes().any(|b| b.is_ascii_alphabetic()))
}

/// `https://user:key@host:80/path` → `host`.
fn host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let site = rest.split(['/', '\\', '?', '#']).next().unwrap_or_default();
    let site = site.rsplit('@').next().unwrap_or_default();
    let site = site.split(':').next().unwrap_or_default();
    site.strip_prefix("www.").unwrap_or(site).to_string()
}

/// A whole path (from a drive, the root, home or a variable), or one through several folders.
fn is_path(w: &str) -> bool {
    let b = w.as_bytes();
    let seps = b.iter().filter(|c| matches!(c, b'/' | b'\\')).count();
    let rooted = matches!(b.first(), Some(b'/' | b'\\' | b'~' | b'.' | b'$' | b'%')) || (b.len() > 2 && b[1] == b':');
    seps >= 2 || (seps == 1 && rooted && b.len() > 1)
}

/// One word without what must not show.
fn scrub_word(word: &str) -> String {
    const AROUND: &[char] = &['"', '\'', '`', '(', ')', '[', ']', '{', '}', '<', '>', ',', ';', '!', '?'];
    let core = word.trim_matches(AROUND);
    let core = core.trim_end_matches(['.', ':']);
    let Some(at) = word.find(core).filter(|_| !core.is_empty()) else { return word.to_string() };
    let (before, after) = (&word[..at], &word[at + core.len()..]);
    let shown = if let Some((scheme, rest)) = core.split_once("://") {
        if scheme.eq_ignore_ascii_case("file") { file_name(rest).to_string() } else { host(core) }
    } else if let Some((name, value)) = core.split_once('=') {
        let value = if names_secret(name) { HIDDEN.to_string() } else { scrub_word(value) };
        format!("{}={value}", scrub_word(name))
    } else if let Some((name, _)) = core.split_once(':').filter(|(n, _)| names_secret(n)) {
        format!("{name}:{HIDDEN}")
    } else if is_path(core) {
        let name = file_name(core);
        if looks_secret(name) { HIDDEN.to_string() } else { name.to_string() }
    } else if looks_secret(core) {
        HIDDEN.to_string()
    } else {
        core.to_string()
    };
    format!("{before}{shown}{after}")
}

/// Free text on one short line: paths become file names, addresses their
/// site, and anything like a password or a token is hidden.
pub fn scrub(text: &str) -> String {
    let mut out: Vec<String> = vec![];
    // How many of the next words may be the secret just named, and whether the very next one is.
    let (mut near, mut next) = (0, false);
    for word in text.split_whitespace() {
        let bare = word.trim_matches(['"', '\'', '`', ',', ';', '(', ')', '.']);
        // A plain word after "password" is prose; one with digits or signs may be it.
        let plain = bare.chars().all(|c| c.is_alphabetic() || c == '-') || names_secret(bare);
        if (next && !bare.is_empty()) || (near > 0 && !plain) {
            out.push(HIDDEN.into());
            // "Authorization: Bearer X": the secret is still to come.
            (near, next) = if names_secret(bare) { (3, true) } else { (0, false) };
            continue;
        }
        near = usize::saturating_sub(near, 1);
        next = false;
        if names_secret(bare) {
            near = 3;
            let flag = bare.starts_with('-') && !bare.contains('=');
            next = flag || bare.ends_with([':', '=']) || bare.eq_ignore_ascii_case("bearer");
        }
        out.push(scrub_word(word));
    }
    let line = out.join(" ");
    if line.chars().count() <= MAX_WORDS {
        return line;
    }
    let cut: String = line.chars().take(MAX_WORDS - 1).collect();
    format!("{}…", cut.trim_end())
}

// ── A command's name ─────────────────────────────────────────────────────────

/// The simple commands of a shell line, as words without their quotes.
fn simple_commands(line: &str) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = vec![vec![]];
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut depth = 0;
    let mut chars = line.chars().peekable();
    let mut prev = ' ';
    while let Some(c) = chars.next() {
        let before = std::mem::replace(&mut prev, c);
        if let Some(q) = quote {
            if c == q && before != '\\' {
                quote = None;
            } else {
                word.push(c);
            }
            continue;
        }
        let mut end_word = false;
        let mut end_command = false;
        match c {
            '"' | '\'' => quote = Some(c),
            // `$(…)` belongs to its word, whatever is in it.
            '(' if depth > 0 || before == '$' => {
                depth += 1;
                word.push(c);
            }
            ')' if depth > 0 => {
                depth -= 1;
                word.push(c);
            }
            _ if depth > 0 => word.push(c),
            // A line that goes on below (Bash, PowerShell).
            '\\' | '`' if matches!(chars.peek(), Some('\n' | '\r')) => {
                while chars.next_if(|n| matches!(n, '\n' | '\r')).is_some() {}
                end_word = true;
            }
            '#' if word.is_empty() && before.is_whitespace() => while chars.next_if(|n| *n != '\n').is_some() {},
            '&' if before == '>' || chars.peek() == Some(&'>') => word.push(c),
            '\n' | ';' | '|' | '&' | '(' | ')' | '{' | '}' => end_command = true,
            c if c.is_whitespace() => end_word = true,
            c => word.push(c),
        }
        if (end_word || end_command) && !word.is_empty() {
            out.last_mut().unwrap().push(std::mem::take(&mut word));
        }
        if end_command {
            out.push(vec![]);
        }
    }
    if !word.is_empty() {
        out.last_mut().unwrap().push(word);
    }
    out.retain(|c| !c.is_empty());
    out
}

/// `NAME=value`, which may come before a command.
fn is_assignment(w: &str) -> bool {
    w.split_once('=').is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'+'))
}

/// Commands that only set the scene for the one that matters.
const SCENERY: &[&str] = &[
    "cd", "chdir", "pushd", "popd", "sl", "set-location", "push-location", "pop-location", "export", "set", "unset", "source", ".", "echo", "printf",
    "write-host", "write-output", "sleep", "start-sleep", "true", "for", "foreach", "while", "until", "if", "elseif", "case", "[", "[[", "test", "function", "fi", "done",
    "esac",
];
/// Words before a command that are not it.
const WRAPPERS: &[&str] = &["sudo", "env", "time", "timeout", "nohup", "nice", "exec", "command", "do", "then", "else", "!"];
/// Programs whose next word says what they do.
const WITH_VERB: &[&str] = &[
    "cargo", "rustup", "git", "gh", "npm", "pnpm", "yarn", "bun", "npx", "deno", "go", "dotnet", "docker", "kubectl", "pip", "uv", "poetry", "winget", "choco", "scoop",
    "flutter", "terraform", "supabase", "make",
];

/// The program a command line runs, with its verb: `cargo test`. None when it can't be told.
pub fn command_name(line: &str) -> Option<String> {
    for words in simple_commands(line) {
        let mut words = words.iter().map(String::as_str).peekable();
        let mut wrapped = false;
        let first = loop {
            let Some(w) = words.next() else { break None };
            if is_assignment(w) || (wrapped && w.starts_with(['-', '0', '1', '2', '3', '4', '5', '6', '7', '8', '9'])) {
                continue;
            }
            if WRAPPERS.contains(&w) {
                wrapped = true;
                continue;
            }
            break Some(w);
        };
        let Some(first) = first else { continue };
        // PowerShell: `$name = …`.
        if first.starts_with('$') && (first.contains('=') || words.peek().is_some_and(|w| w.starts_with('='))) {
            continue;
        }
        let name = file_name(first);
        let lower = name.to_lowercase();
        if SCENERY.contains(&lower.as_str()) {
            continue;
        }
        let name = [".exe", ".cmd", ".bat", ".ps1", ".sh"].iter().find_map(|e| lower.ends_with(e).then(|| &name[..name.len() - e.len()])).unwrap_or(name);
        let fine = name.len() <= 24
            && name.starts_with(|c: char| c.is_ascii_alphabetic())
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
            && !looks_secret(name);
        if !fine {
            return None;
        }
        if !WITH_VERB.contains(&name) {
            return Some(name.to_string());
        }
        // `cargo +nightly test`, `git -C folder status`.
        while let Some(w) = words.peek().copied() {
            if w.starts_with('+') {
                words.next();
            } else if name == "git" && matches!(w, "-C" | "-c") {
                words.nth(1);
            } else {
                break;
            }
        }
        let is_verb = |w: &&str| w.len() <= 16 && w.starts_with(|c: char| c.is_ascii_lowercase()) && w.bytes().all(|b| b.is_ascii_lowercase() || b == b'-' || b == b':');
        let mut said = name.to_string();
        if let Some(verb) = words.next().filter(is_verb) {
            said = format!("{said} {verb}");
            if let Some(script) = words.next().filter(is_verb).filter(|_| verb == "run" && matches!(name, "npm" | "pnpm" | "yarn" | "bun")) {
                said = format!("{said} {script}");
            }
        }
        return Some(said);
    }
    None
}

// ── The sessions ─────────────────────────────────────────────────────────────

/// A finished tool stays readable this long before "Thinking" takes its place.
const HOLD: Duration = Duration::from_millis(1500);
const HOLD_FAILED: Duration = Duration::from_millis(2500);
/// How long a turn that stopped on an error is shown.
const FAILED_FOR: Duration = Duration::from_secs(30);
/// A session heard nothing from is over: Esc and a closed terminal send no event.
const SILENT: Duration = Duration::from_secs(5 * 60);
/// A tool may take much longer without a word.
const SILENT_TOOL: Duration = Duration::from_secs(15 * 60);
const SILENT_NEED: Duration = Duration::from_secs(60 * 60);
const MAX_RUNNING: usize = 32;

/// Something a session waits for the user to answer.
#[derive(Debug, Clone)]
struct Need {
    /// Empty for a question with no card.
    request: String,
    question: bool,
    /// Which (sub)agent of the session asks.
    agent: String,
    /// What it asks about (`approval_target`).
    target: String,
    /// Not on a card (any more): it waits in the terminal.
    in_terminal: bool,
}

#[derive(Debug)]
struct Session {
    pill: String,
    id: String,
    needs: Vec<Need>,
    /// Tools at work, by their call's id.
    running: Vec<(String, Activity)>,
    /// The tool that just ended, until then.
    held: Option<(Activity, Instant)>,
    /// How the turn ended, until then.
    ended: Option<(Activity, Instant)>,
    /// The user asked for the compaction: no turn goes on after it.
    compact_only: bool,
    started: Instant,
    seen: Instant,
}

impl Session {
    fn rank(&self) -> u8 {
        match &self.ended {
            _ if !self.needs.is_empty() => 3,
            Some((a, _)) if matches!(a.kind, Kind::Failed | Kind::Limit) => 2,
            None => 1,
            Some(_) => 0,
        }
    }

    fn now(&self) -> Activity {
        if let Some(n) = self.needs.first() {
            return if n.question { Activity::new(Kind::NeedsYou, t("Has a question")) } else { Activity::new(Kind::Permission, t("Needs your permission")) };
        }
        let failed = self.held.as_ref().filter(|(a, _)| a.kind == Kind::Failed);
        let shown = self.ended.as_ref().or(failed).map(|(a, _)| a);
        let shown = shown.or(self.running.last().map(|(_, a)| a)).or(self.held.as_ref().map(|(a, _)| a));
        shown.cloned().unwrap_or_else(|| Activity::new(Kind::Thinking, t("Thinking…")))
    }

    fn gone_at(&self) -> Instant {
        match &self.ended {
            _ if !self.needs.is_empty() => self.seen + SILENT_NEED,
            Some((_, until)) => *until,
            None if !self.running.is_empty() => self.seen + SILENT_TOOL,
            None => self.seen + SILENT,
        }
    }
}

/// One tool call as the hooks tell it.
pub struct Call<'a> {
    /// The call's id, or the tool's name from an agent that gives none.
    pub id: &'a str,
    pub agent: &'a str,
    pub target: &'a str,
}

/// Every session at work, and which one the notch shows.
#[derive(Debug, Default)]
pub struct Board {
    sessions: Vec<Session>,
}

impl Board {
    fn session(&mut self, pill: &str, id: &str, now: Instant) -> &mut Session {
        let at = self.sessions.iter().position(|s| s.pill == pill && s.id == id).unwrap_or_else(|| {
            self.sessions.push(Session {
                pill: pill.into(),
                id: id.into(),
                needs: vec![],
                running: vec![],
                held: None,
                ended: None,
                compact_only: false,
                started: now,
                seen: now,
            });
            self.sessions.len() - 1
        });
        let s = &mut self.sessions[at];
        s.seen = now;
        s
    }

    /// A new turn: the session thinks.
    pub fn turn(&mut self, pill: &str, id: &str, now: Instant) {
        self.remove(pill, id);
        self.session(pill, id, now);
    }

    pub fn tool_started(&mut self, pill: &str, id: &str, call: &Call, a: Activity, now: Instant) {
        let s = self.session(pill, id, now);
        // The agent that asked in the terminal goes on: it has its answer.
        s.needs.retain(|n| !n.in_terminal || n.agent != call.agent);
        s.ended = None;
        s.held = None;
        if a.kind == Kind::NeedsYou {
            s.needs.push(Need { request: String::new(), question: true, agent: call.agent.into(), target: call.target.into(), in_terminal: true });
            return;
        }
        s.running.push((call.id.into(), a));
        if s.running.len() > MAX_RUNNING {
            s.running.remove(0);
        }
    }

    pub fn tool_ended(&mut self, pill: &str, id: &str, call: &Call, failed: bool, now: Instant) {
        let s = self.session(pill, id, now);
        s.needs.retain(|n| n.target != call.target);
        let ran = s.running.iter().rposition(|(k, _)| k == call.id).map(|i| s.running.remove(i).1);
        if failed {
            let detail = ran.map(|a| a.detail).unwrap_or_default();
            s.held = Some((Activity { kind: Kind::Failed, label: t("Failed"), detail }, now + HOLD_FAILED));
        } else if let Some(a) = ran {
            s.held = Some((a, now + HOLD));
        }
    }

    /// A permission or a question; `in_terminal` when no card shows it.
    #[allow(clippy::too_many_arguments)]
    pub fn asks(&mut self, pill: &str, id: &str, request: &str, question: bool, agent: &str, target: &str, in_terminal: bool, now: Instant) {
        let s = self.session(pill, id, now);
        s.ended = None;
        // The same question, already known from its tool call.
        s.needs.retain(|n| !(n.request.is_empty() && n.target == target));
        s.needs.push(Need { request: request.into(), question, agent: agent.into(), target: target.into(), in_terminal });
    }

    /// The request was answered.
    pub fn answered(&mut self, request: &str) {
        for s in &mut self.sessions {
            s.needs.retain(|n| n.request.is_empty() || n.request != request);
        }
    }

    /// The card is gone, the terminal still asks.
    pub fn back_to_terminal(&mut self, request: &str) {
        for n in self.sessions.iter_mut().flat_map(|s| &mut s.needs).filter(|n| n.request == request) {
            n.in_terminal = true;
        }
    }

    /// The relay let go of the request: answered in the terminal, unless we sent it there.
    pub fn relay_gone(&mut self, request: &str) {
        for s in &mut self.sessions {
            s.needs.retain(|n| n.in_terminal || n.request != request);
        }
    }

    /// The conversation is being compacted, by the user (`manual`) or in the middle of a turn.
    pub fn compacting(&mut self, pill: &str, id: &str, manual: bool, now: Instant) {
        let s = self.session(pill, id, now);
        s.ended = None;
        s.compact_only = manual;
        s.held = Some((Activity::new(Kind::Compact, t("Compacting…")), now + SILENT));
    }

    pub fn compacted(&mut self, pill: &str, id: &str, now: Instant) {
        let Some(s) = self.sessions.iter_mut().find(|s| s.pill == pill && s.id == id) else { return };
        s.seen = now;
        s.held = None;
        if std::mem::take(&mut s.compact_only) {
            self.finished(pill, id, Some(HOLD_FAILED), now);
        }
    }

    /// The turn is over, well (shown for `well_for`) or on an error.
    pub fn finished(&mut self, pill: &str, id: &str, well_for: Option<Duration>, now: Instant) {
        let s = self.session(pill, id, now);
        s.needs.clear();
        s.running.clear();
        s.held = None;
        s.ended = Some(match well_for {
            Some(d) => (Activity::new(Kind::Done, t("Done")), now + d),
            None => (Activity::new(Kind::Failed, t("Something went wrong")), now + FAILED_FOR),
        });
    }

    /// The turn stopped at a usage limit.
    pub fn limited(&mut self, pill: &str, id: &str, now: Instant) {
        self.finished(pill, id, None, now);
        self.session(pill, id, now).ended = Some((Activity::new(Kind::Limit, t("Limit reached")), now + FAILED_FOR));
    }

    pub fn remove(&mut self, pill: &str, id: &str) {
        self.sessions.retain(|s| s.pill != pill || s.id != id);
    }

    /// The session that needs attention most: one waiting for the user, one that
    /// failed, one at work, one that is done. Among equals the latest turn, so
    /// two busy sessions don't take turns in the notch.
    pub fn shown(&self) -> Option<Activity> {
        self.sessions.iter().max_by_key(|s| (s.rank(), s.started)).map(Session::now)
    }

    /// Some session works or waits for the user.
    pub fn busy(&self) -> bool {
        self.sessions.iter().any(|s| s.ended.is_none() || !s.needs.is_empty())
    }

    pub fn tick(&mut self, now: Instant) {
        self.sessions.retain(|s| s.gone_at() > now);
        for s in &mut self.sessions {
            s.held.take_if(|(_, until)| *until <= now);
        }
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.sessions.iter().flat_map(|s| [Some(s.gone_at()), s.held.as_ref().map(|(_, u)| *u)]).flatten().min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(input: Value) -> String {
        of_tool("Bash", &input).detail
    }

    #[test]
    fn every_tool_has_its_icon() {
        for (tool, kind) in [
            ("Read", Kind::Read),
            ("Grep", Kind::Search),
            ("Glob", Kind::Search),
            ("Edit", Kind::Edit),
            ("Write", Kind::Write),
            ("MultiEdit", Kind::Edit),
            ("NotebookEdit", Kind::Edit),
            ("Bash", Kind::Run),
            ("PowerShell", Kind::Run),
            ("WebSearch", Kind::Web),
            ("WebFetch", Kind::Web),
            ("Agent", Kind::Subagent),
            ("Task", Kind::Subagent),
            ("AskUserQuestion", Kind::NeedsYou),
            ("default_api:ask_question", Kind::NeedsYou),
            ("TodoWrite", Kind::Todo),
            ("TaskUpdate", Kind::Todo),
            ("TaskStop", Kind::Other),
            ("Skill", Kind::Skill),
            ("EnterPlanMode", Kind::Plan),
            ("ExitPlanMode", Kind::Plan),
            ("mcp__claude-in-chrome__computer", Kind::Browser),
            ("mcp__Claude_Browser__navigate", Kind::Browser),
            ("mcp__notion__search", Kind::Other),
            ("SomethingNew", Kind::Other),
        ] {
            assert_eq!(of_tool(tool, &json!({})).kind, kind, "{tool}");
        }
    }

    #[test]
    fn tools_are_named_in_a_few_words() {
        let a = of_tool("Edit", &json!({"file_path":"C:\\Whisker\\app\\src\\ui\\canvas.rs"}));
        assert_eq!(a.detail, "canvas.rs");
        assert_eq!(a.short(), "Edit canvas.rs");
        assert_eq!(a.line(), "Edit · canvas.rs");
        let ran = of_tool("Bash", &json!({"command":"cargo test"}));
        assert_eq!((ran.short(), ran.line()), ("Bash: cargo test".into(), "Bash · cargo test".into()));
        for tool in ["Read", "Grep", "Write", "PowerShell", "WebSearch", "Agent", "TodoWrite"] {
            assert_eq!(of_tool(tool, &json!({})).label, tool);
        }
        assert_eq!(of_tool("NotebookEdit", &json!({"notebook_path":"/a/b.ipynb"})).detail, "b.ipynb");
        assert_eq!(of_tool("WebFetch", &json!({"url":"https://me:pw@www.docs.rs:443/a?token=x"})).detail, "docs.rs");
        assert_eq!(of_tool("WebSearch", &json!({"query":"direct2d arcs"})).detail, "direct2d arcs");
        assert_eq!(of_tool("Agent", &json!({"description":"Explore code","prompt":"long"})).detail, "Explore code");
        assert_eq!(of_tool("mcp__chrome__read_page", &json!({})).short(), "read page");
        assert_eq!(of_tool("Skill", &json!({"skill":"code-review"})).short(), "Skill: code-review");
    }

    #[test]
    fn a_command_shows_its_description_first() {
        assert_eq!(run(json!({"command":"S=/c/Users/Darren/x; cargo test","description":"Run all tests"})), "Run all tests");
        assert_eq!(run(json!({"command":"cargo test","description":"  "})), "cargo test");
        assert_eq!(run(json!({"command":"cargo test"})), "cargo test");
        assert_eq!(run(json!({"command":"$(whoami)"})), t("Running a command"));
        assert_eq!(run(json!({})), t("Running a command"));
    }

    #[test]
    fn a_command_is_named_by_its_program() {
        for (line, name) in [
            ("cargo test --release 2>&1 | tail -25", "cargo test"),
            ("S=/c/Users/Darren/AppData; cd \"$S\" && cargo build", "cargo build"),
            ("S=$(cat /c/a; echo b) ls", "ls"),
            ("RUST_LOG=debug TOKEN='a b' cargo run", "cargo run"),
            ("cd /c/Whisker; grep -n x app", "grep"),
            ("cd 'C:\\My Folder'\ngit status", "git status"),
            ("git -C /c/Whisker log", "git log"),
            ("git -c user.name=x commit -m 'a; b'", "git commit"),
            ("cargo +nightly fmt", "cargo fmt"),
            ("npm run build:web", "npm run build:web"),
            ("npm install", "npm install"),
            ("docker --host tcp://x ps", "docker"),
            ("sudo timeout 30 ./gradlew build", "gradlew"),
            ("env A=b python script.py --password hunter2", "python"),
            ("\"C:/Program Files/nodejs/node.exe\" x.js", "node"),
            ("& \"C:\\Tools\\magick.exe\" a b", "magick"),
            ("$env:A = 'b'; Get-ChildItem C:\\Users", "Get-ChildItem"),
            ("$x = 5\ncargo check", "cargo check"),
            ("Set-Location C:\\x; dotnet build", "dotnet build"),
            ("for f in *; do cat \"$f\"; done", "cat"),
            ("# explain; this\nls -la", "ls"),
            ("(cd /x && make all)", "make all"),
            ("echo \"== a\"; rg foo", "rg"),
            ("python - <<'E'\nprint(1)\nE", "python"),
            ("curl -H 'Authorization: Bearer abc' https://x.y", "curl"),
        ] {
            assert_eq!(command_name(line).as_deref(), Some(name), "{line}");
        }
        for line in ["", "cd /c/Users/Darren", "A=b", "$TOOL --x", "[Console]::Beep()", "sk-abcdef1234567890 x", "\"unfinished", "((("] {
            let got = command_name(line);
            assert!(got.is_none() || line == "\"unfinished", "{line}: {got:?}");
        }
    }

    #[test]
    fn paths_and_secrets_never_show() {
        for (text, shown) in [
            ("Run the tests", "Run the tests"),
            ("Read/write app/src files", "Read/write app/src files"),
            ("Copy C:\\Users\\Darren\\x\\a.txt over", "Copy a.txt over"),
            ("List \"/c/Users/Darren/AppData\", then stop", "List \"AppData\", then stop"),
            ("Build in ~/work and ./out.", "Build in work and out."),
            ("Set S=/c/Users/Darren/x", "Set S=x"),
            ("Open file:///C:/Users/Darren/a.html", "Open a.html"),
            ("Call https://u:p@api.x.com/v1?key=1 now", "Call api.x.com now"),
            ("Dump postgres://admin:pw@db.local/x", "Dump db.local"),
            ("Log in with sk-ant-abc12345", "Log in with •••"),
            ("Use ghp_abcdefgh123", "Use •••"),
            ("Send 9f86d081884c7d659a2feaa0c55ad015", "Send •••"),
            ("PASSWORD=hunter two", "PASSWORD=••• two"),
            ("token:abc", "token:•••"),
            ("Log in with password: rahasia now", "Log in with password: ••• now"),
            ("mysql --password rahasia db", "mysql --password ••• db"),
            ("Try the password hunter2", "Try the password •••"),
            ("The password is hunter2", "The password is •••"),
            ("Reset password for the user", "Reset password for the user"),
            ("Kata sandi: rahasia", "Kata sandi: •••"),
            ("a\n  b", "a b"),
        ] {
            assert_eq!(scrub(text), shown);
        }
        let header = scrub("Authorization: Bearer abcdef");
        assert!(!header.contains("abcdef"), "{header}");
        assert_eq!(scrub(&"word ".repeat(40)).chars().count(), MAX_WORDS);
    }

    const HOUR: Duration = Duration::from_secs(3600);

    fn call<'a>(id: &'a str, target: &'a str) -> Call<'a> {
        Call { id, agent: "", target }
    }

    fn kind(b: &Board) -> Option<Kind> {
        b.shown().map(|a| a.kind)
    }

    fn read() -> Activity {
        of_tool("Read", &json!({"file_path":"a.rs"}))
    }

    #[test]
    fn a_tool_is_held_then_the_session_thinks() {
        let (t0, mut b) = (Instant::now(), Board::default());
        assert_eq!(kind(&b), None);
        b.turn("p", "a", t0);
        assert_eq!(kind(&b), Some(Kind::Thinking));
        b.tool_started("p", "a", &call("1", "x"), read(), t0);
        b.tool_started("p", "a", &call("2", "y"), of_tool("Agent", &json!({})), t0);
        b.tool_ended("p", "a", &call("2", "y"), false, t0);
        assert_eq!(kind(&b), Some(Kind::Read), "the other tool still runs");
        b.tool_ended("p", "a", &call("1", "x"), false, t0);
        assert_eq!(kind(&b), Some(Kind::Read));
        assert_eq!(b.next_deadline(), Some(t0 + HOLD));
        b.tick(t0 + HOLD);
        assert_eq!(kind(&b), Some(Kind::Thinking));
        b.tool_started("p", "a", &call("3", "z"), read(), t0);
        b.tool_ended("p", "a", &call("3", "z"), true, t0);
        assert_eq!(b.shown().unwrap().short(), format!("{}: a.rs", t("Failed")));
        b.finished("p", "a", Some(HOLD), t0);
        assert_eq!(kind(&b), Some(Kind::Done));
        assert!(!b.busy());
        b.tick(t0 + HOLD);
        assert_eq!(kind(&b), None);
    }

    #[test]
    fn the_session_that_needs_attention_most_is_shown() {
        let (t0, mut b) = (Instant::now(), Board::default());
        let at = |s: u64| t0 + Duration::from_secs(s);
        b.finished("p", "done", Some(HOUR), at(9));
        b.turn("p", "old", at(1));
        assert_eq!(kind(&b), Some(Kind::Thinking));
        b.turn("p", "new", at(2));
        b.tool_started("p", "new", &call("1", "x"), read(), at(2));
        b.tool_started("p", "old", &call("1", "x"), of_tool("Edit", &json!({})), at(3));
        assert_eq!(kind(&b), Some(Kind::Read), "busy sessions don't take turns");
        b.finished("q", "bad", None, at(4));
        assert_eq!(kind(&b), Some(Kind::Failed));
        b.asks("p", "old", "r", false, "", "x", false, at(5));
        assert_eq!(kind(&b), Some(Kind::Permission));
        b.answered("r");
        assert_eq!(kind(&b), Some(Kind::Failed));
        b.remove("q", "bad");
        assert_eq!(kind(&b), Some(Kind::Read));
        b.tick(at(3) + SILENT_TOOL + HOUR);
        assert_eq!(kind(&b), None, "silent sessions are over");
    }
}
