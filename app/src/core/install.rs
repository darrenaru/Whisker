//! Claude Code hook installation — port of Coucou's hooks.rs + config_file.rs
//! (MIT, see THIRD-PARTY-LICENSES.md). The rules: read ~/.claude/settings.json strictly,
//! merge without touching anybody else's hooks, show the diff, take a dated
//! backup that must succeed, and write only after an explicit click — and only
//! if the file is still the one the diff was made from.

use std::path::PathBuf;

use serde_json::{json, Map, Value};

use crate::core::config_file::{self, FileEdit};
use crate::platform::win;

/// Every event the island reacts to, with the timeout written to settings.json.
/// PermissionRequest waits for a human: the decision timeout + 10 s.
pub const HOOK_EVENTS: &[(&str, u64)] = &[
    ("SessionStart", 10),
    ("SessionEnd", 10),
    ("UserPromptSubmit", 10),
    ("PreToolUse", 10),
    ("PostToolUse", 10),
    ("PostToolUseFailure", 10),
    ("PermissionRequest", 120),
    ("Notification", 10),
    ("Stop", 10),
    ("StopFailure", 10),
    ("SubagentStart", 10),
    ("SubagentStop", 10),
    ("PreCompact", 10),
];

/// What marks an entry as Whisker's: the relay's file name.
const MARKER: &str = "whisker-hook";
pub const HOOK_EXE: &str = "whisker-hook.exe";

pub fn hook_exe_path() -> PathBuf {
    win::local_dir().join("bin").join(HOOK_EXE)
}

/// Claude Code's folder: `CLAUDE_CONFIG_DIR` when set, else `~/.claude`.
pub fn settings_path() -> PathBuf {
    match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => win::home_dir().join(".claude"),
    }
    .join("settings.json")
}

/// Claude Code runs hook commands through Git Bash on Windows: the relay is
/// one double-quoted word with forward slashes.
pub fn hook_command(exe: &str, args: &str) -> String {
    format!("\"{}\" {args}", exe.replace('\\', "/"))
}

