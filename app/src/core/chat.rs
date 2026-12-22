//! The chat in the island, whoever answers it — port of Coucou's chat.rs,
//! claude.rs, claude_code.rs, openai_compat.rs and local_chat.rs (MIT, see
//! THIRD-PARTY-LICENSES.md), on WinHTTP and without streaming.
//!
//! The conversation is kept twice: in the wire format of the provider that
//! answered last (Claude's carries thinking and web search blocks no other
//! provider would understand, and must be sent back unchanged), and as plain
//! text turns. Switching provider rebuilds the history from the plain turns.
//!
//! A turn runs on a worker thread (`run_turn`, blocking); the UI thread only
//! begins it and commits the result, so the island never waits on the network.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

use crate::core::settings::Settings;
use crate::platform::{http, secrets, win};

pub const ANTHROPIC: &str = "anthropic";
const ANTHROPIC_URL: &str = "https://api.anthropic.com/v1/messages";
const ANTHROPIC_VERSION: &str = "2026-10-21";
/// On a policy decline the API retries on a fallback model inside the same call.
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
pub const DEFAULT_MODEL: &str = "claude-opus-5-5";
const MAX_TOKENS: u32 = 16000;
/// Text and code files are inlined up to this size.
const MAX_INLINE_TEXT: u64 = 200_000;
/// Images go inline (base64) up to this size.
const MAX_IMAGE: u64 = 5_000_000;
const TURN_TIMEOUT: Duration = Duration::from_secs(180);
/// Resumes of a turn the server paused (web search loop) before giving up.
const MAX_RESUMES: usize = 5;

/// A provider speaking OpenAI's chat completions.
pub struct Compat {
    pub id: &'static str,
    pub name: &'static str,
    pub base_url: &'static str,
    pub key: Option<&'static str>,
    pub default_model: &'static str,
    pub max_tokens_field: &'static str,
}

/// Every provider but Claude. The local servers' addresses come from the settings.
pub const COMPAT: &[Compat] = &[
    Compat { id: "openai", name: "OpenAI", base_url: "https://api.openai.com/v1", key: Some(secrets::OPENAI), default_model: "gpt-4o", max_tokens_field: "max_completion_tokens" },
    Compat { id: "google", name: "Google AI", base_url: "https://generativelanguage.googleapis.com/v1beta/openai", key: Some(secrets::GOOGLE), default_model: "gemini-2.0-flash", max_tokens_field: "max_tokens" },
    Compat { id: "openrouter", name: "OpenRouter", base_url: "https://openrouter.ai/api/v1", key: Some(secrets::OPENROUTER), default_model: "openrouter/auto", max_tokens_field: "max_tokens" },
    Compat { id: "deepseek", name: "DeepSeek", base_url: "https://api.deepseek.com", key: Some(secrets::DEEPSEEK), default_model: "deepseek-chat", max_tokens_field: "max_tokens" },
    Compat { id: "ollama", name: "Ollama", base_url: "", key: None, default_model: "", max_tokens_field: "max_tokens" },
    Compat { id: "lmstudio", name: "LM Studio", base_url: "", key: None, default_model: "", max_tokens_field: "max_tokens" },
];

pub fn compat(id: &str) -> Option<&'static Compat> {
    COMPAT.iter().find(|c| c.id == id)
}

/// The provider chosen in Settings (Claude until another one is).
pub fn provider_of(settings: &Settings) -> &str {
    if settings.chat_provider.is_empty() { ANTHROPIC } else { &settings.chat_provider }
}

/// Where a provider's key is kept (None: it needs none).
pub fn secret_of(provider: &str) -> Option<&'static str> {
    if provider == ANTHROPIC { Some(secrets::ANTHROPIC) } else { compat(provider).and_then(|c| c.key) }
}

/// Every provider id, in the order the settings show them.
pub fn providers() -> Vec<(&'static str, &'static str)> {
    let mut v = vec![(ANTHROPIC, "Claude")];
    v.extend(COMPAT.iter().map(|c| (c.id, c.name)));
    v
}

/// A file dropped on the island, riding along with the first question.
#[derive(Clone, Debug, PartialEq)]
pub struct FileContext {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Hash)]
pub enum Role {
    User,
    Assistant,
    /// An error shown in the conversation; never sent to a model.
    Note,
}

