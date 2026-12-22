// Relay server for whisker-hook. Ported from Coucou's pipe.rs (MIT, see THIRD-PARTY-LICENSES.md).
//
// The named pipe `\\.\pipe\whisker-<sid>`, one instance per connection. Every
// hook event is forwarded to the island. `PermissionRequest` keeps its
// connection open: it waits for the island's decision and writes it back on the
// same connection, which is how approving from the island works.
//
// The agent is never blocked by us:
//   * whisker-hook gives the connection 300 ms and exits cleanly if we are closed;
//   * we only wait for a human once the island has *confirmed* the card is on
//     screen (ACK_TIMEOUT), so a paused island costs a few hundred milliseconds;
//   * whatever happens we drop the connection after DECISION_TIMEOUT, and the
//     terminal takes over.
//
// What we write back is the bare word `allow` or `deny`, or `{"answers":{…}}`
// for a question. Turning that into each agent's JSON is whisker-hook's job.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::windows::named_pipe::NamedPipeServer;
use tokio::sync::mpsc;

use crate::core::agy;
use crate::core::events::{self, AppEvent};
use crate::core::log;
use crate::core::session_window;
use crate::platform::win;

/// Slightly under whisker-hook's own 110 s wait, so we always answer first.
const DECISION_TIMEOUT: Duration = Duration::from_secs(108);
/// How long the island gets to say "the card is up".
const ACK_TIMEOUT: Duration = Duration::from_millis(800);
const MAX_PAYLOAD: usize = 1 << 20;

/// What the island can say about a permission request.
pub enum Reply {
    /// The card is on screen and a human can act on it.
    Ack,
    /// A human clicked: `allow`, `deny`, or a question's answers.
    Decision(String),
    /// Nobody can act on it — paused, or too many already waiting.
    Decline,
}

static PENDING: LazyLock<Mutex<HashMap<String, mpsc::Sender<Reply>>>> = LazyLock::new(Default::default);
static COUNTER: AtomicU64 = AtomicU64::new(1);
/// Settings → Agents → Antigravity → Approve commands from the island.
static AGY_APPROVALS: AtomicBool = AtomicBool::new(false);

pub fn set_agy_approvals(on: bool) {
    AGY_APPROVALS.store(on, Ordering::Relaxed);
}

fn set_relay_error(err: Option<String>) {
    events::send(AppEvent::PipeError(err));
}

/// `\\.\pipe\whisker-<sid>` — must match whisker-hook's `pipe_path()` exactly.
pub fn pipe_name() -> String {
    // A test build next to an installed Whisker (the relay reads it too).
    if let Some(name) = std::env::var("WHISKER_PIPE").ok().filter(|n| {
        !n.is_empty() && n.len() <= 64 && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }) {
        return format!(r"\\.\pipe\whisker-{name}");
    }
    let key = win::current_user_sid().unwrap_or_else(|| std::env::var("USERNAME").unwrap_or_else(|_| "user".into()));
    format!(r"\\.\pipe\whisker-{key}")
}

/// Starts the server on its own runtime thread.
pub fn start() {
    std::thread::Builder::new()
        .name("relay-pipe".into())
        .spawn(|| {
            let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build();
            let Ok(rt) = rt else {
                set_relay_error(Some("cannot start the relay runtime".into()));
                return;
            };
            rt.block_on(serve(pipe_name()));
        })
        .expect("relay thread");
}

