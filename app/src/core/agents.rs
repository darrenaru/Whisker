//! Hook and plugin installers for every agent other than Claude Code — port of
//! Coucou's agents.rs (MIT, see THIRD-PARTY-LICENSES.md). Each agent is a list of file edits
//! handed to config_file.rs, which applies the rules once for all of them.
//! What lives here is only *what* changes in each agent's config, and the
//! command line that starts the relay in the shell that agent uses.

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::core::config_file::{self, FileEdit, Plan};
use crate::core::install;
use crate::platform::win;

/// Marker that identifies a Whisker entry: the relay's file name.
const MARKER: &str = "whisker-hook";
/// Antigravity's PreToolUse waits for a click on the card: the decision timeout + 10 s.
const AGY_PRE_TOOL_TIMEOUT: u64 = 120;

// ── The relay command line ───────────────────────────────────────────────────

/// The shell an agent runs its hook commands through on Windows.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(clippy::enum_variant_names)] // PowerShell is its name
pub enum Shell {
    /// Git Bash.
    Sh,
    /// `powershell -Command` (Gemini CLI, Copilot CLI's `powershell` field).
    PowerShell,
    /// `cmd /C`, or a process started directly (Codex, Cursor, Antigravity, Muse).
    Cmd,
}

pub struct Relay {
    pub exe: String,
}

impl Relay {
    pub fn current() -> Self {
        Self { exe: install::hook_exe_path().to_string_lossy().to_string() }
    }

    /// The relay followed by `args`, as one command line for `shell`.
    pub fn command(&self, shell: Shell, args: &str) -> String {
        let exe = match shell {
            Shell::Sh => format!("\"{}\"", self.exe.replace('\\', "/")),
            // A quoted string alone is an expression in PowerShell: `&` runs it.
            Shell::PowerShell => format!("& '{}'", self.exe.replace('\'', "''")),
            // A plain path goes unquoted so it also works if the agent turns
            // out to use PowerShell.
            Shell::Cmd if is_plain(&self.exe) => self.exe.clone(),
            Shell::Cmd => format!("\"{}\"", self.exe),
        };
        format!("{exe} {args}")
    }
}

fn is_plain(path: &str) -> bool {
    path.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '\\' | ':' | '.' | '_' | '-'))
}

// ── Agents ───────────────────────────────────────────────────────────────────

type JsonChange = Box<dyn Fn(&Value) -> Result<Option<Value>, String>>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Agent {
    Gemini,
    Antigravity,
    Cursor,
    Codex,
    Copilot,
    Muse,
    OpenCode,
    Amp,
    Hermes,
}

