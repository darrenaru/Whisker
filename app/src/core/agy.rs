// Ported from Whisker's agy_approvals.rs (MIT, see THIRD-PARTY-LICENSES.md).
// Approve Antigravity commands from the island (Settings → Agents → Antigravity, off by
// default). Port of the Mac's HookServer.agyApprovalGate (PR #934).
//
// Antigravity has no permission-request event: it runs its PreToolUse hook before its own
// permission check and waits for the hook's `decision`. The relay (hook/src/main.rs) sends
// that event tagged `whisker_kind: "agy_pre_tool"` and reads one line back:
//   * `ask` at once — this module found no reason for a card, and Antigravity decides;
//   * or `pending` once the card is up, then `allow`, `deny` or `ask` (pipe.rs).
// Only a click on Allow ever lets a command run. No click, Reply in terminal, Whisker closed
// or slow: "ask", and Antigravity shows its own prompt as if Whisker were not there.

use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use crate::core::agy_rules::{AgyRules, Verdict};

/// The PreToolUse hook needs this long (seconds) for a card to wait for a click: the hooks
/// Whisker wrote before had 10 s and must be installed again (agents.rs writes 120).
pub const HOOK_TIMEOUT: u64 = 120;

/// What the relay tags the PreToolUse events it waits on with.
pub const KIND: &str = "agy_pre_tool";

/// A command to put on the card, and how long it may wait there.
#[derive(Debug, PartialEq)]
pub struct Gate {
    pub command: String,
    pub wait: Duration,
}