async fn serve(name: String) {
    use std::os::windows::io::AsRawHandle;
    // first_pipe_instance: refuse to serve on a pipe somebody else already owns.
    let mut server = match win::create_private_pipe(&name, true) {
        Ok(s) => s,
        Err(err) => {
            let msg = format!("cannot open the relay pipe: {err}");
            log::line(&msg);
            set_relay_error(Some(msg));
            return;
        }
    };
    set_relay_error(None);
    loop {
        if server.connect().await.is_err() {
            // A failed instance never connects again: listen on a fresh one.
            if let Ok(fresh) = win::create_private_pipe(&name, false) {
                server = fresh;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
            continue;
        }
        let next = match win::create_private_pipe(&name, false) {
            Ok(s) => s,
            Err(err) => {
                let msg = format!("cannot reopen the relay pipe: {err}");
                log::line(&msg);
                set_relay_error(Some(msg));
                return;
            }
        };
        let connected = std::mem::replace(&mut server, next);
        if !win::pipe_client_is_same_user(connected.as_raw_handle()) {
            log::line("refused a relay connection from another user");
            continue;
        }
        tokio::spawn(handle(connected));
    }
}

/// One accepted relay connection.
trait Relay: AsyncRead + AsyncWrite + Unpin {
    fn finish(&mut self) {}
    fn client_pid(&self) -> Option<u32> {
        None
    }
}

impl Relay for NamedPipeServer {
    fn finish(&mut self) {
        let _ = self.disconnect();
    }
    fn client_pid(&self) -> Option<u32> {
        use std::os::windows::io::AsRawHandle;
        win::pipe_client_pid(self.as_raw_handle())
    }
}

async fn handle(mut pipe: impl Relay) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match pipe.read(&mut chunk).await {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if chunk[..n].contains(&b'\n') || buf.len() > MAX_PAYLOAD {
                    break;
                }
            }
            Err(_) => return,
        }
    }
    let line = match buf.iter().position(|b| *b == b'\n') {
        Some(i) => &buf[..i],
        None => &buf[..],
    };
    let Ok(mut payload) = serde_json::from_slice::<Value>(line) else { return };
    if !payload.is_object() {
        return;
    }
    let event = payload.get("hook_event_name").and_then(Value::as_str).unwrap_or_default().to_string();

    note_session_window(&pipe, &payload, &event);
    crate::core::recap::observe(&payload);

    if event == "PreToolUse" && payload.get("whisker_kind").and_then(Value::as_str) == Some(agy::KIND) {
        agy_pre_tool(pipe, payload).await;
        return;
    }

    if event != "PermissionRequest" {
        if event != "StatusLine" {
            log::line(format!("hook {event}"));
        }
        events::send(AppEvent::Hook(payload));
        pipe.finish();
        return;
    }

    let id = format!("{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed));
    let (tx, mut rx) = mpsc::channel::<Reply>(4);
    PENDING.lock().unwrap().insert(id.clone(), tx);
    crate::core::recap::note_request(&id, &payload);
    payload["request_id"] = json!(id);
    log::line(format!("hook PermissionRequest id={id}"));
    events::send(AppEvent::Hook(payload));

    // Answered in the terminal instead: the agent ends the relay, its end of
    // the connection closes, and the card must go at once.
    let decision = tokio::select! {
        d = wait_for_decision(&id, &mut rx) => d,
        () = client_gone(&mut pipe) => {
            log::line(format!("hook id={id} answered elsewhere"));
            crate::core::recap::forget_request(&id);
            None
        }
    };
    PENDING.lock().unwrap().remove(&id);

    // No decision: say nothing at all, and the agent asks in its terminal.
    match decision {
        Some(d) => reply_line(&mut pipe, &d).await,
        None => events::send(AppEvent::ApprovalExpired(id)),
    }
    pipe.finish();
}