impl Agent {
    pub const ALL: &'static [Agent] = &[
        Agent::Codex,
        Agent::Copilot,
        Agent::Muse,
        Agent::Gemini,
        Agent::Antigravity,
        Agent::Cursor,
        Agent::OpenCode,
        Agent::Amp,
        Agent::Hermes,
    ];

    /// The `--agent` name; the pill is `agent_<id>`.
    pub fn id(self) -> &'static str {
        match self {
            Agent::Gemini => "gemini",
            Agent::Antigravity => "antigravity",
            Agent::Cursor => "cursor",
            Agent::Codex => "codex",
            Agent::Copilot => "copilot",
            Agent::Muse => "muse",
            Agent::OpenCode => "opencode",
            Agent::Amp => "amp",
            Agent::Hermes => "hermes",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Agent::Gemini => "Gemini CLI",
            Agent::Antigravity => "Antigravity",
            Agent::Cursor => "Cursor Agent",
            Agent::Codex => "Codex",
            Agent::Copilot => "GitHub Copilot CLI",
            Agent::Muse => "Muse Code",
            Agent::OpenCode => "OpenCode",
            Agent::Amp => "Amp",
            Agent::Hermes => "Hermes Agent",
        }
    }

    /// What to do once the file is written.
    pub fn note(self) -> &'static str {
        match self {
            Agent::Gemini => "Start a new Gemini CLI session to pick the hooks up.",
            Agent::Antigravity => "Start a new Antigravity conversation to pick the hooks up.",
            Agent::Cursor => "Restart Cursor to pick the hooks up.",
            Agent::Codex => "Codex runs new hooks only once you trust them: start Codex and review them once with /hooks.",
            Agent::Copilot => "Start a new Copilot CLI session to pick the hooks up.",
            Agent::Muse => "Start a new Muse Code session to pick the hooks up.",
            Agent::OpenCode => "Restart OpenCode to load the plugin.",
            Agent::Amp => "Restart Amp to load the plugin.",
            Agent::Hermes => "Turn it on once with `hermes plugins enable whisker`, then start a new Hermes session.",
        }
    }

    /// The files this agent's install touches, under `home`.
    pub fn files(self, home: &Path) -> Vec<PathBuf> {
        match self {
            Agent::Gemini => vec![home.join(".gemini").join("settings.json")],
            Agent::Antigravity => vec![home.join(".gemini").join("config").join("hooks.json")],
            Agent::Cursor => vec![home.join(".cursor").join("hooks.json")],
            Agent::Codex => vec![home.join(".codex").join("hooks.json")],
            Agent::Copilot => vec![home.join(".copilot").join("hooks").join("whisker.json")],
            Agent::Muse => vec![home.join(".config").join("muse").join("settings.json")],
            // OpenCode and Amp read ~/.config on Windows too.
            Agent::OpenCode => vec![home.join(".config").join("opencode").join("plugins").join("whisker.js")],
            Agent::Amp => vec![home.join(".config").join("amp").join("plugins").join("whisker.ts")],
            Agent::Hermes => {
                let dir = home.join(".hermes").join("plugins").join("whisker");
                vec![dir.join("__init__.py"), dir.join("plugin.yaml")]
            }
        }
    }

    /// The edits that install (or remove) Whisker for this agent.
    fn edits(self, home: &Path, relay: &Relay, install: bool) -> Vec<FileEdit> {
        let files = self.files(home);
        if let Some(contents) = self.plugin(relay) {
            return files.into_iter().zip(contents).map(|(path, text)| plugin_edit(path, text, install)).collect();
        }
        let path = files[0].clone();
        let label = path.display().to_string();
        vec![FileEdit { path, edit: config_file::json_edit(label, self.json_change(relay, install)) }]
    }

    /// For an agent that loads a plugin rather than running hook commands, the
    /// contents of each of its files (same order as `files`).
    fn plugin(self, relay: &Relay) -> Option<Vec<String>> {
        // A JSON string is also a valid JavaScript, TypeScript and Python one.
        let hook = serde_json::to_string(&relay.exe).unwrap_or_default();
        match self {
            Agent::OpenCode => Some(vec![OPENCODE_PLUGIN.replace("{HOOK}", &hook)]),
            Agent::Amp => Some(vec![AMP_PLUGIN.replace("{HOOK}", &hook)]),
            Agent::Hermes => Some(vec![HERMES_PLUGIN.replace("{HOOK}", &hook), HERMES_PLUGIN_YAML.to_string()]),
            _ => None,
        }
    }

    /// The change to this agent's JSON config: the new object, or `None` to
    /// remove a file that is Whisker's alone. Command lines are built up front.
    fn json_change(self, relay: &Relay, install: bool) -> JsonChange {
        match (self, install) {
            (Agent::Gemini, false) => Box::new(|v| groups_uninstall(v, "gemini").map(Some)),
            (Agent::Gemini, true) => {
                let commands: Vec<(String, String, u64)> = GEMINI_EVENTS
                    .iter()
                    .map(|(event, said, timeout)| {
                        (event.to_string(), relay.command(Shell::PowerShell, &format!("--agent gemini {said}")), *timeout)
                    })
                    .collect();
                Box::new(move |v| gemini_install(v, &commands).map(Some))
            }
            (Agent::Antigravity, false) => Box::new(|v| antigravity_uninstall(v).map(Some)),
            (Agent::Antigravity, true) => {
                let block = antigravity_block(relay);
                Box::new(move |v| antigravity_install(v, &block).map(Some))
            }
            (Agent::Cursor, false) => Box::new(|v| groups_uninstall(v, "cursor").map(Some)),
            (Agent::Cursor, true) => {
                let command = relay.command(Shell::Cmd, "--agent cursor");
                Box::new(move |v| cursor_install(v, &command).map(Some))
            }
            (Agent::Codex, false) => Box::new(|v| groups_uninstall(v, "codex").map(Some)),
            (Agent::Codex, true) => {
                let command = relay.command(Shell::Cmd, "--agent codex");
                Box::new(move |v| codex_install(v, &command).map(Some))
            }
            (Agent::Copilot, false) => Box::new(copilot_uninstall),
            (Agent::Copilot, true) => {
                let entries: Vec<(String, Value)> =
                    COPILOT_EVENTS.iter().map(|(event, timeout)| (event.to_string(), copilot_entry(relay, event, *timeout))).collect();
                Box::new(move |v| copilot_install(v, &entries).map(Some))
            }
            (Agent::Muse, false) => Box::new(|v| groups_uninstall(v, "muse").map(Some)),
            (Agent::Muse, true) => {
                let commands: Vec<(String, String, u64)> = MUSE_EVENTS
                    .iter()
                    .map(|(event, seconds)| {
                        (event.to_string(), relay.command(Shell::Cmd, &format!("--agent muse {event}")), seconds * 1000)
                    })
                    .collect();
                Box::new(move |v| muse_install(v, &commands).map(Some))
            }
            (Agent::OpenCode | Agent::Amp | Agent::Hermes, _) => {
                Box::new(|_| Err("This agent takes a plugin, not hook entries.".to_string()))
            }
        }
    }

    /// True when the agent's config already routes to Whisker. Never fails: a
    /// file that cannot be read reads as "not installed".
    pub fn installed(self, home: &Path) -> bool {
        let files = self.files(home);
        if matches!(self, Agent::OpenCode | Agent::Amp | Agent::Hermes) {
            return std::fs::read_to_string(&files[0]).is_ok_and(|text| is_our_plugin(&text));
        }
        let json = || {
            std::fs::read_to_string(&files[0])
                .ok()
                .and_then(|t| config_file::parse_json(Some(t.trim_start_matches('\u{feff}')), "").ok())
                .unwrap_or(Value::Null)
        };
        match self {
            Agent::Antigravity => json().get("whisker").is_some_and(antigravity_is_ours),
            Agent::Copilot => json()
                .get("hooks")
                .and_then(Value::as_object)
                .is_some_and(|h| h.values().filter_map(Value::as_array).flatten().any(copilot_entry_is_ours)),
            _ => groups_have_ours(&json(), self.id()),
        }
    }
}

