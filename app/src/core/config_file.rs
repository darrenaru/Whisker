//! One careful writer for every config file Whisker touches — port of Coucou's
//! config_file.rs (MIT, see THIRD-PARTY-LICENSES.md). The rules, applied once for all of
//! them: read strictly (a file that does not parse is never replaced), refuse
//! unexpected types, show a diff, take a dated backup that must succeed, check
//! the files are still the ones the diff was made from, and write atomically.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::core::clock;

/// Text in (`None`: no file) → text out (`None`: the file goes).
pub type Edit = Box<dyn Fn(Option<&str>) -> Result<Option<String>, String>>;

pub struct FileEdit {
    pub path: PathBuf,
    pub edit: Edit,
}

pub struct Plan {
    /// One diff per file, each headed by its path.
    pub diff: String,
    pub fingerprint: String,
    pub changes: bool,
}

/// The file's bytes, `None` when there is none.
pub fn read(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn text_of(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes)).to_string()
}

/// JSON text as a value: empty is `Null`, anything that does not parse is refused.
pub fn parse_json(text: Option<&str>, label: &str) -> Result<Value, String> {
    match text {
        None => Ok(Value::Null),
        Some(t) if t.trim().is_empty() => Ok(Value::Null),
        Some(t) => serde_json::from_str(t).map_err(|e| format!("{label} does not parse ({e}) — Whisker has not touched it.")),
    }
}

pub fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default() + "\n"
}

/// An edit of a JSON file. `change` gets the parsed file (`Null` when there is
/// none) and returns the new value, or `None` to remove the file. A file whose
/// value does not change is left byte for byte as it is.
pub fn json_edit(label: String, change: impl Fn(&Value) -> Result<Option<Value>, String> + 'static) -> Edit {
    Box::new(move |text| {
        let current = parse_json(text, &label)?;
        if !(current.is_object() || current.is_null()) {
            return Err(format!("{label}: the file has an unexpected type — Whisker has not touched it."));
        }
        match change(&current)? {
            Some(next) if next == current && text.is_some() => Ok(text.map(str::to_string)),
            Some(next) => Ok(Some(pretty(&next))),
            None => Ok(None),
        }
    })
}

fn fingerprint_of(bytes: Option<&[u8]>) -> String {
    match bytes {
        None => "none".into(),
        Some(b) => format!("{}:{:016x}", b.len(), b.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, x| (h ^ *x as u64).wrapping_mul(0x100_0000_01b3))),
    }
}

struct Outcome {
    path: PathBuf,
    before: Option<Vec<u8>>,
    after: Option<String>,
}

fn run(edits: &[FileEdit]) -> Result<(Vec<Outcome>, String), String> {
    let mut out = Vec::new();
    let mut fp = String::new();
    for e in edits {
        let before = read(&e.path)?;
        fp.push_str(&fingerprint_of(before.as_deref()));
        fp.push('|');
        let text = before.as_deref().map(text_of);
        let after = (e.edit)(text.as_deref())?;
        out.push(Outcome { path: e.path.clone(), before, after });
    }
    Ok((out, fp))
}

fn changed(o: &Outcome) -> bool {
    match (&o.before, &o.after) {
        (None, None) => false,
        (Some(b), Some(a)) => text_of(b) != *a,
        _ => true,
    }
}

/// What the edits would change, without writing anything.
pub fn preview(edits: &[FileEdit]) -> Result<Plan, String> {
    let (outcomes, fingerprint) = run(edits)?;
    let mut diff = String::new();
    for o in outcomes.iter().filter(|o| changed(o)) {
        let old = o.before.as_deref().map(text_of).unwrap_or_default();
        let new = o.after.clone().unwrap_or_default();
        diff.push_str(&format!("{}{}\n", o.path.display(), if o.after.is_none() { "  (removed)" } else { "" }));
        diff.push_str(&unified(&old, &new));
    }
    let changes = outcomes.iter().any(changed);
    Ok(Plan { diff, fingerprint, changes })
}

