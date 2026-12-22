//! Files dropped on the island are copied into %LOCALAPPDATA%\Whisker\inbox,
//! so the original is never touched and the copy survives the drag source
//! going away — port of Coucou's files.rs (MIT, see THIRD-PARTY-LICENSES.md). Copies older
//! than a week are swept. Only paths Windows delivered through a real drop
//! (WM_DROPFILES) ever get here.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::core::chat::FileContext;
use crate::platform::win;

const KEEP_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);

pub fn inbox_dir() -> PathBuf {
    win::local_dir().join("inbox")
}

/// A dropped file, as the island shows it.
#[derive(Clone, Debug)]
pub struct Dropped {
    pub file: FileContext,
    pub size: u64,
}

pub fn ingest(source: &Path) -> Result<Dropped, String> {
    ingest_into(source, &inbox_dir())
}

fn ingest_into(src: &Path, dir: &Path) -> Result<Dropped, String> {
    let meta = std::fs::metadata(src).map_err(|e| format!("Cannot read {}: {e}", src.display()))?;
    if meta.is_dir() {
        return Err("Folders can't be dropped yet.".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let name = src.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
    let mut dest = dir.join(&name);
    if dest.exists() {
        let stem = src.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let ext = src.extension().map(|s| format!(".{}", s.to_string_lossy())).unwrap_or_default();
        for i in 2..1000 {
            let candidate = dir.join(format!("{stem} ({i}){ext}"));
            if !candidate.exists() {
                dest = candidate;
                break;
            }
        }
    }
    std::fs::copy(src, &dest).map_err(|e| format!("Cannot copy: {e}"))?;
    // The copy keeps the source's timestamps: an old file would be swept at
    // once. The inbox ages from when Whisker copied it.
    if let Ok(f) = std::fs::File::options().write(true).open(&dest) {
        let _ = f.set_modified(SystemTime::now());
    }
    sweep(dir);
    Ok(Dropped { file: FileContext { name, path: dest }, size: meta.len() })
}

fn sweep(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        let Ok(copied) = meta.modified() else { continue };
        if now.duration_since(copied).map(|age| age > KEEP_FOR).unwrap_or(false) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// `12 KB`, `3.4 MB`.
pub fn human_size(n: u64) -> String {
    match n {
        0..=1023 => format!("{n} B"),
        1024..=1_048_575 => format!("{} KB", n / 1024),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config_file::tests::scratch;

    #[test]
    fn a_drop_is_copied_never_overwritten_and_ages_from_the_copy() {
        let dir = scratch("inbox");
        let inbox = dir.join("inbox");
        let src = dir.join("note.txt");
        std::fs::write(&src, b"hello").unwrap();
        let first = ingest_into(&src, &inbox).unwrap();
        assert_eq!(first.file.name, "note.txt");
        std::fs::write(&src, b"second").unwrap();
        let second = ingest_into(&src, &inbox).unwrap();
        assert_ne!(first.file.path, second.file.path);
        assert_eq!(std::fs::read(&first.file.path).unwrap(), b"hello");
        assert!(ingest_into(&dir, &inbox).is_err(), "folders are refused");

        let old = dir.join("ancient.txt");
        std::fs::write(&old, b"old").unwrap();
        std::fs::File::options().write(true).open(&old).unwrap().set_modified(SystemTime::now() - KEEP_FOR * 2).unwrap();
        let aged = ingest_into(&old, &inbox).unwrap();
        assert!(aged.file.path.exists(), "a file copied just now is not swept");
        assert_eq!(human_size(2048), "2 KB");
    }
}
