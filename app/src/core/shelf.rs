//! Shelf: files shared with other Whisker users through the Whisker Relay on
//! the user's own server (the relay the old Whisker used; its API is unchanged).
//! PCs on the same room code see the same files and each other. The access
//! key lives in the Credential Manager; the room, server and this PC's id in
//! the settings. An invite (`whisker-share://<server>|<room>|<key>`) carries
//! all three to another PC.
//!
//! The network runs on a worker thread: commands go in, `Event`s come out to
//! the UI thread. What the island shows is `Shelf`, which holds no I/O.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::time::Duration;

use serde::Deserialize;

use crate::platform::http;

/// None: the relay is the user's own, from Settings or an invite.
pub const DEFAULT_SERVER: &str = "";
pub const DEFAULT_ROOM: &str = "WHISKER-HOME";
/// How often the room is asked for news. The relay forgets a PC it has not
/// heard from for 45 s, so this also keeps this PC listed as online.
const POLL: Duration = Duration::from_secs(10);
const LIST_TIMEOUT: Duration = Duration::from_secs(15);
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Config {
    pub server: String,
    pub room: String,
    pub key: String,
    pub device_name: String,
    pub device_id: String,
}

impl Config {
    pub fn ready(&self) -> bool {
        !self.server.is_empty() && self.room.len() >= 3 && self.key.len() >= 12
    }

    pub fn invite(&self) -> String {
        format!("whisker-share://{}|{}|{}", self.server.trim_end_matches('/'), self.room, self.key)
    }

    fn headers(&self) -> Vec<(&'static str, String)> {
        vec![
            ("Authorization", format!("Bearer {}", self.key)),
            ("X-Whisker-Room", self.room.clone()),
            ("X-Device-Id", self.device_id.clone()),
            ("X-Device-Name", encode(&self.device_name)),
        ]
    }
}

/// This PC's name on the shelf: the computer name.
pub fn device_name() -> String {
    std::env::var("COMPUTERNAME").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "Whisker PC".into())
}

pub fn new_device_id() -> String {
    format!("{:016x}", fastrand::u64(..))
}

/// The relay's room rule: A–Z, 0–9, `-`, `_`, `.`; 3 to 48 characters.
pub fn normalize_room(raw: &str) -> String {
    let s: String = raw.trim().to_uppercase().chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')).take(48).collect();
    if s.len() >= 3 {
        s
    } else {
        DEFAULT_ROOM.into()
    }
}

/// `whisker-share://<server>|<room>|<key>` → (server, room, key).
pub fn parse_invite(raw: &str) -> Option<(String, String, String)> {
    let raw = raw.trim();
    let rest = raw.strip_prefix("whisker-share://").or_else(|| raw.strip_prefix("WHISKER-SHARE://"))?;
    let mut parts = rest.splitn(3, '|');
    let server = parts.next()?.trim().trim_end_matches('/').to_string();
    let room = normalize_room(parts.next()?);
    let key = parts.next()?.trim().to_string();
    let server_ok = server.starts_with("https://") || server.starts_with("http://localhost") || server.starts_with("http://127.0.0.1");
    (server_ok && key.len() >= 12 && !key.contains(char::is_whitespace)).then_some((server, room, key))
}