/// The card to show when Antigravity is about to run a shell command none of its rules
/// covers; None when Antigravity decides on its own. `enabled` is the setting, `home`
/// holds Antigravity's `.gemini` folder.
pub fn gate(payload: &Value, enabled: bool, home: &Path) -> Option<Gate> {
    if !enabled || payload.get("whisker_agent").and_then(Value::as_str) != Some("antigravity") {
        return None;
    }
    let tool = payload.get("tool_name").and_then(Value::as_str).unwrap_or_default();
    if tool != "run_command" && !tool.ends_with(":run_command") {
        return None;
    }
    // The relay shortens long strings: a command that was cut is not one to approve
    // without seeing it whole, nor one the rules could read.
    if payload.get("whisker_command_cut").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let command = payload
        .get("tool_input")
        .and_then(|i| i.get("command"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    // Nor is one with characters the card's single line would hide or reorder.
    if command.is_empty() || command.chars().any(unseen) {
        return None;
    }
    // Whisker gives up 10 s before Antigravity stops waiting for the hook.
    let timeout = pre_tool_timeout(home).filter(|t| *t >= HOOK_TIMEOUT)?;
    let cwd = payload.get("cwd").and_then(Value::as_str).unwrap_or_default();
    if AgyRules::load(home, cwd).verdict(&command) != Verdict::Unknown {
        return None;
    }
    Some(Gate { command, wait: Duration::from_secs((timeout - 10).min(110)) })
}

/// New lines and other control characters, zero-width and text-direction ones.
pub fn unseen(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{AD}' | '\u{61C}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}')
}

/// Whisker's hook is there and waits long enough for a card.
pub fn ready(home: &Path) -> bool {
    pre_tool_timeout(home).is_some_and(|t| t >= HOOK_TIMEOUT)
}

/// Timeout (seconds) of Whisker's PreToolUse hook in ~/.gemini/config/hooks.json, None if
/// it is not there.
fn pre_tool_timeout(home: &Path) -> Option<u64> {
    let bytes = std::fs::read(home.join(".gemini").join("config").join("hooks.json")).ok()?;
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    let root: Value = serde_json::from_slice(bytes).ok()?;
    let groups = root.get("whisker")?.get("PreToolUse")?.as_array()?;
    groups
        .iter()
        .filter_map(|g| g.get("hooks").and_then(Value::as_array))
        .flatten()
        .find(|h| h.get("command").and_then(Value::as_str).is_some_and(|c| c.contains("whisker-hook")))
        // Antigravity's default when no timeout is written is 30 s.
        .map(|h| h.get("timeout").and_then(Value::as_f64).map_or(30, |t| t.max(0.0) as u64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn home(name: &str, hooks: Option<&str>) -> std::path::PathBuf {
        let home = std::env::temp_dir().join(format!(
            "whisker-agy-gate-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let config = home.join(".gemini").join("config");
        std::fs::create_dir_all(&config).unwrap();
        if let Some(hooks) = hooks {
            std::fs::write(config.join("hooks.json"), hooks).unwrap();
        }
        std::fs::create_dir_all(home.join(".gemini").join("antigravity-cli")).unwrap();
        std::fs::write(
            home.join(".gemini/antigravity-cli/settings.json"),
            r#"{"permissions":{"allow":["command(ls)"],"deny":["command(rm -rf)"]}}"#,
        )
        .unwrap();
        home
    }

    fn hooks(timeout: Option<u64>) -> String {
        let t = timeout.map(|t| format!(r#","timeout":{t}"#)).unwrap_or_default();
        format!(r#"{{"whisker":{{"PreToolUse":[{{"matcher":"*","hooks":[{{"type":"command","command":"/x/whisker-hook --agent antigravity PreToolUse"{t}}}]}}]}}}}"#)
    }

    fn run(command: &str) -> Value {
        json!({ "whisker_agent": "antigravity", "whisker_kind": KIND, "tool_name": "run_command",
                "tool_input": { "command": command }, "cwd": "/work" })
    }

    #[test]
    fn only_a_command_no_rule_covers_waits_on_the_card() {
        let h = home("cover", Some(&hooks(Some(120))));
        let gate = gate(&run("npm install"), true, &h).expect("card");
        assert_eq!(gate, Gate { command: "npm install".into(), wait: Duration::from_secs(110) });
        // Antigravity's own rules decide these.
        assert_eq!(super::gate(&run("ls -la"), true, &h), None);
        assert_eq!(super::gate(&run("rm -rf build"), true, &h), None);
        // Namespaced tool names are the same tool.
        let mut ns = run("npm install");
        ns["tool_name"] = json!("default_api:run_command");
        assert!(super::gate(&ns, true, &h).is_some());
        let _ = std::fs::remove_dir_all(&h);
    }

    #[test]
    fn nothing_waits_when_it_is_off_or_not_a_command() {
        let h = home("off", Some(&hooks(Some(120))));
        assert_eq!(gate(&run("npm install"), false, &h), None);
        for (key, value) in [
            ("whisker_agent", json!("gemini")),
            ("tool_name", json!("write_to_file")),
            ("tool_input", json!({ "command": "   " })),
            ("tool_input", json!({})),
            ("whisker_command_cut", json!(true)),
            ("tool_input", json!({ "command": "npm install\nrm -rf ~" })),
            ("tool_input", json!({ "command": "npm install \u{202E}fr- mr" })),
        ] {
            let mut p = run("npm install");
            p[key] = value;
            assert_eq!(gate(&p, true, &h), None, "{key}");
        }
        let _ = std::fs::remove_dir_all(&h);
    }

    #[test]
    fn hooks_from_an_older_coucou_never_wait() {
        for (name, hooks_json) in [("old", Some(hooks(Some(10)))), ("default", Some(hooks(None))), ("none", None)] {
            let h = home(name, hooks_json.as_deref());
            assert_eq!(gate(&run("npm install"), true, &h), None, "{name}");
            let _ = std::fs::remove_dir_all(&h);
        }
        let h = home("short", Some(&hooks(None)));
        assert_eq!(pre_tool_timeout(&h), Some(30));
        assert!(!ready(&h));
        let _ = std::fs::remove_dir_all(&h);
        // A longer hook still gives up 10 s before it, and never after 110 s.
        let h = home("long", Some(&hooks(Some(600))));
        assert_eq!(gate(&run("npm install"), true, &h).unwrap().wait, Duration::from_secs(110));
        let _ = std::fs::remove_dir_all(&h);
    }
}