/// What the island shows.
#[derive(Clone, Debug)]
pub struct Shown {
    pub role: Role,
    pub text: String,
}

#[derive(Default)]
pub struct Conversation {
    /// Bumped by every reset, so an answer that lands after "New chat" is dropped.
    epoch: u64,
    owner: Option<String>,
    native: Vec<Value>,
    plain: Vec<Value>,
    /// Claude's code-execution container (web search's dynamic filtering).
    container: Option<String>,
    pub shown: Vec<Shown>,
    pub busy: bool,
    pub file: Option<FileContext>,
}

/// Everything a worker needs for one turn.
pub struct Turn {
    pub epoch: u64,
    pub provider: String,
    pub model: String,
    pub first: bool,
    pub history: Vec<Value>,
    /// The same turns as plain text (Claude Code reads these).
    pub plain: Vec<Value>,
    pub container: Option<String>,
    pub query: String,
    pub file: Option<FileContext>,
    pub ollama_url: String,
    pub lmstudio_url: String,
}

/// A finished turn, to record.
#[derive(Debug)]
pub struct Answer {
    pub provider: String,
    pub user: Value,
    /// One or more assistant messages (a paused turn adds one per resume).
    pub assistant: Vec<Value>,
    pub user_text: String,
    pub text: String,
    pub container: Option<String>,
}

impl Conversation {
    pub fn reset(&mut self) {
        *self = Conversation { epoch: self.epoch + 1, ..Default::default() };
    }

    /// Starts a turn: shows the question, converts the history if another
    /// provider answered before. `None` while a turn is still running.
    pub fn begin(&mut self, settings: &Settings, query: &str) -> Option<Turn> {
        let query = query.trim();
        if self.busy || query.is_empty() {
            return None;
        }
        let provider = provider_of(settings).to_string();
        if self.owner.as_deref() != Some(provider.as_str()) {
            self.native = self.plain.clone();
            self.owner = Some(provider.clone());
            self.container = None;
        }
        self.busy = true;
        self.shown.push(Shown { role: Role::User, text: query.to_string() });
        Some(Turn {
            epoch: self.epoch,
            model: model_for(settings, &provider),
            provider,
            first: self.plain.is_empty(),
            history: self.native.clone(),
            plain: self.plain.clone(),
            container: self.container.clone(),
            query: query.to_string(),
            file: self.file.clone(),
            ollama_url: settings.ollama_url.clone(),
            lmstudio_url: settings.lmstudio_url.clone(),
        })
    }

    /// Records a finished turn (only if nothing reset or switched meanwhile).
    pub fn finish(&mut self, epoch: u64, result: Result<Answer, String>) {
        if epoch != self.epoch {
            return;
        }
        self.busy = false;
        match result {
            Ok(a) if self.owner.as_deref() == Some(a.provider.as_str()) => {
                self.native.push(a.user);
                self.native.extend(a.assistant);
                self.plain.push(json!({ "role": "user", "content": a.user_text }));
                self.plain.push(json!({ "role": "assistant", "content": a.text }));
                if a.container.is_some() {
                    self.container = a.container;
                }
                self.shown.push(Shown { role: Role::Assistant, text: a.text });
            }
            Ok(_) => {}
            Err(e) => self.shown.push(Shown { role: Role::Note, text: e }),
        }
    }
}

/// The model chosen for `provider`, or its default.
pub fn model_for(settings: &Settings, provider: &str) -> String {
    if provider == ANTHROPIC {
        let m = settings.model.trim();
        return if m.is_empty() { DEFAULT_MODEL.into() } else { m.into() };
    }
    settings
        .chat_models
        .get(provider)
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty())
        .or_else(|| compat(provider).map(|c| c.default_model.to_string()))
        .unwrap_or_default()
}

/// Whisker's instructions.
pub fn system_prompt(web_search: bool) -> String {
    let abilities = if web_search {
        "You have web search access and can help with anything — research, coding, recommendations, questions."
    } else {
        "You can help with anything — research, coding, recommendations, questions. You have no web access: say so when something needs current information."
    };
    format!(
        "You are Whisker, a small cat who lives at the top of the user's screen and helps them while they work. {abilities} \
Respond in the user's language. Be complete but compact: the chat window is small. \
Use light Markdown when it helps: short paragraphs, bullet lists, **bold**, `inline code` and fenced code blocks. Avoid tables and big headings."
    )
}