// ── Public API ───────────────────────────────────────────────────────────────

pub fn preview(agent: Agent, install: bool) -> Result<Plan, String> {
    config_file::preview(&agent.edits(&win::home_dir(), &Relay::current(), install))
}

/// Only ever called after an explicit click. Returns the backups taken.
pub fn apply(agent: Agent, install: bool, fingerprint: &str) -> Result<Vec<PathBuf>, String> {
    apply_in(agent, &win::home_dir(), &Relay::current(), install, fingerprint)
}

fn apply_in(agent: Agent, home: &Path, relay: &Relay, install: bool, fingerprint: &str) -> Result<Vec<PathBuf>, String> {
    let mut backups = config_file::apply(&agent.edits(home, relay, install), fingerprint)?;
    // Hermes loads every folder under plugins/: the `whisker` one goes too, so
    // its backups move up next to it first.
    if agent == Agent::Hermes && !install {
        if let Some(dir) = agent.files(home)[0].parent() {
            for b in backups.iter_mut() {
                if let (Some(up), Some(name)) = (dir.parent(), b.file_name()) {
                    let moved = up.join(format!("whisker-{}", name.to_string_lossy()));
                    if std::fs::rename(&*b, &moved).is_ok() {
                        *b = moved;
                    }
                }
            }
            let _ = std::fs::remove_dir(dir);
        }
    }
    Ok(backups)
}

