//! Small append-only log at %LOCALAPPDATA%\Whisker\whisker.log (Coucou's log.rs).
//! Nothing leaves the machine.

use std::io::Write;

pub fn line(message: impl AsRef<str>) {
    if cfg!(test) {
        return;
    }
    let dir = crate::platform::win::local_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join("whisker.log");
    // Keep it from growing forever: start fresh past ~1 MB.
    if std::fs::metadata(&path).map(|m| m.len() > 1_000_000).unwrap_or(false) {
        let _ = std::fs::remove_file(&path);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let stamp = crate::core::clock::now().stamp();
        let _ = writeln!(file, "{stamp} {}", message.as_ref());
    }
}