fn plain_question(first: bool, file: Option<&FileContext>, query: &str) -> String {
    match file.filter(|_| first) {
        Some(f) => format!("File: {}\n\n{query}", f.name),
        None => query.to_string(),
    }
}

// ── Running a turn (worker thread) ──────────────────────────────────────────

pub fn run_turn(turn: Turn) -> Result<Answer, String> {
    if turn.provider == ANTHROPIC {
        return match secrets::get(secrets::ANTHROPIC) {
            Some(key) => anthropic_turn(&turn, &key),
            None => claude_code_turn(&turn),
        };
    }
    let c = compat(&turn.provider).ok_or_else(|| format!("Unknown chat provider: {}", turn.provider))?;
    compat_turn(&turn, c)
}

/// One list of content blocks for Claude: the file (first turn only), then the question.
fn anthropic_user(turn: &Turn) -> Value {
    let mut content = Vec::new();
    if let Some(f) = turn.file.as_ref().filter(|_| turn.first) {
        if let Some(block) = anthropic_file_block(&f.path) {
            content.push(block);
        }
        content.push(json!({ "type": "text", "text": format!("File: {}", f.name) }));
    }
    content.push(json!({ "type": "text", "text": turn.query }));
    json!({ "role": "user", "content": content })
}

fn ext_of(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

fn image_media(ext: &str) -> Option<&'static str> {
    match ext {
        "jpg" | "jpeg" => Some("image/jpeg"),
        "png" => Some("image/png"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

fn small_text(path: &Path) -> Option<String> {
    let len = std::fs::metadata(path).ok()?.len();
    if len > MAX_INLINE_TEXT {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

/// PDF → document block, image → image block, text → inline text.
fn anthropic_file_block(path: &Path) -> Option<Value> {
    let ext = ext_of(path);
    let typed = if ext == "pdf" { Some(("document", "application/pdf")) } else { image_media(&ext).map(|m| ("image", m)) };
    if let Some((kind, media)) = typed {
        if std::fs::metadata(path).ok()?.len() > 32_000_000 {
            return None;
        }
        let bytes = std::fs::read(path).ok()?;
        return Some(json!({ "type": kind, "source": { "type": "base64", "media_type": media, "data": base64(&bytes) } }));
    }
    small_text(path).map(|t| json!({ "type": "text", "text": format!("File contents:\n{t}") }))
}

pub fn anthropic_body(model: &str, history: &[Value], container: Option<&str>) -> Value {
    let mut body = json!({
        "model": model,
        "max_tokens": MAX_TOKENS,
        "system": system_prompt(true),
        "output_config": { "effort": "low" },
        "tools": [{ "type": "web_search_20260318", "name": "web_search", "max_uses": 5 }],
        "fallbacks": "default",
        "messages": history,
    });
    if let Some(c) = container {
        body["container"] = json!(c);
    }
    body
}

/// Every text block of an answer, joined as is (citations split sentences
/// across blocks), the whole trimmed.
pub fn response_text(content: &[Value]) -> Option<String> {
    let text: String = content
        .iter()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|b| b.get("text").and_then(Value::as_str))
        .collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn anthropic_turn(turn: &Turn, key: &str) -> Result<Answer, String> {
    let user = anthropic_user(turn);
    let mut messages = turn.history.clone();
    messages.push(user.clone());
    let mut container = turn.container.clone();
    let mut assistant = Vec::new();
    let headers = [("x-api-key", key), ("anthropic-version", ANTHROPIC_VERSION), ("anthropic-beta", FALLBACK_BETA)];
    for _ in 0..=MAX_RESUMES {
        let body = anthropic_body(&turn.model, &messages, container.as_deref());
        let r = http::post_json(ANTHROPIC_URL, &headers, &body, TURN_TIMEOUT).map_err(|e| format!("Claude API — {e}"))?;
        if let Some(id) = r.pointer("/container/id").and_then(Value::as_str) {
            container = Some(id.to_string());
        }
        let stop = r.get("stop_reason").and_then(Value::as_str).unwrap_or("");
        if stop == "refusal" {
            return Err(r.pointer("/stop_details/explanation").and_then(Value::as_str).unwrap_or("Claude declined this one.").to_string());
        }
        let blocks = r.get("content").and_then(Value::as_array).cloned().ok_or("Unexpected API response.")?;
        let message = json!({ "role": "assistant", "content": blocks });
        messages.push(message.clone());
        assistant.push(message);
        if stop == "pause_turn" {
            continue;
        }
        let all: Vec<Value> = assistant.iter().filter_map(|m| m["content"].as_array()).flatten().cloned().collect();
        let text = response_text(&all).ok_or("No response text.")?;
        return Ok(Answer {
            provider: turn.provider.clone(),
            user,
            assistant,
            user_text: plain_question(turn.first, turn.file.as_ref(), &turn.query),
            text,
            container,
        });
    }
    Err("Claude paused this answer too many times.".into())
}

// ── Claude Code (no API key) ────────────────────────────────────────────────
// `claude -p` signed in with the user's own account. Each run is kept apart
// from their sessions: no settings (so no hooks — Whisker's own would show the
// run as a session), no MCP, nothing saved, in an empty folder of Whisker's,
// and only the tools it is given: web search, plus reading the dropped file.

pub fn claude_code_exe() -> Option<PathBuf> {
    win::find_on_path("claude").or_else(|| Some(win::home_dir().join(".local").join("bin").join("claude.exe")).filter(|p| p.is_file()))
}

pub fn claude_code_args(model: &str, system: &str, tools: &[&str], read_dir: Option<&Path>) -> Vec<String> {
    let mut out: Vec<String> =
        ["-p", "--output-format", "json", "--model", model, "--system-prompt", system, "--tools"].iter().map(|s| s.to_string()).collect();
    out.push(tools.join(","));
    if !tools.is_empty() {
        out.push("--allowedTools".into());
        out.push(tools.join(","));
    }
    if let Some(dir) = read_dir {
        out.push("--add-dir".into());
        out.push(dir.display().to_string());
    }
    for flag in ["--setting-sources", "", "--strict-mcp-config", "--no-session-persistence", "--disable-slash-commands"] {
        out.push(flag.into());
    }
    out
}

/// The whole conversation as one prompt: earlier turns, the file, the question.
pub fn claude_code_prompt(history: &[Value], first: bool, file: Option<&FileContext>, query: &str) -> String {
    let mut out = String::new();
    if !history.is_empty() {
        out.push_str("The conversation so far:\n<conversation>\n");
        for turn in history {
            let role = turn.get("role").and_then(Value::as_str).unwrap_or("user");
            let text = turn.get("content").and_then(Value::as_str).unwrap_or("");
            out.push_str(&format!("<{role}>\n{text}\n</{role}>\n"));
        }
        out.push_str("</conversation>\n\nThe user's new message:\n");
    }
    if let Some(f) = file.filter(|_| first) {
        out.push_str(&format!("File: {} (read it at {})\n\n", f.name, f.path.display()));
    }
    out.push_str(query);
    out
}

fn claude_code_turn(turn: &Turn) -> Result<Answer, String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let exe = claude_code_exe().ok_or("No Claude API key, and Claude Code is not installed. Add a key in Settings → Chat.")?;
    let workdir = win::local_dir().join("relay");
    std::fs::create_dir_all(&workdir).map_err(|e| e.to_string())?;
    // A file is read with no web at all: a file written to steer the model
    // could otherwise send what it reads to a website.
    let reading = turn.file.as_ref().filter(|_| turn.first);
    let tools: &[&str] = if reading.is_some() { &["Read"] } else { &["WebSearch"] };
    let read_dir = reading.and_then(|f| f.path.parent().map(Path::to_path_buf));
    let args = claude_code_args(&turn.model, &system_prompt(reading.is_none()), tools, read_dir.as_deref());
    let prompt = claude_code_prompt(&turn.plain, turn.first, turn.file.as_ref(), &turn.query);

    let mut cmd = Command::new(&exe);
    cmd.args(&args).current_dir(&workdir).env_remove("CLAUDECODE").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    win::no_console(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| format!("Could not start Claude Code: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(prompt.as_bytes());
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let pid = child.id();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    let output = match rx.recv_timeout(TURN_TIMEOUT) {
        Ok(o) => o.map_err(|e| e.to_string())?,
        Err(_) => {
            let mut kill = Command::new("taskkill");
            kill.args(["/PID", &pid.to_string(), "/T", "/F"]);
            win::no_console(&mut kill);
            let _ = kill.status();
            return Err("Claude Code took too long to answer.".into());
        }
    };
    let text = parse_claude_code(&output.stdout).map_err(|err| {
        let stderr = String::from_utf8_lossy(&output.stderr);
        match stderr.trim().lines().last() {
            Some(detail) if !detail.is_empty() => format!("{err} ({detail})"),
            _ => err,
        }
    })?;
    let user_text = plain_question(turn.first, turn.file.as_ref(), &turn.query);
    Ok(Answer {
        provider: turn.provider.clone(),
        user: json!({ "role": "user", "content": user_text }),
        assistant: vec![json!({ "role": "assistant", "content": text })],
        user_text,
        text,
        container: None,
    })
}

pub fn parse_claude_code(stdout: &[u8]) -> Result<String, String> {
    let json: Value = serde_json::from_slice(stdout).map_err(|_| "Claude Code gave no answer.".to_string())?;
    let result = json.get("result").and_then(Value::as_str).unwrap_or("").trim();
    if json.get("is_error").and_then(Value::as_bool).unwrap_or(false) {
        return Err(if result.is_empty() { "Claude Code could not answer.".into() } else { result.to_string() });
    }
    if result.is_empty() {
        return Err("No response text.".into());
    }
    Ok(result.to_string())
}

// ── OpenAI-compatible providers and local servers ───────────────────────────

/// A local server's address as typed: scheme added, `/v1` and slashes trimmed.
pub fn server_base(raw: &str, fallback: &str) -> String {
    let raw = raw.trim();
    let raw = if raw.is_empty() { fallback } else { raw };
    let with_scheme = if raw.contains("://") { raw.to_string() } else { format!("http://{raw}") };
    let mut s = with_scheme.trim_end_matches('/').to_string();
    for suffix in ["/v1", "/api"] {
        if let Some(rest) = s.strip_suffix(suffix) {
            s = rest.trim_end_matches('/').to_string();
        }
    }
    s.replace("://localhost", "://127.0.0.1")
}

fn compat_base(turn: &Turn, c: &Compat) -> String {
    match c.id {
        "ollama" => server_base(&turn.ollama_url, "http://127.0.0.1:11434") + "/v1",
        "lmstudio" => server_base(&turn.lmstudio_url, "http://127.0.0.1:1234") + "/v1",
        _ => c.base_url.to_string(),
    }
}

/// The user's message: text (file contents inlined), or text and an image.
fn compat_user(turn: &Turn) -> Value {
    let mut prefix = String::new();
    let mut image = None;
    if let Some(f) = turn.file.as_ref().filter(|_| turn.first) {
        let ext = ext_of(&f.path);
        match image_media(&ext) {
            Some(media) if std::fs::metadata(&f.path).map(|m| m.len() <= MAX_IMAGE).unwrap_or(false) => {
                if let Ok(bytes) = std::fs::read(&f.path) {
                    image = Some(json!({ "type": "image_url", "image_url": { "url": format!("data:{media};base64,{}", base64(&bytes)) } }));
                }
                prefix = format!("File: {}\n\n", f.name);
            }
            _ => {
                prefix = match small_text(&f.path) {
                    Some(text) => format!("File: {}\nFile contents:\n{text}\n\n", f.name),
                    None => format!("File: {}\n\n", f.name),
                };
            }
        }
    }
    let text = format!("{prefix}{}", turn.query);
    match image {
        Some(img) => json!({ "role": "user", "content": [{ "type": "text", "text": text }, img] }),
        None => json!({ "role": "user", "content": text }),
    }
}

fn compat_turn(turn: &Turn, c: &Compat) -> Result<Answer, String> {
    let base = compat_base(turn, c);
    let key = match c.key {
        Some(k) => Some(secrets::get(k).ok_or_else(|| format!("No {} API key — add it in Settings → Chat.", c.name))?),
        None => None,
    };
    let auth = key.as_ref().map(|k| format!("Bearer {k}"));
    let headers: Vec<(&str, &str)> = auth.as_deref().map(|a| vec![("authorization", a)]).unwrap_or_default();
    let mut model = turn.model.clone();
    if model.is_empty() {
        // A local server with no model chosen: the first one it has loaded.
        let list = http::get_json(&format!("{base}/models"), &headers, Duration::from_secs(10)).map_err(|e| format!("{} — {e}", c.name))?;
        model = list.pointer("/data/0/id").and_then(Value::as_str).ok_or_else(|| format!("{} has no model loaded.", c.name))?.to_string();
    }
    let user = compat_user(turn);
    let mut messages = vec![json!({ "role": "system", "content": system_prompt(false) })];
    messages.extend(turn.history.iter().cloned());
    messages.push(user.clone());
    let mut body = json!({ "model": model, "messages": messages, "stream": false });
    body[c.max_tokens_field] = json!(4096);
    let r = http::post_json(&format!("{base}/chat/completions"), &headers, &body, TURN_TIMEOUT).map_err(|e| format!("{} — {e}", c.name))?;
    let text = r.pointer("/choices/0/message/content").and_then(Value::as_str).map(strip_think).unwrap_or_default();
    if text.is_empty() {
        return Err("No response text.".into());
    }
    Ok(Answer {
        provider: turn.provider.clone(),
        user,
        assistant: vec![json!({ "role": "assistant", "content": text })],
        user_text: plain_question(turn.first, turn.file.as_ref(), &turn.query),
        text,
        container: None,
    })
}

/// Local reasoning models put their thinking in `<think>…</think>`: not shown.
fn strip_think(s: &str) -> String {
    let mut out = s.to_string();
    while let (Some(a), Some(b)) = (out.find("<think>"), out.find("</think>")) {
        if b < a {
            break;
        }
        out.replace_range(a..b + "</think>".len(), "");
    }
    out.trim().to_string()
}

pub fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { TABLE[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[n as usize & 63] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(provider: &str, q: &str, a: &str) -> Answer {
        Answer {
            provider: provider.into(),
            user: json!({"role":"user","content":[{"type":"text","text":q}]}),
            assistant: vec![json!({"role":"assistant","content":[{"type":"thinking","thinking":"","signature":"s"},{"type":"text","text":a}]})],
            user_text: q.into(),
            text: a.into(),
            container: None,
        }
    }

    #[test]
    fn a_turn_is_recorded_only_once_it_succeeds_and_blocks_stay_with_their_provider() {
        let s = Settings::default();
        let mut c = Conversation::default();
        let t = c.begin(&s, "hi").unwrap();
        assert!(t.first && t.history.is_empty());
        assert!(c.begin(&s, "again").is_none(), "one turn at a time");
        c.finish(t.epoch, Err("offline".into()));
        assert_eq!(c.shown.last().unwrap().role, Role::Note);
        let t = c.begin(&s, "hi").unwrap();
        assert!(t.first, "a failed turn records nothing");
        c.finish(t.epoch, Ok(answer(ANTHROPIC, "hi", "hello")));
        let t2 = c.begin(&s, "more").unwrap();
        assert!(!t2.first);
        assert_eq!(t2.history.len(), 2);
        assert_eq!(t2.history[1]["content"][0]["type"], "thinking", "Claude's blocks go back unchanged");
        c.finish(t2.epoch, Err("x".into()));

        let other = Settings { chat_provider: "openai".into(), ..Default::default() };
        let t3 = c.begin(&other, "q").unwrap();
        assert_eq!(t3.history, vec![json!({"role":"user","content":"hi"}), json!({"role":"assistant","content":"hello"})]);
        assert!(!serde_json::to_string(&t3.history).unwrap().contains("thinking"));
    }

    #[test]
    fn an_answer_that_lands_after_a_reset_is_dropped() {
        let s = Settings::default();
        let mut c = Conversation::default();
        let t = c.begin(&s, "q").unwrap();
        c.reset();
        c.finish(t.epoch, Ok(answer(ANTHROPIC, "q", "a")));
        assert!(c.shown.is_empty() && !c.busy);
        assert!(c.begin(&s, "q").unwrap().first);
    }

    #[test]
    fn the_claude_request_has_the_current_api_shape() {
        let history = vec![json!({"role":"user","content":"a"})];
        let body = anthropic_body("claude-opus-5-5", &history, Some("cntr_1"));
        assert_eq!(body["model"], "claude-opus-5-5");
        assert_eq!(body["max_tokens"], MAX_TOKENS);
        assert_eq!(body["tools"][0]["type"], "web_search_20260318");
        assert_eq!(body["fallbacks"], "default");
        assert_eq!(body["output_config"]["effort"], "low");
        assert_eq!(body["container"], "cntr_1");
        assert!(body.get("thinking").is_none() && body.get("temperature").is_none());
        assert!(anthropic_body("m", &history, None).get("container").is_none());
    }

    #[test]
    fn every_text_block_is_kept_in_order() {
        let content = vec![
            json!({"type":"thinking","thinking":""}),
            json!({"type":"text","text":"Paris is the "}),
            json!({"type":"server_tool_use","id":"x","name":"web_search","input":{}}),
            json!({"type":"web_search_tool_result","tool_use_id":"x","content":[{"type":"web_search_result","text":"leak"}]}),
            json!({"type":"text","text":"capital."}),
        ];
        assert_eq!(response_text(&content).as_deref(), Some("Paris is the capital."));
        assert_eq!(response_text(&[json!({"type":"text","text":"  "})]), None);
    }

    #[test]
    fn claude_code_runs_isolated_and_its_answer_is_read() {
        let args = claude_code_args("claude-opus-5-5", "sys", &["WebSearch"], None);
        for f in ["-p", "--setting-sources", "--strict-mcp-config", "--no-session-persistence", "--disable-slash-commands"] {
            assert!(args.iter().any(|a| a == f), "{f}");
        }
        assert_eq!(args[args.iter().position(|a| a == "--tools").unwrap() + 1], "WebSearch");
        assert_eq!(parse_claude_code(br#"{"result":" Hi ","is_error":false}"#).unwrap(), "Hi");
        assert_eq!(parse_claude_code(br#"{"result":"Not logged in","is_error":true}"#).unwrap_err(), "Not logged in");
        assert!(parse_claude_code(b"oops").is_err());
        let p = claude_code_prompt(&[json!({"role":"user","content":"a"}), json!({"role":"assistant","content":"b"})], false, None, "c");
        assert!(p.contains("<user>\na\n</user>") && p.ends_with("The user's new message:\nc"));
    }

    #[test]
    fn local_addresses_are_cleaned_up_and_thinking_hidden() {
        assert_eq!(server_base("localhost:11434/v1/", ""), "http://127.0.0.1:11434");
        assert_eq!(server_base("", "http://127.0.0.1:1234"), "http://127.0.0.1:1234");
        assert_eq!(strip_think("<think>hmm</think>\nAnswer"), "Answer");
    }

    #[test]
    fn models_come_from_the_settings_or_the_default() {
        let mut s = Settings::default();
        assert_eq!(model_for(&s, ANTHROPIC), s.model);
        assert_eq!(model_for(&s, "openai"), "gpt-4o");
        assert_eq!(model_for(&s, "ollama"), "");
        s.chat_models.insert("ollama".into(), " llama3.2 ".into());
        assert_eq!(model_for(&s, "ollama"), "llama3.2");
    }

    #[test]
    fn base64_matches_rfc4648() {
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64(b"f"), "Zg==");
    }

    /// Live: one short turn through whichever path the settings pick (with no
    /// key stored, the user's own Claude Code). `cargo test -- --ignored live_`
    #[test]
    #[ignore]
    fn live_turn() {
        let mut c = Conversation::default();
        let t = c.begin(&Settings::default(), "Reply with just the word: meow").unwrap();
        let a = run_turn(t).expect("turn");
        eprintln!("{} answered: {}", a.provider, a.text);
        assert!(!a.text.trim().is_empty());
    }

    /// Live: one short turn through DeepSeek with the stored key.
    #[test]
    #[ignore]
    fn live_deepseek() {
        let mut c = Conversation::default();
        let s = Settings { chat_provider: "deepseek".into(), ..Settings::default() };
        let t = c.begin(&s, "Reply with just the word: meow").unwrap();
        let a = run_turn(t).expect("turn");
        eprintln!("{} {} answered: {}", a.provider, crate::core::chat::model_for(&s, "deepseek"), a.text);
        assert!(!a.text.trim().is_empty());
    }
}