// ── Shared JSON helpers ──────────────────────────────────────────────────────

fn unexpected(what: &str) -> String {
    format!("{what} has an unexpected type — Whisker has not touched it.")
}

fn object_at(root: &Map<String, Value>, key: &str) -> Result<Map<String, Value>, String> {
    match root.get(key) {
        None => Ok(Map::new()),
        Some(Value::Object(m)) => Ok(m.clone()),
        Some(_) => Err(unexpected(&format!("\"{key}\""))),
    }
}

fn list_at(hooks: &Map<String, Value>, event: &str) -> Result<Vec<Value>, String> {
    match hooks.get(event) {
        None => Ok(Vec::new()),
        Some(Value::Array(list)) => Ok(list.clone()),
        Some(_) => Err(unexpected(&format!("\"hooks\".\"{event}\""))),
    }
}

/// A command line written by Whisker for `agent`.
fn is_our_command(command: Option<&Value>, agent: &str) -> bool {
    command.and_then(Value::as_str).is_some_and(|c| c.contains(MARKER) && c.contains(&format!("--agent {agent}")))
}

/// Claude-style groups (`{"matcher"?, "hooks": [{"command"}]}`, or a flat
/// `{"command"}`) without Whisker's entries for `agent`. A group left empty
/// goes; everything else stays exactly as it was.
fn without_ours_in_groups(groups: &[Value], agent: &str) -> Vec<Value> {
    groups
        .iter()
        .filter_map(|group| {
            if is_our_command(group.get("command"), agent) {
                return None;
            }
            let Some(inner) = group.get("hooks").and_then(Value::as_array) else {
                return Some(group.clone());
            };
            let kept: Vec<Value> = inner.iter().filter(|h| !is_our_command(h.get("command"), agent)).cloned().collect();
            if kept.len() == inner.len() {
                return Some(group.clone());
            }
            if kept.is_empty() {
                return None;
            }
            let mut group = group.clone();
            group["hooks"] = Value::Array(kept);
            Some(group)
        })
        .collect()
}

/// `root` with one Whisker group per event. Earlier Whisker entries for
/// `agent` are replaced; nobody else's are touched.
fn groups_install(root: &Value, agent: &str, events: impl IntoIterator<Item = (String, Value)>) -> Result<Map<String, Value>, String> {
    let mut root = root.as_object().cloned().unwrap_or_default();
    let mut hooks = object_at(&root, "hooks")?;
    for (event, group) in events {
        let mut list = without_ours_in_groups(&list_at(&hooks, &event)?, agent);
        list.push(group);
        hooks.insert(event, Value::Array(list));
    }
    root.insert("hooks".into(), Value::Object(hooks));
    Ok(root)
}

/// `root` without any Whisker group for `agent`; an event left empty goes, and
/// so does `hooks` when nothing is left in it.
fn groups_uninstall(root: &Value, agent: &str) -> Result<Value, String> {
    let mut root = root.as_object().cloned().unwrap_or_default();
    if !root.contains_key("hooks") {
        return Ok(Value::Object(root));
    }
    let mut out = Map::new();
    for (event, value) in object_at(&root, "hooks")? {
        match value.as_array() {
            Some(list) => {
                let kept = without_ours_in_groups(list, agent);
                if !kept.is_empty() {
                    out.insert(event, Value::Array(kept));
                }
            }
            None => {
                out.insert(event, value);
            }
        }
    }
    if out.is_empty() {
        root.remove("hooks");
    } else {
        root.insert("hooks".into(), Value::Object(out));
    }
    Ok(Value::Object(root))
}

fn groups_have_ours(root: &Value, agent: &str) -> bool {
    let ours = |group: &Value| {
        is_our_command(group.get("command"), agent)
            || group
                .get("hooks")
                .and_then(Value::as_array)
                .is_some_and(|inner| inner.iter().any(|h| is_our_command(h.get("command"), agent)))
    };
    root.get("hooks")
        .and_then(Value::as_object)
        .is_some_and(|hooks| hooks.values().filter_map(Value::as_array).flatten().any(ours))
}