/// Percent-encodes everything but unreserved characters (the relay decodes
/// names and senders; headers must stay ASCII).
fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RemoteFile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub size_bytes: u64,
    #[serde(default)]
    pub sender: String,
    #[serde(default)]
    pub uploaded_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Peer {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Snapshot {
    #[serde(default)]
    pub files: Vec<RemoteFile>,
    #[serde(default)]
    pub peers: Vec<Peer>,
    #[serde(default)]
    pub server_time_ms: u64,
}

#[derive(Debug)]
pub enum Event {
    Synced(Result<Snapshot, String>),
    /// A transfer moved on: (file name, done, total, upload).
    Progress(String, u64, u64, bool),
    /// A file was sent (its path here) or could not be.
    Uploaded(PathBuf, Result<RemoteFile, String>),
    /// Files picked in the Open dialog, to send.
    Picked(Vec<PathBuf>),
    Downloaded { id: String, name: String, result: Result<PathBuf, String>, open: bool },
}

enum Command {
    Sync,
    Configure(Config),
    Upload(Vec<PathBuf>),
    Download(RemoteFile, bool),
}

/// The network side: a thread that polls the room and runs transfers.
pub struct Worker {
    tx: Sender<Command>,
}

impl Worker {
    pub fn start(cfg: Config, emit: fn(Event)) -> Self {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut cfg = cfg;
            loop {
                let cmd = match rx.recv_timeout(POLL) {
                    Ok(c) => c,
                    Err(RecvTimeoutError::Timeout) => Command::Sync,
                    Err(RecvTimeoutError::Disconnected) => return,
                };
                match cmd {
                    Command::Sync => {}
                    Command::Configure(c) => {
                        if cfg.ready() && (c.room != cfg.room || c.server != cfg.server) {
                            leave(&cfg);
                        }
                        cfg = c;
                    }
                    Command::Upload(paths) => {
                        let c = cfg.clone();
                        std::thread::spawn(move || {
                            for p in paths {
                                let r = upload(&c, &p, emit);
                                emit(Event::Uploaded(p, r));
                            }
                            emit(Event::Synced(list(&c)));
                        });
                        continue;
                    }
                    Command::Download(file, open) => {
                        let c = cfg.clone();
                        std::thread::spawn(move || {
                            let result = download(&c, &file, emit);
                            emit(Event::Downloaded { id: file.id, name: file.name, result, open });
                        });
                        continue;
                    }
                }
                if cfg.ready() {
                    emit(Event::Synced(list(&cfg)));
                }
            }
        });
        Self { tx }
    }

    pub fn sync(&self) {
        let _ = self.tx.send(Command::Sync);
    }

    pub fn configure(&self, cfg: Config) {
        let _ = self.tx.send(Command::Configure(cfg));
    }

    pub fn upload(&self, paths: Vec<PathBuf>) {
        let _ = self.tx.send(Command::Upload(paths));
    }

    pub fn download(&self, file: RemoteFile, open: bool) {
        let _ = self.tx.send(Command::Download(file, open));
    }
}

