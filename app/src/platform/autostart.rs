//! Start with Windows. An install may have made a logon task named "Whisker";
//! when there is one it is what gets turned on and off. Otherwise the usual
//! per-user Run key is used.

use std::process::Command;

use crate::platform::win;

const TASK: &str = "Whisker";
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

fn run(program: &str, args: &[&str]) -> Option<String> {
    let mut c = Command::new(program);
    c.args(args);
    win::no_console(&mut c);
    let out = c.output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).to_string())
}

/// `Some(enabled)` when the logon task exists.
fn task_enabled() -> Option<bool> {
    let csv = run("schtasks", &["/Query", "/TN", TASK, "/FO", "CSV", "/NH"])?;
    // "\Whisker","N/A","Ready" — the status is "Disabled" when it is off.
    Some(!csv.contains("\"Disabled\""))
}

fn run_key_present() -> bool {
    run("reg", &["query", RUN_KEY, "/v", TASK]).is_some()
}

pub fn enabled() -> bool {
    task_enabled() == Some(true) || run_key_present()
}

pub fn set(on: bool) -> Result<(), String> {
    let fail = || if on { "Could not turn on start with Windows.".to_string() } else { "Could not turn off start with Windows.".to_string() };
    if task_enabled().is_some() {
        run("schtasks", &["/Change", "/TN", TASK, if on { "/ENABLE" } else { "/DISABLE" }]).ok_or_else(fail)?;
        if !on && run_key_present() {
            run("reg", &["delete", RUN_KEY, "/v", TASK, "/f"]).ok_or_else(fail)?;
        }
        return Ok(());
    }
    if on {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let value = format!("\"{}\"", exe.display());
        run("reg", &["add", RUN_KEY, "/v", TASK, "/t", "REG_SZ", "/d", &value, "/f"]).ok_or_else(fail)?;
    } else if run_key_present() {
        run("reg", &["delete", RUN_KEY, "/v", TASK, "/f"]).ok_or_else(fail)?;
    }
    Ok(())
}