// ── Gemini CLI — ~/.gemini/settings.json ─────────────────────────────────────
// Claude-style groups with a `*` matcher, timeouts in milliseconds, the event
// the relay should report on the command line. AfterModel is left out: it
// fires on every response chunk.

const GEMINI_EVENTS: &[(&str, &str, u64)] = &[
    ("SessionStart", "SessionStart", 10000),
    ("SessionEnd", "SessionEnd", 10000),
    ("BeforeTool", "PreToolUse", 5000),
    ("AfterTool", "PostToolUse", 5000),
    ("BeforeAgent", "UserPromptSubmit", 5000),
    ("AfterAgent", "Stop", 5000),
];

fn gemini_install(root: &Value, commands: &[(String, String, u64)]) -> Result<Value, String> {
    let events = commands.iter().map(|(event, command, timeout)| {
        (event.clone(), json!({ "matcher": "*", "hooks": [{ "type": "command", "command": command, "timeout": timeout }] }))
    });
    groups_install(root, "gemini", events).map(Value::Object)
}

// ── Antigravity — ~/.gemini/config/hooks.json ────────────────────────────────
// Named groups at the top level; Whisker's is `whisker`. Tool events take
// matcher groups, lifecycle events take handlers directly; timeouts in seconds.

const ANTIGRAVITY_TOOL_EVENTS: &[&str] = &["PreToolUse", "PostToolUse"];
const ANTIGRAVITY_LIFECYCLE_EVENTS: &[&str] = &["PreInvocation", "PostInvocation", "Stop"];

fn antigravity_block(relay: &Relay) -> Value {
    let handler = |event: &str| {
        let timeout = if event == "PreToolUse" { AGY_PRE_TOOL_TIMEOUT } else { 10 };
        json!({ "type": "command", "command": relay.command(Shell::Cmd, &format!("--agent antigravity {event}")), "timeout": timeout })
    };
    let mut block = Map::new();
    for event in ANTIGRAVITY_TOOL_EVENTS {
        block.insert((*event).into(), json!([{ "matcher": "*", "hooks": [handler(event)] }]));
    }
    for event in ANTIGRAVITY_LIFECYCLE_EVENTS {
        block.insert((*event).into(), json!([handler(event)]));
    }
    Value::Object(block)
}

fn antigravity_is_ours(group: &Value) -> bool {
    let text = group.to_string();
    text.contains(MARKER) && text.contains("--agent antigravity")
}

fn antigravity_install(root: &Value, block: &Value) -> Result<Value, String> {
    let mut root = root.as_object().cloned().unwrap_or_default();
    if root.get("whisker").is_some_and(|g| !antigravity_is_ours(g)) {
        return Err("A hook group named \"whisker\" that Whisker did not write is already there — Whisker has not touched it.".into());
    }
    root.insert("whisker".into(), block.clone());
    Ok(Value::Object(root))
}

fn antigravity_uninstall(root: &Value) -> Result<Value, String> {
    let mut root = root.as_object().cloned().unwrap_or_default();
    if root.get("whisker").is_some_and(antigravity_is_ours) {
        root.remove("whisker");
    }
    Ok(Value::Object(root))
}

// ── Cursor Agent — ~/.cursor/hooks.json ──────────────────────────────────────
// `{"version": 1, "hooks": {"<event>": [{"command": …}]}}`, camelCase events.
// No permission is ever given on Cursor's behalf.

const CURSOR_EVENTS: &[&str] =
    &["sessionStart", "sessionEnd", "beforeSubmitPrompt", "preToolUse", "postToolUse", "postToolUseFailure", "stop"];

fn cursor_install(root: &Value, command: &str) -> Result<Value, String> {
    let events = CURSOR_EVENTS.iter().map(|e| (e.to_string(), json!({ "command": command })));
    let mut root = groups_install(root, "cursor", events)?;
    root.entry("version").or_insert(json!(1));
    Ok(Value::Object(root))
}

// ── Codex — ~/.codex/hooks.json ──────────────────────────────────────────────
// Claude-style groups without a matcher, timeouts in seconds. PermissionRequest
// waits for the island (120 s, with a status line in Codex meanwhile). Codex
// runs hooks only once the user has trusted them with /hooks.