fn header_refs<'a>(h: &'a [(&'static str, String)]) -> Vec<(&'static str, &'a str)> {
    h.iter().map(|(k, v)| (*k, v.as_str())).collect()
}

pub fn list(cfg: &Config) -> Result<Snapshot, String> {
    if !cfg.ready() {
        return Err("The Shelf is not connected yet.".into());
    }
    let h = cfg.headers();
    let v = http::get_json(&format!("{}/api/files", cfg.server), &header_refs(&h), LIST_TIMEOUT)?;
    serde_json::from_value(v).map_err(|e| format!("Bad response: {e}"))
}

fn upload(cfg: &Config, path: &Path, emit: fn(Event)) -> Result<RemoteFile, String> {
    if !cfg.ready() {
        return Err("The Shelf is not connected yet.".into());
    }
    let meta = std::fs::metadata(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    if meta.is_dir() {
        return Err("Folders can't be sent yet.".into());
    }
    if meta.len() == 0 {
        return Err("Empty files can't be sent.".into());
    }
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
    let mut h = cfg.headers();
    h.push(("X-Filename", encode(&name)));
    h.push(("X-Sender", encode(&cfg.device_name)));
    let mut last = 0u64;
    let r = http::upload_file(&format!("{}/api/files", cfg.server), &header_refs(&h), path, TRANSFER_TIMEOUT, http::MAX_BODY, |sent, total| {
        // A progress event per ~1 % is plenty for the bar.
        if sent == total || sent - last >= (total / 100).max(64 * 1024) {
            last = sent;
            emit(Event::Progress(name.clone(), sent, total, true));
        }
    })?;
    if !(200..300).contains(&r.status) {
        return Err(format!("HTTP {}: {}", r.status, http::error_detail(&r.body)));
    }
    #[derive(Deserialize)]
    struct Answer {
        file: RemoteFile,
    }
    serde_json::from_slice::<Answer>(&r.body).map(|a| a.file).map_err(|e| format!("Bad response: {e}"))
}

fn download(cfg: &Config, file: &RemoteFile, emit: fn(Event)) -> Result<PathBuf, String> {
    let dir = downloads_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    let dest = free_path(&dir, &file.name);
    let h = cfg.headers();
    let total = file.size_bytes;
    let mut last = 0u64;
    let got = http::download_file(&format!("{}/api/files/{}", cfg.server, encode(&file.id)), &header_refs(&h), &dest, TRANSFER_TIMEOUT, |got| {
        if got - last >= (total / 100).max(64 * 1024) {
            last = got;
            emit(Event::Progress(file.name.clone(), got, total, false));
        }
    })?;
    if total > 0 && got != total {
        let _ = std::fs::remove_file(&dest);
        return Err("The download came out the wrong size.".into());
    }
    Ok(dest)
}

/// Tells the relay this PC went away, so it drops off the others' list at
/// once (else after 45 s).
pub fn leave(cfg: &Config) {
    if cfg.ready() {
        let h = cfg.headers();
        let _ = http::request("DELETE", &format!("{}/api/peers/self", cfg.server), &header_refs(&h), None, Duration::from_millis(1500), 64 * 1024);
    }
}

/// `Downloads\Whisker`: where received files are saved.
pub fn downloads_dir() -> PathBuf {
    crate::platform::win::home_dir().join("Downloads").join("Whisker")
}

/// A name Windows accepts, never a device name like CON.
pub fn safe_name(name: &str) -> String {
    let clean: String = name.chars().filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')).collect();
    let clean = clean.trim().trim_end_matches(['.', ' ']);
    if clean.is_empty() {
        return "file".into();
    }
    let stem = clean.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit());
    let out = if reserved { format!("_{clean}") } else { clean.to_string() };
    out.chars().take(180).collect()
}

/// `name`, or `name (2)`… when that is taken: a download never overwrites.
fn free_path(dir: &Path, name: &str) -> PathBuf {
    let safe = safe_name(name);
    let first = dir.join(&safe);
    if !first.exists() {
        return first;
    }
    let p = Path::new(&safe);
    let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (2..1000).map(|i| dir.join(format!("{stem} ({i}){ext}"))).find(|c| !c.exists()).unwrap_or(first)
}

/// A copy already in `Downloads\Whisker` with the same name and size.
pub fn local_copy(file: &RemoteFile) -> Option<PathBuf> {
    let p = downloads_dir().join(safe_name(&file.name));
    std::fs::metadata(&p).ok().filter(|m| m.is_file() && m.len() == file.size_bytes).map(|_| p)
}

// ── What the island shows ──────────────────────────────────────────────────

/// A transfer under way: (file name, done, total, upload).
pub type Transfer = (String, u64, u64, bool);

#[derive(Debug, Default)]
pub struct Shelf {
    pub files: Vec<RemoteFile>,
    /// The other PCs in the room right now.
    pub peers: Vec<Peer>,
    pub ready: bool,
    pub room: String,
    /// The line under the list: what just happened (text, is an error).
    pub status: Option<(String, bool)>,
    pub transfer: Option<Transfer>,
    /// Files here on this PC: sent from it, or downloaded (id → path).
    pub local: std::collections::HashMap<String, PathBuf>,
    /// Ids being downloaded.
    pub fetching: HashSet<String>,
    /// The newest file that came in from someone else: lit up in the list.
    pub incoming: Option<String>,
    /// Something came in while the Shelf was not on screen (a dot on its tab).
    pub unseen: bool,
    pub scroll: f32,
    /// Why the relay cannot be reached right now.
    pub offline: Option<String>,
    /// The relay answered at least once (until then the list is not known).
    pub synced: bool,
    /// The relay's clock at the last answer (ages are counted from it).
    pub clock_ms: u64,
    mine: HashSet<String>,
}

impl Shelf {
    /// A file this PC sent: never announced as incoming.
    pub fn sent(&mut self, file: &RemoteFile, from: PathBuf) {
        self.mine.insert(file.id.clone());
        self.local.insert(file.id.clone(), from);
        if !self.files.iter().any(|f| f.id == file.id) {
            self.files.insert(0, file.clone());
        }
    }

    /// Takes the room's list. `seen_ms` is the newest upload time already
    /// looked at (kept in the settings across restarts; 0 the very first
    /// time, when nothing is announced). Returns what arrived from others
    /// since, newest first, and moves `seen_ms` on.
    pub fn apply(&mut self, snap: Snapshot, me: &Config, seen_ms: &mut u64) -> Vec<RemoteFile> {
        let first_ever = *seen_ms == 0;
        let arrived: Vec<RemoteFile> = snap
            .files
            .iter()
            .filter(|f| !first_ever && f.uploaded_at_ms > *seen_ms)
            .filter(|f| !self.mine.contains(&f.id) && !f.sender.eq_ignore_ascii_case(&me.device_name))
            .cloned()
            .collect();
        let clock = snap.server_time_ms;
        let newest = snap.files.iter().map(|f| f.uploaded_at_ms).max().unwrap_or(0);
        *seen_ms = (*seen_ms).max(newest).max(if first_ever { snap.server_time_ms.max(1) } else { 0 });
        self.peers = snap.peers.into_iter().filter(|p| p.id != me.device_id).collect();
        self.files = snap.files;
        self.local.retain(|id, p| self.files.iter().any(|f| &f.id == id) && p.exists());
        for f in &self.files {
            if !self.local.contains_key(&f.id) {
                if let Some(p) = local_copy(f) {
                    self.local.insert(f.id.clone(), p);
                }
            }
        }
        if let Some(f) = arrived.first() {
            self.incoming = Some(f.id.clone());
        }
        self.synced = true;
        self.clock_ms = clock;
        arrived
    }
}

/// `3 m`, `2 h`, `5 d` since `ms` (both on the relay's clock).
pub fn age(ms: u64, now_ms: u64) -> String {
    let s = now_ms.saturating_sub(ms) / 1000;
    match s {
        0..=59 => crate::core::i18n::t("now"),
        60..=3599 => format!("{} m", s / 60),
        3600..=86_399 => format!("{} h", s / 3600),
        _ => format!("{} d", s / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn me() -> Config {
        Config { server: "https://relay.example/whisker".into(), room: "HOME".into(), key: "k".repeat(16), device_name: "MY-PC".into(), device_id: "abcd1234".into() }
    }

    fn file(id: &str, sender: &str, at: u64) -> RemoteFile {
        RemoteFile { id: id.into(), name: format!("{id}.txt"), size_bytes: 3, sender: sender.into(), uploaded_at_ms: at }
    }

    #[test]
    fn invites_round_trip_and_bad_ones_are_refused() {
        let c = Config { room: normalize_room(" my room-01 "), ..me() };
        assert_eq!(c.room, "MYROOM-01");
        let (server, room, key) = parse_invite(&c.invite()).unwrap();
        assert_eq!((server.as_str(), room.as_str(), key.as_str()), ("https://relay.example/whisker", "MYROOM-01", c.key.as_str()));
        assert!(parse_invite("hello").is_none());
        assert!(parse_invite("whisker-share://http://evil.example|ROOM|0123456789abcdef").is_none(), "plain http only to this PC");
        assert!(parse_invite("whisker-share://https://x.example|ROOM|short").is_none());
        assert_eq!(normalize_room("a"), DEFAULT_ROOM);
    }

    #[test]
    fn only_new_files_from_others_are_announced() {
        let mut shelf = Shelf::default();
        let mut seen = 0;
        // First time ever: what is already there is not news.
        let snap = Snapshot { files: vec![file("old", "OFFICE", 100)], peers: vec![], server_time_ms: 150 };
        assert!(shelf.apply(snap, &me(), &mut seen).is_empty());
        assert_eq!(seen, 150);

        let mine = file("mine", "MY-PC", 200);
        shelf.sent(&mine, PathBuf::from("C:/nowhere"));
        let snap = Snapshot {
            files: vec![file("new", "OFFICE", 300), mine.clone(), file("self-named", "my-pc", 250), file("old", "OFFICE", 100)],
            peers: vec![Peer { id: "abcd1234".into(), name: "MY-PC".into() }, Peer { id: "ffff0000".into(), name: "OFFICE".into() }],
            server_time_ms: 310,
        };
        let arrived = shelf.apply(snap.clone(), &me(), &mut seen);
        assert_eq!(arrived.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), ["new"]);
        assert_eq!(shelf.incoming.as_deref(), Some("new"));
        assert_eq!(shelf.peers.len(), 1, "this PC is not its own peer");
        assert_eq!(seen, 300);
        // The same list again announces nothing.
        assert!(shelf.apply(snap, &me(), &mut seen).is_empty());
    }

    #[test]
    fn saved_names_are_safe() {
        assert_eq!(safe_name("a/b:c?.txt"), "abc.txt");
        assert_eq!(safe_name("CON.txt"), "_CON.txt");
        assert_eq!(safe_name("com1"), "_com1");
        assert_eq!(safe_name("..."), "file");
        assert_eq!(encode("Budi's PC"), "Budi%27s%20PC");
    }

    #[test]
    fn the_relay_list_parses() {
        let v = r#"{"ok":true,"room":"HOME","peers":[{"id":"abc12345","name":"OFFICE","last_seen_ms":1}],"server_time_ms":5,
            "files":[{"id":"1_ab","name":"a.txt","size_bytes":3,"sender":"OFFICE","sha256":"x","uploaded_at_ms":2,"expires_at_ms":9}]}"#;
        let s: Snapshot = serde_json::from_str(v).unwrap();
        assert_eq!(s.files[0].name, "a.txt");
        assert_eq!(s.peers[0].name, "OFFICE");
    }

    /// Live: send a file to the user's relay and fetch it back. Needs the key
    /// in the Credential Manager. Uses its own room, and deletes what it sent.
    #[test]
    #[ignore]
    fn live_round_trip() {
        let key = crate::platform::secrets::get(crate::platform::secrets::SHELF).expect("shelf key");
        let server = std::env::var("WHISKER_TEST_RELAY").expect("the relay's address");
        let cfg = Config { server, room: "WHISKER-RUST-TEST".into(), key, device_name: "TEST-PC".into(), device_id: new_device_id() };
        let dir = std::env::temp_dir().join(format!("whisker-shelf-{}", fastrand::u32(..)));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("shelf test é.bin");
        let payload: Vec<u8> = (0..300_000u32).map(|i| (i * 31 + 7) as u8).collect();
        std::fs::write(&src, &payload).unwrap();
        fn quiet(_: Event) {}
        let up = upload(&cfg, &src, quiet).expect("upload");
        assert_eq!(up.name, "shelf test é.bin");
        assert_eq!(up.sender, "TEST-PC");
        let snap = list(&cfg).expect("list");
        assert!(snap.files.iter().any(|f| f.id == up.id));
        let dest = dir.join("back.bin");
        let h = cfg.headers();
        let got = http::download_file(&format!("{}/api/files/{}", cfg.server, up.id), &header_refs(&h), &dest, TRANSFER_TIMEOUT, |_| {}).expect("download");
        assert_eq!(got, payload.len() as u64);
        assert_eq!(std::fs::read(&dest).unwrap(), payload);
        let _ = http::request("DELETE", &format!("{}/api/files/{}", cfg.server, up.id), &header_refs(&h), None, LIST_TIMEOUT, 64 * 1024);
        leave(&cfg);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