/// Copies the relay next to whisker.exe into %LOCALAPPDATA%\Whisker\bin, where
/// the hooks point, when it is missing or differs.
pub fn ensure_hook_exe() -> Result<PathBuf, String> {
    let dst = hook_exe_path();
    let src = std::env::current_exe().map_err(|e| e.to_string())?.with_file_name(HOOK_EXE);
    if !src.exists() {
        return if dst.exists() { Ok(dst) } else { Err(format!("{} not found next to whisker.exe", HOOK_EXE)) };
    }
    let same = match (std::fs::read(&src), std::fs::read(&dst)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    if !same {
        if let Some(dir) = dst.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        // A relay that is running holds the file: write beside it and swap.
        let tmp = dst.with_extension("exe.new");
        std::fs::copy(&src, &tmp).map_err(|e| e.to_string())?;
        if std::fs::rename(&tmp, &dst).is_err() {
            let old = dst.with_extension("exe.old");
            let _ = std::fs::remove_file(&old);
            let _ = std::fs::rename(&dst, &old);
            std::fs::rename(&tmp, &dst).map_err(|e| e.to_string())?;
        }
    }
    Ok(dst)
}

fn entry_is_ours(entry: &Value) -> bool {
    entry.get("hooks").and_then(Value::as_array).is_some_and(|hooks| {
        hooks.iter().any(|h| h.get("command").and_then(Value::as_str).is_some_and(|c| c.contains(MARKER)))
    })
}

fn unexpected(what: &str) -> String {
    format!("settings.json: {what} has an unexpected type — Whisker has not touched it.")
}

/// Settings with Whisker's hooks added; everything else untouched.
pub fn merged(existing: &Value, exe: &str) -> Result<Value, String> {
    let mut root = match existing {
        Value::Object(o) => o.clone(),
        Value::Null => Map::new(),
        _ => return Err(unexpected("the file")),
    };
    let mut hooks = match root.get("hooks") {
        None => Map::new(),
        Some(Value::Object(h)) => h.clone(),
        Some(_) => return Err(unexpected("\"hooks\"")),
    };
    for (event, timeout) in HOOK_EVENTS {
        let mut list = match hooks.get(*event) {
            None => vec![],
            Some(Value::Array(l)) => l.clone(),
            Some(_) => return Err(unexpected(&format!("\"hooks\".\"{event}\""))),
        };
        list.retain(|e| !entry_is_ours(e));
        list.push(json!({"hooks":[{"type":"command","command":hook_command(exe, event),"timeout":timeout}]}));
        hooks.insert((*event).to_string(), Value::Array(list));
    }
    root.insert("hooks".into(), Value::Object(hooks));
    Ok(Value::Object(root))
}

/// Settings with every Whisker entry removed, and nothing else changed.
pub fn without_ours(existing: &Value) -> Result<Value, String> {
    let mut root = match existing {
        Value::Object(o) => o.clone(),
        Value::Null => return Ok(json!({})),
        _ => return Err(unexpected("the file")),
    };
    let hooks = match root.get("hooks") {
        None => return Ok(Value::Object(root)),
        Some(Value::Object(h)) => h.clone(),
        Some(_) => return Err(unexpected("\"hooks\"")),
    };
    let mut out = Map::new();
    for (event, value) in hooks {
        match value.as_array() {
            Some(list) => {
                let kept: Vec<Value> = list.iter().filter(|e| !entry_is_ours(e)).cloned().collect();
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

pub fn installed(settings: &Value) -> bool {
    settings
        .get("hooks")
        .and_then(Value::as_object)
        .is_some_and(|h| h.values().filter_map(Value::as_array).flatten().any(entry_is_ours))
}

fn read_settings() -> Value {
    config_file::read(&settings_path())
        .ok()
        .flatten()
        .and_then(|b| config_file::parse_json(Some(&String::from_utf8_lossy(b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&b))), "").ok())
        .unwrap_or(Value::Null)
}

pub fn is_installed() -> bool {
    installed(&read_settings())
}

/// The edit that installs (or removes) Whisker's hooks in settings.json.
pub fn hook_edits(install: bool) -> Vec<FileEdit> {
    let exe = hook_exe_path().to_string_lossy().to_string();
    vec![FileEdit {
        path: settings_path(),
        edit: config_file::json_edit("settings.json".into(), move |current| {
            Ok(Some(if install { merged(current, &exe)? } else { without_ours(current)? }))
        }),
    }]
}

// ── Status line (plan usage) ─────────────────────────────────────────────────
//
// Claude Code runs one `statusLine` command and hands it the plan limits. The
// relay goes there; a status line the user already had is kept in
// %LOCALAPPDATA%\Whisker\statusline-previous.json, and the relay still runs it,
// so it keeps working. Removing the relay puts it back.

pub fn status_line_previous_path() -> PathBuf {
    win::local_dir().join("statusline-previous.json")
}

fn read_status_line_previous() -> Option<Value> {
    let bytes = std::fs::read(status_line_previous_path()).ok()?;
    serde_json::from_slice::<Value>(&bytes).ok().filter(Value::is_object)
}

fn status_line_is_ours(v: &Value) -> bool {
    v.get("command").and_then(Value::as_str).is_some_and(|c| c.contains(MARKER))
}

pub fn status_line_installed() -> bool {
    read_settings().get("statusLine").is_some_and(status_line_is_ours)
}

/// Settings with the relay as the status line (only `command` changes, so
/// `padding` and the rest stay), or with the user's own put back.
fn status_line_settings(current: &Value, install: bool, exe: &str, previous: Option<&Value>) -> Result<Value, String> {
    let mut root = current.as_object().cloned().unwrap_or_default();
    let existing = root.get("statusLine").cloned();
    if install {
        if existing.as_ref().is_some_and(|v| !v.is_object()) {
            return Err(unexpected("\"statusLine\""));
        }
        let mut sl = existing.filter(Value::is_object).unwrap_or_else(|| json!({}));
        let obj = sl.as_object_mut().expect("an object");
        obj.entry("type").or_insert_with(|| json!("command"));
        obj.insert("command".into(), json!(hook_command(exe, "--statusline")));
        root.insert("statusLine".into(), sl);
    } else if existing.as_ref().is_some_and(status_line_is_ours) {
        match previous {
            Some(p) => root.insert("statusLine".into(), p.clone()),
            None => root.remove("statusLine"),
        };
    }
    Ok(Value::Object(root))
}

pub fn status_line_edits(install: bool) -> Vec<FileEdit> {
    let exe = hook_exe_path().to_string_lossy().to_string();
    let previous = read_status_line_previous();
    vec![FileEdit {
        path: settings_path(),
        edit: config_file::json_edit("settings.json".into(), move |current| {
            Ok(Some(status_line_settings(current, install, &exe, previous.as_ref())?))
        }),
    }]
}

/// Installs or removes the relay. Installing first saves a status line of the
/// user's own (and fails if it cannot); removing deletes the saved copy once
/// it is back in settings.json.
pub fn status_line_apply(install: bool, fingerprint: &str) -> Result<Vec<PathBuf>, String> {
    let own = read_settings().get("statusLine").filter(|v| !status_line_is_ours(v)).cloned();
    let saved = match (install, own) {
        (true, Some(own)) => {
            std::fs::create_dir_all(win::local_dir()).map_err(|e| e.to_string())?;
            std::fs::write(status_line_previous_path(), config_file::pretty(&own))
                .map_err(|_| "Could not save your current status line; nothing was changed.".to_string())?;
            true
        }
        _ => false,
    };
    let result = config_file::apply(&status_line_edits(install), fingerprint);
    if (result.is_ok() && !install) || (result.is_err() && saved) {
        let _ = std::fs::remove_file(status_line_previous_path());
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merging_keeps_other_hooks_and_replaces_ours() {
        let existing = json!({
            "model": "opus",
            "hooks": {"Stop": [{"hooks":[{"type":"command","command":"notify-send done"}]}]}
        });
        let once = merged(&existing, r"C:\Users\x\AppData\Local\Whisker\bin\whisker-hook.exe").unwrap();
        let twice = merged(&once, r"C:\Users\x\AppData\Local\Whisker\bin\whisker-hook.exe").unwrap();
        assert_eq!(once, twice, "installing twice changes nothing");
        let stop = once["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 2);
        assert_eq!(stop[0]["hooks"][0]["command"], "notify-send done");
        assert_eq!(stop[1]["hooks"][0]["command"], "\"C:/Users/x/AppData/Local/Whisker/bin/whisker-hook.exe\" Stop");
        assert_eq!(once["model"], "opus");
        assert!(installed(&once));
        let removed = without_ours(&once).unwrap();
        assert_eq!(removed, existing);
        assert!(!installed(&removed));
    }

    #[test]
    fn unexpected_types_are_refused() {
        assert!(merged(&json!({"hooks": []}), "x").is_err());
        assert!(merged(&json!({"hooks": {"Stop": {}}}), "x").is_err());
        assert!(merged(&json!([1, 2]), "x").is_err());
    }

    #[test]
    fn the_status_line_is_swapped_and_put_back() {
        let own = json!({"type": "command", "command": "~/line.sh", "padding": 1});
        let before = json!({"model": "opus", "statusLine": own});
        let on = status_line_settings(&before, true, r"C:\w\whisker-hook.exe", None).unwrap();
        assert_eq!(on["statusLine"]["command"], "\"C:/w/whisker-hook.exe\" --statusline");
        assert_eq!(on["statusLine"]["padding"], 1);
        assert!(status_line_is_ours(&on["statusLine"]));
        let off = status_line_settings(&on, false, "x", Some(&own)).unwrap();
        assert_eq!(off, before);
        let none = status_line_settings(&json!({}), true, "C:/whisker-hook.exe", None).unwrap();
        assert_eq!(status_line_settings(&none, false, "x", None).unwrap(), json!({}));
        assert!(status_line_settings(&json!({"statusLine": "x"}), true, "x", None).is_err());
    }
}