const CODEX_EVENTS: &[(&str, u64)] = &[
    ("SessionStart", 10),
    ("UserPromptSubmit", 10),
    ("PreToolUse", 10),
    ("PermissionRequest", 120),
    ("PostToolUse", 10),
    ("Stop", 10),
    ("SubagentStart", 10),
    ("SubagentStop", 10),
    ("Interrupt", 3),
    ("SessionEnd", 3),
];

const CODEX_WAITING: &str = "Waiting for your answer in the island (Whisker)";

fn codex_install(root: &Value, command: &str) -> Result<Value, String> {
    let events = CODEX_EVENTS.iter().map(|(event, timeout)| {
        let mut hook = json!({ "type": "command", "command": command, "timeout": timeout });
        if *event == "PermissionRequest" {
            hook["statusMessage"] = json!(CODEX_WAITING);
        }
        (event.to_string(), json!({ "hooks": [hook] }))
    });
    groups_install(root, "codex", events).map(Value::Object)
}

// ── GitHub Copilot CLI — ~/.copilot/hooks/whisker.json ───────────────────────
// A file of Whisker's own: camelCase events, each entry with `bash` and
// `powershell` (Copilot runs the latter on Windows). The event goes on the
// command line. Removing the last of Whisker's entries removes the file.

const COPILOT_EVENTS: &[(&str, u64)] = &[
    ("sessionStart", 10),
    ("userPromptSubmitted", 10),
    ("preToolUse", 10),
    ("permissionRequest", 120),
    ("postToolUse", 10),
    ("agentStop", 10),
    ("sessionEnd", 3),
    ("notification", 10),
];

fn copilot_entry(relay: &Relay, event: &str, timeout: u64) -> Value {
    let args = format!("--agent copilot {event}");
    json!({
        "type": "command",
        "bash": relay.command(Shell::Sh, &args),
        "powershell": relay.command(Shell::PowerShell, &args),
        "timeoutSec": timeout,
    })
}

fn copilot_entry_is_ours(entry: &Value) -> bool {
    ["bash", "powershell", "command"].iter().any(|k| is_our_command(entry.get(*k), "copilot"))
}

fn copilot_install(root: &Value, entries: &[(String, Value)]) -> Result<Value, String> {
    let mut root = root.as_object().cloned().unwrap_or_default();
    let mut hooks = object_at(&root, "hooks")?;
    for (event, entry) in entries {
        let mut list = list_at(&hooks, event)?;
        list.retain(|e| !copilot_entry_is_ours(e));
        list.push(entry.clone());
        hooks.insert(event.clone(), Value::Array(list));
    }
    root.insert("hooks".into(), Value::Object(hooks));
    root.insert("version".into(), json!(1));
    Ok(Value::Object(root))
}

fn copilot_uninstall(root: &Value) -> Result<Option<Value>, String> {
    let mut root = root.as_object().cloned().unwrap_or_default();
    if root.contains_key("hooks") {
        let mut hooks = object_at(&root, "hooks")?;
        for list in hooks.values_mut() {
            if let Value::Array(entries) = list {
                entries.retain(|e| !copilot_entry_is_ours(e));
            }
        }
        hooks.retain(|_, v| !v.as_array().is_some_and(Vec::is_empty));
        if hooks.is_empty() {
            root.remove("hooks");
        } else {
            root.insert("hooks".into(), Value::Object(hooks));
        }
    }
    // Nothing of anyone else's left: the file was Whisker's, and goes.
    if root.keys().all(|k| k == "version") {
        return Ok(None);
    }
    Ok(Some(Value::Object(root)))
}

// ── Muse Code — ~/.config/muse/settings.json ─────────────────────────────────
// Claude-style groups with a `*` matcher, timeouts in milliseconds.

const MUSE_EVENTS: &[(&str, u64)] = &[
    ("SessionStart", 10),
    ("UserPromptSubmit", 5),
    ("PreToolUse", 5),
    ("PermissionRequest", 120),
    ("PostToolUse", 5),
    ("Stop", 5),
    ("SessionEnd", 3),
];