/// Writes the edits after a dated backup of each file that changes. Refuses if
/// any file changed since the preview. Returns the backups taken.
pub fn apply(edits: &[FileEdit], fingerprint: &str) -> Result<Vec<PathBuf>, String> {
    let (outcomes, now) = run(edits)?;
    if now != fingerprint {
        return Err("A file changed since the diff was shown — nothing written.".into());
    }
    let stamp = clock::now().compact();
    let mut backups = Vec::new();
    for o in outcomes.iter().filter(|o| changed(o)) {
        if let Some(b) = &o.before {
            let name = o.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            // A backup already there (same file, same second) is never written over.
            let mut bpath = o.path.with_file_name(format!("{name}.whisker-backup-{stamp}"));
            let mut n = 1;
            while bpath.exists() {
                bpath = o.path.with_file_name(format!("{name}.whisker-backup-{stamp}-{n}"));
                n += 1;
            }
            std::fs::write(&bpath, b).map_err(|e| format!("backup failed ({e}) — nothing written."))?;
            backups.push(bpath);
        }
    }
    for o in outcomes.iter().filter(|o| changed(o)) {
        match &o.after {
            Some(text) => {
                if let Some(dir) = o.path.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                }
                let mut tmp = o.path.clone().into_os_string();
                tmp.push(".whisker-tmp");
                let tmp = PathBuf::from(tmp);
                std::fs::write(&tmp, text.as_bytes()).map_err(|e| e.to_string())?;
                std::fs::rename(&tmp, &o.path).map_err(|e| e.to_string())?;
            }
            None => std::fs::remove_file(&o.path).map_err(|e| e.to_string())?,
        }
    }
    Ok(backups)
}

/// A line diff of two texts: changed lines with `+` / `-`, a few lines of context.
pub fn unified(old: &str, new: &str) -> String {
    use crate::core::diff::{from_edit, DiffKind};
    let d = from_edit(old, new, "file");
    let mut out = String::new();
    for h in &d.hunks {
        out.push_str(&format!("@@ -{} +{} @@\n", h.orig_start, h.new_start));
        for l in &h.lines {
            out.push(match l.kind {
                DiffKind::Added => '+',
                DiffKind::Removed => '-',
                DiffKind::Context => ' ',
            });
            out.push_str(&l.text);
            out.push('\n');
        }
    }
    if d.too_large {
        out.push_str(&format!("(+{} −{} lines)\n", d.added, d.removed));
    }
    out
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use serde_json::json;

    /// A fresh, empty folder for one test.
    pub fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("whisker-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn set_a(path: PathBuf) -> FileEdit {
        FileEdit {
            path,
            edit: json_edit("x.json".into(), |v| {
                let mut o = v.as_object().cloned().unwrap_or_default();
                o.insert("a".into(), json!(1));
                Ok(Some(Value::Object(o)))
            }),
        }
    }

    #[test]
    fn writes_after_backup_and_refuses_a_stale_plan() {
        let dir = scratch("cf");
        let path = dir.join("x.json");
        std::fs::write(&path, "{\"b\": 2}").unwrap();
        let edits = [set_a(path.clone())];
        let plan = preview(&edits).unwrap();
        assert!(plan.changes && plan.diff.contains("+  \"a\": 1"), "{}", plan.diff);

        std::fs::write(&path, "{\"b\": 3}").unwrap();
        assert!(apply(&edits, &plan.fingerprint).is_err(), "the file changed in between");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"b\": 3}");

        let plan = preview(&edits).unwrap();
        let backups = apply(&edits, &plan.fingerprint).unwrap();
        assert_eq!(backups.len(), 1);
        assert_eq!(std::fs::read_to_string(&backups[0]).unwrap(), "{\"b\": 3}");
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v, json!({"a": 1, "b": 3}));
        assert!(!preview(&edits).unwrap().changes, "applying twice changes nothing");
    }

    #[test]
    fn broken_json_is_never_replaced() {
        let dir = scratch("cf-broken");
        let path = dir.join("x.json");
        std::fs::write(&path, "{ not json").unwrap();
        assert!(preview(&[set_a(path)]).is_err());
    }
}