/// Antigravity is about to run a tool and its relay waits for one line. When
/// Approve commands from the island is on and none of Antigravity's own rules
/// covers the command, the card comes up as a permission request; anything
/// else is `ask`, and Antigravity shows its own prompt.
async fn agy_pre_tool(mut pipe: impl Relay, payload: Value) {
    let enabled = AGY_APPROVALS.load(Ordering::Relaxed);
    let gate = agy::gate(&payload, enabled, &win::home_dir());
    log::line("hook PreToolUse");
    events::send(AppEvent::Hook(payload.clone()));
    let Some(gate) = gate else {
        reply_line(&mut pipe, "ask").await;
        pipe.finish();
        return;
    };

    let id = format!("{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed));
    let (tx, mut rx) = mpsc::channel::<Reply>(4);
    PENDING.lock().unwrap().insert(id.clone(), tx);
    crate::core::recap::note_request(&id, &payload);
    let mut card = payload;
    card["hook_event_name"] = json!("PermissionRequest");
    card["request_id"] = json!(id);
    card["tool_input"]["command"] = json!(gate.command);
    events::send(AppEvent::Hook(card));

    let first = tokio::select! {
        r = tokio::time::timeout(ACK_TIMEOUT, rx.recv()) => r.ok().flatten(),
        () = client_gone(&mut pipe) => { agy_settled(&id); return; }
    };
    let decision = match first {
        Some(Reply::Ack) => {
            reply_line(&mut pipe, "pending").await;
            tokio::select! {
                r = tokio::time::timeout(gate.wait, rx.recv()) => match r {
                    Ok(Some(Reply::Decision(d))) => Some(d),
                    _ => None,
                },
                () = client_gone(&mut pipe) => { agy_settled(&id); return; }
            }
        }
        Some(Reply::Decision(d)) => Some(d),
        Some(Reply::Decline) | None => None,
    };
    PENDING.lock().unwrap().remove(&id);
    let word = match decision.as_deref() {
        Some("allow") => "allow",
        Some("deny") => "deny",
        _ => "ask",
    };
    log::line(format!("hook id={id} answered {word}"));
    if word == "ask" {
        crate::core::recap::forget_request(&id);
        events::send(AppEvent::ApprovalExpired(id));
    }
    reply_line(&mut pipe, word).await;
    pipe.finish();
}

fn agy_settled(id: &str) {
    log::line(format!("hook id={id} answered elsewhere"));
    PENDING.lock().unwrap().remove(id);
    crate::core::recap::forget_request(id);
    events::send(AppEvent::ApprovalExpired(id.to_string()));
}

async fn reply_line(pipe: &mut impl Relay, word: &str) {
    let _ = pipe.write_all(format!("{word}\n").as_bytes()).await;
    let _ = pipe.flush().await;
}

/// Resolves once the relay has gone (end of stream or a broken pipe).
async fn client_gone(pipe: &mut impl Relay) {
    let mut probe = [0u8; 64];
    loop {
        match pipe.read(&mut probe).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
    }
}

/// Finds, once per session, the window it runs in (session_window.rs).
fn note_session_window(pipe: &impl Relay, payload: &Value, event: &str) {
    let Some(session) = payload.get("session_id").and_then(Value::as_str) else { return };
    if event == "SessionEnd" {
        session_window::forget(session);
        return;
    }
    if session_window::known(session) {
        return;
    }
    let Some(relay) = pipe.client_pid() else { return };
    let ancestors = win::process_ancestors(relay);
    if !ancestors.is_empty() {
        session_window::remember(session, win::window_owners(&ancestors));
    }
}

/// Two waits: a short one for "the card is up", then the long one for a human.
async fn wait_for_decision(id: &str, rx: &mut mpsc::Receiver<Reply>) -> Option<String> {
    match tokio::time::timeout(ACK_TIMEOUT, rx.recv()).await {
        Ok(Some(Reply::Ack)) => {}
        Ok(Some(Reply::Decision(d))) => return Some(d),
        Ok(Some(Reply::Decline)) => {
            log::line(format!("hook id={id} not shown — terminal takes over"));
            return None;
        }
        Ok(None) => return None,
        Err(_) => {
            log::line(format!("hook id={id} island never acknowledged — terminal takes over"));
            return None;
        }
    }
    match tokio::time::timeout(DECISION_TIMEOUT, rx.recv()).await {
        Ok(Some(Reply::Decision(d))) => {
            log::line(format!("hook id={id} answered {}", if d.starts_with('{') { "a question" } else { &d }));
            Some(d)
        }
        _ => {
            log::line(format!("hook id={id} timed out or released — terminal takes over"));
            None
        }
    }
}

fn send(request_id: &str, reply: Reply, keep: bool) {
    let sender = {
        let mut map = PENDING.lock().unwrap();
        if keep {
            map.get(request_id).cloned()
        } else {
            map.remove(request_id)
        }
    };
    if let Some(tx) = sender {
        let _ = tx.try_send(reply);
    }
}

/// The island has the card on screen; the long wait may begin.
pub fn acknowledge(request_id: &str) {
    send(request_id, Reply::Ack, true);
}

/// Nobody can act on this one: the terminal takes over now.
pub fn decline(request_id: &str) {
    log::line(format!("decline id={request_id}"));
    send(request_id, Reply::Decline, false);
}

/// Allow / Deny on the card. Only ever a bare word.
pub fn answer(request_id: &str, decision: &str) {
    let word = if matches!(decision, "allow" | "always") { "allow" } else { "deny" };
    log::line(format!("decision id={request_id} {word}"));
    send(request_id, Reply::Decision(word.to_string()), false);
}

/// An option was picked for each question Claude Code asked. `answers` maps
/// each question's text to the chosen label (or list of labels).
pub fn answer_question(request_id: &str, answers: &serde_json::Map<String, Value>) {
    log::line(format!("decision id={request_id} answered a question"));
    let line = json!({ "answers": answers }).to_string();
    send(request_id, Reply::Decision(line), false);
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Relay for tokio::io::DuplexStream {}

    fn block_on<T>(f: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
    }

    #[test]
    fn a_relay_that_hangs_up_is_seen_at_once() {
        block_on(async {
            let (mut ours, theirs) = tokio::io::duplex(64);
            let waiting = tokio::time::timeout(Duration::from_millis(50), client_gone(&mut ours)).await;
            assert!(waiting.is_err(), "a live relay must not count as gone");
            drop(theirs);
            let gone = tokio::time::timeout(Duration::from_millis(50), client_gone(&mut ours)).await;
            assert!(gone.is_ok(), "a closed relay must be seen within the poll");
        });
    }

    #[test]
    fn the_pipe_name_matches_the_relay() {
        assert!(pipe_name().starts_with(r"\\.\pipe\whisker-S-1-"));
    }
}