fn muse_install(root: &Value, commands: &[(String, String, u64)]) -> Result<Value, String> {
    let fresh = root.as_object().is_none_or(Map::is_empty);
    let events = commands.iter().map(|(event, command, timeout)| {
        (event.clone(), json!({ "matcher": "*", "hooks": [{ "type": "command", "command": command, "timeout": timeout }] }))
    });
    let mut root = groups_install(root, "muse", events)?;
    if fresh {
        root.insert("schema_version".into(), json!(1));
    }
    Ok(Value::Object(root))
}

// ── Plugins: OpenCode, Amp, Hermes ───────────────────────────────────────────
// These agents load code rather than run hook commands. The plugins start the
// relay itself, with no shell in between, fire-and-forget: the agent never
// waits on Whisker (OpenCode's permission.ask excepted), and if Whisker is
// closed nothing happens.

/// Every plugin file Whisker writes says so; only such a file is replaced or removed.
const GENERATED: &str = "generated by Whisker";

fn is_our_plugin(text: &str) -> bool {
    text.contains(GENERATED)
}

fn plugin_edit(path: PathBuf, content: String, install: bool) -> FileEdit {
    let name = path.display().to_string();
    let edit: config_file::Edit = Box::new(move |current| match (install, current) {
        (_, Some(text)) if !is_our_plugin(text) => Err(format!("{name} wasn't written by Whisker — Whisker has not touched it.")),
        (true, _) => Ok(Some(content.clone())),
        (false, _) => Ok(None),
    });
    FileEdit { path, edit }
}

const OPENCODE_PLUGIN: &str = include_str!("plugins/opencode.js");
const AMP_PLUGIN: &str = include_str!("plugins/amp.ts");
const HERMES_PLUGIN: &str = include_str!("plugins/hermes.py");
const HERMES_PLUGIN_YAML: &str = "name: whisker\nversion: \"1.0\"\ndescription: Whisker island integration — generated by Whisker\n";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config_file::tests::scratch;

    const WIN: &str = r"C:\Users\me\AppData\Local\Whisker\bin\whisker-hook.exe";
    const WIN_SPACE: &str = r"C:\Users\Jane O'Neil\AppData\Local\Whisker\bin\whisker-hook.exe";

    fn relay() -> Relay {
        Relay { exe: WIN.into() }
    }

    fn read_json(path: &Path) -> Value {
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    /// Installs then removes `agent` in a fresh home holding `existing` in its
    /// first file: (installed file, file after removal).
    fn round_trip(agent: Agent, existing: Option<&str>) -> (Value, Option<Value>) {
        static RUN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let run = RUN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let home = scratch(&format!("agent-{}-{run}", agent.id()));
        let file = agent.files(&home)[0].clone();
        if let Some(text) = existing {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, text).unwrap();
        }
        let plan = config_file::preview(&agent.edits(&home, &relay(), true)).unwrap();
        assert!(plan.diff.contains(MARKER), "{}", plan.diff);
        apply_in(agent, &home, &relay(), true, &plan.fingerprint).unwrap();
        assert!(agent.installed(&home), "{agent:?} should read as installed");
        let installed = read_json(&file);
        let plan = config_file::preview(&agent.edits(&home, &relay(), false)).unwrap();
        apply_in(agent, &home, &relay(), false, &plan.fingerprint).unwrap();
        assert!(!agent.installed(&home), "{agent:?} should read as removed");
        (installed, file.exists().then(|| read_json(&file)))
    }

    #[test]
    fn the_command_is_quoted_for_the_shell_that_runs_it() {
        let w = relay();
        assert_eq!(w.command(Shell::Sh, "Stop"), "\"C:/Users/me/AppData/Local/Whisker/bin/whisker-hook.exe\" Stop");
        assert_eq!(w.command(Shell::PowerShell, "--agent gemini Stop"), format!("& '{WIN}' --agent gemini Stop"));
        assert_eq!(w.command(Shell::Cmd, "--agent cursor"), format!("{WIN} --agent cursor"));
        let spaced = Relay { exe: WIN_SPACE.into() };
        assert_eq!(spaced.command(Shell::Cmd, "x"), format!("\"{WIN_SPACE}\" x"));
        assert_eq!(
            spaced.command(Shell::PowerShell, "x"),
            r"& 'C:\Users\Jane O''Neil\AppData\Local\Whisker\bin\whisker-hook.exe' x"
        );
    }

    #[test]
    fn json_agents_keep_other_entries_and_come_out_clean() {
        let other = r#"{"theme":"dark","hooks":{"Stop":[{"hooks":[{"type":"command","command":"notify done"}]}]}}"#;
        for agent in [Agent::Gemini, Agent::Codex, Agent::Muse] {
            let (on, off) = round_trip(agent, Some(other));
            assert_eq!(on["theme"], "dark");
            assert_eq!(on["hooks"]["Stop"][0]["hooks"][0]["command"], "notify done", "{agent:?}");
            assert_eq!(off.unwrap(), serde_json::from_str::<Value>(other).unwrap(), "{agent:?}");
        }
    }

    #[test]
    fn codex_waits_for_the_island_on_permissions() {
        let (on, _) = round_trip(Agent::Codex, None);
        let hook = &on["hooks"]["PermissionRequest"][0]["hooks"][0];
        assert_eq!(hook["timeout"], 120);
        assert_eq!(hook["statusMessage"], CODEX_WAITING);
    }

    #[test]
    fn cursor_and_copilot_files() {
        let (on, off) = round_trip(Agent::Cursor, None);
        assert_eq!(on["version"], 1);
        assert_eq!(off.unwrap(), json!({"version": 1}));
        let (on, off) = round_trip(Agent::Copilot, None);
        assert!(on["hooks"]["permissionRequest"][0]["powershell"].as_str().unwrap().contains("--agent copilot"));
        assert!(off.is_none(), "Whisker's own file goes");
    }

    #[test]
    fn antigravity_group_is_ours_alone() {
        let (on, off) = round_trip(Agent::Antigravity, Some(r#"{"mine":{"Stop":[]}}"#));
        assert_eq!(on["whisker"]["PreToolUse"][0]["hooks"][0]["timeout"], AGY_PRE_TOOL_TIMEOUT);
        assert_eq!(off.unwrap(), json!({"mine":{"Stop":[]}}));
        let foreign = json!({"whisker": {"Stop": [{"command": "other"}]}});
        assert!(antigravity_install(&foreign, &antigravity_block(&relay())).is_err());
    }

    #[test]
    fn plugins_are_written_and_removed_only_when_ours() {
        let home = scratch("agent-plugins");
        for agent in [Agent::OpenCode, Agent::Amp, Agent::Hermes] {
            let plan = config_file::preview(&agent.edits(&home, &relay(), true)).unwrap();
            apply_in(agent, &home, &relay(), true, &plan.fingerprint).unwrap();
            assert!(agent.installed(&home), "{agent:?}");
            let text = std::fs::read_to_string(&agent.files(&home)[0]).unwrap();
            assert!(text.contains("whisker-hook.exe") && !text.contains("{HOOK}"), "{agent:?}");
            let plan = config_file::preview(&agent.edits(&home, &relay(), false)).unwrap();
            apply_in(agent, &home, &relay(), false, &plan.fingerprint).unwrap();
            assert!(!agent.files(&home)[0].exists(), "{agent:?}");
        }
        assert!(!home.join(".hermes/plugins/whisker").exists());
        let kept = std::fs::read_dir(home.join(".hermes/plugins")).unwrap().count();
        assert_eq!(kept, 2, "both Hermes backups are kept beside the folder");
        let mine = Agent::OpenCode.files(&home)[0].clone();
        std::fs::create_dir_all(mine.parent().unwrap()).unwrap();
        std::fs::write(&mine, "// my own plugin").unwrap();
        assert!(config_file::preview(&Agent::OpenCode.edits(&home, &relay(), true)).is_err());
    }
}
