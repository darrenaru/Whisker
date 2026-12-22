//! Live diff — port of Coucou's core/diff.ts (DiffEngine.swift), MIT, see THIRD-PARTY-LICENSES.md.
//!
//! Line diff (LCS) with 3-line context hunks for the Edit / MultiEdit / Write
//! tool calls the hooks see. Beyond 200 KB or 4 000 lines, or when the LCS
//! table would pass a million cells, only the +N −M counts are kept.
//! Also home to `to_one_line` (an agent's final message → one plain line) and
//! the session ticker's `Step`.

use serde_json::Value;

use crate::core::activity::Activity;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffKind {
    Context,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffKind,
    pub text: String,
    /// 1-based; 0 for pure adds.
    pub orig_line: usize,
    /// 1-based; 0 for pure removes.
    pub new_line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffHunk {
    pub orig_start: usize,
    pub new_start: usize,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff {
    /// Assigned when stored for a pill.
    pub id: u64,
    pub path: String,
    pub added: usize,
    pub removed: usize,
    pub hunks: Vec<DiffHunk>,
    pub too_large: bool,
    pub is_new_file: bool,
}

pub const DIFF_MAX_BYTES: usize = 200 * 1024;
pub const DIFF_MAX_LINES: usize = 4000;
const DIFF_MAX_CELLS: usize = 1_000_000;
const CONTEXT: usize = 3;

/// Last path component, Windows or POSIX separators.
pub fn file_name(path: &str) -> &str {
    path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or_default()
}

fn split_lines(text: &str) -> Vec<String> {
    let mut parts: Vec<String> = text.replace("\r\n", "\n").split('\n').map(str::to_string).collect();
    if parts.last().is_some_and(String::is_empty) {
        parts.pop();
    }
    parts
}

pub fn from_edit(old: &str, new: &str, path: &str) -> FileDiff {
    if old.len() + new.len() > DIFF_MAX_BYTES {
        return count_fallback(old, new, path);
    }
    let a = split_lines(old);
    let b = split_lines(new);
    if a.len() + b.len() > DIFF_MAX_LINES || a.len() * b.len() > DIFF_MAX_CELLS {
        return count_fallback(old, new, path);
    }
    let flat = build_diff_lines(&a, &b);
    let added = flat.iter().filter(|l| l.kind == DiffKind::Added).count();
    let removed = flat.iter().filter(|l| l.kind == DiffKind::Removed).count();
    FileDiff {
        id: 0,
        path: path.into(),
        added,
        removed,
        hunks: build_hunks(&flat, CONTEXT),
        too_large: false,
        is_new_file: false,
    }
}

pub fn from_new(content: &str, path: &str) -> FileDiff {
    if content.len() > DIFF_MAX_BYTES {
        let n = content.split('\n').count();
        return FileDiff { id: 0, path: path.into(), added: n, removed: 0, hunks: vec![], too_large: true, is_new_file: true };
    }
    let lines = split_lines(content);
    if lines.len() > DIFF_MAX_LINES {
        let n = lines.len();
        return FileDiff { id: 0, path: path.into(), added: n, removed: 0, hunks: vec![], too_large: true, is_new_file: true };
    }
    let diff_lines: Vec<DiffLine> = lines
        .into_iter()
        .enumerate()
        .map(|(i, text)| DiffLine { kind: DiffKind::Added, text, orig_line: 0, new_line: i + 1 })
        .collect();
    let added = diff_lines.len();
    let hunks = if diff_lines.is_empty() {
        vec![]
    } else {
        vec![DiffHunk { orig_start: 0, new_start: 1, lines: diff_lines }]
    };
    FileDiff { id: 0, path: path.into(), added, removed: 0, hunks, too_large: false, is_new_file: true }
}

/// The diff of one Edit, MultiEdit or Write tool call, or None when the call
/// changes nothing (or is not a file edit).
pub fn build_file_diff(tool: &str, input: &Value) -> Option<FileDiff> {
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    let path = s(input, "file_path");
    match tool {
        "Edit" => {
            let (old, new, path) = (s(input, "old_string")?, s(input, "new_string")?, path?);
            if old.is_empty() && new.is_empty() {
                return None;
            }
            let d = from_edit(&old, &new, &path);
            (d.added > 0 || d.removed > 0).then_some(d)
        }
        "MultiEdit" => {
            let path = path?;
            let edits = input.get("edits")?.as_array()?;
            let (mut added, mut removed, mut too_large) = (0, 0, false);
            let mut hunks = vec![];
            for e in edits {
                let (Some(old), Some(new)) = (s(e, "old_string"), s(e, "new_string")) else { continue };
                let d = from_edit(&old, &new, &path);
                added += d.added;
                removed += d.removed;
                too_large |= d.too_large;
                hunks.extend(d.hunks);
            }
            (added > 0 || removed > 0)
                .then_some(FileDiff { id: 0, path, added, removed, hunks, too_large, is_new_file: false })
        }
        "Write" => {
            let (content, path) = (s(input, "content")?, path?);
            if content.is_empty() {
                return None;
            }
            let d = from_new(&content, &path);
            (d.added > 0 || d.removed > 0).then_some(d)
        }
        _ => None,
    }
}

fn build_diff_lines(a: &[String], b: &[String]) -> Vec<DiffLine> {
    let (m, n) = (a.len(), b.len());
    let w = n + 1;
    let mut dp = vec![0u16; (m + 1) * w];
    for i in 1..=m {
        for j in 1..=n {
            dp[i * w + j] = if a[i - 1] == b[j - 1] {
                dp[(i - 1) * w + j - 1] + 1
            } else {
                dp[(i - 1) * w + j].max(dp[i * w + j - 1])
            };
        }
    }
    let mut matches = vec![];
    let (mut i, mut j) = (m, n);
    while i > 0 && j > 0 {
        if a[i - 1] == b[j - 1] {
            matches.push((i - 1, j - 1));
            i -= 1;
            j -= 1;
        } else if dp[(i - 1) * w + j] >= dp[i * w + j - 1] {
            i -= 1;
        } else {
            j -= 1;
        }
    }
    matches.reverse();
    let mut out = vec![];
    let removed = |k: usize| DiffLine { kind: DiffKind::Removed, text: a[k].clone(), orig_line: k + 1, new_line: 0 };
    let added = |k: usize| DiffLine { kind: DiffKind::Added, text: b[k].clone(), orig_line: 0, new_line: k + 1 };
    let (mut po, mut pn) = (0usize, 0usize);
    for (oi, ni) in matches {
        out.extend((po..oi).map(removed));
        out.extend((pn..ni).map(added));
        out.push(DiffLine { kind: DiffKind::Context, text: a[oi].clone(), orig_line: oi + 1, new_line: ni + 1 });
        po = oi + 1;
        pn = ni + 1;
    }
    out.extend((po..m).map(removed));
    out.extend((pn..n).map(added));
    out
}

fn build_hunks(lines: &[DiffLine], context: usize) -> Vec<DiffHunk> {
    let mut merged: Vec<(usize, usize)> = vec![];
    for (i, line) in lines.iter().enumerate() {
        if line.kind == DiffKind::Context {
            continue;
        }
        let start = i.saturating_sub(context);
        let end = (i + context).min(lines.len() - 1);
        match merged.last_mut() {
            Some(last) if start <= last.1 + 1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
        .into_iter()
        .map(|(s, e)| {
            let hl = lines[s..=e].to_vec();
            DiffHunk {
                orig_start: hl.iter().find(|l| l.orig_line > 0).map_or(1, |l| l.orig_line),
                new_start: hl.iter().find(|l| l.new_line > 0).map_or(1, |l| l.new_line),
                lines: hl,
            }
        })
        .collect()
}

fn count_fallback(old: &str, new: &str, path: &str) -> FileDiff {
    let a: Vec<&str> = old.split('\n').collect();
    let b: Vec<&str> = new.split('\n').collect();
    let sa: std::collections::HashSet<&str> = a.iter().copied().collect();
    let sb: std::collections::HashSet<&str> = b.iter().copied().collect();
    let added = b.iter().filter(|l| !l.is_empty() && !sa.contains(*l)).count();
    let removed = a.iter().filter(|l| !l.is_empty() && !sb.contains(*l)).count();
    FileDiff { id: 0, path: path.into(), added, removed, hunks: vec![], too_large: true, is_new_file: false }
}

/// A possibly multi-line Markdown message as one line of plain text: the first
/// non-empty paragraph, without emphasis, backticks, headings or list markers.
pub fn to_one_line(text: &str, max_chars: usize) -> String {
    let mut paragraphs: Vec<Vec<&str>> = vec![];
    let mut current: Vec<&str> = vec![];
    let normalised = text.replace("\r\n", "\n");
    for line in normalised.split('\n') {
        let t = line.trim_matches([' ', '\t']);
        let hr = t.len() >= 3 && (t.chars().all(|c| c == '-') || t.chars().all(|c| c == '*') || t.chars().all(|c| c == '_'));
        if t.is_empty() || hr || t.starts_with('|') {
            if !current.is_empty() {
                paragraphs.push(std::mem::take(&mut current));
            }
        } else {
            current.push(line);
        }
    }
    if !current.is_empty() {
        paragraphs.push(current);
    }
    for para in paragraphs {
        let s = para.join("\n").replace("**", "").replace("__", "").replace('`', "");
        let mut processed: Vec<String> = vec![];
        for line in s.split('\n') {
            let mut l = line.trim_start_matches('#').trim_matches([' ', '\t']).to_string();
            if let Some(rest) = l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")).or_else(|| l.strip_prefix("• ")) {
                l = rest.to_string();
            } else {
                let digits = l.chars().take_while(char::is_ascii_digit).count();
                if digits > 0 && l[digits..].starts_with('.') {
                    let rest = &l[digits + 1..];
                    if rest.starts_with(char::is_whitespace) {
                        l = rest.trim_start().to_string();
                    }
                }
            }
            let l = l.trim_matches([' ', '\t']).to_string();
            if !l.is_empty() {
                processed.push(l);
            }
        }
        let collapsed = processed.join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
        if !collapsed.is_empty() {
            return collapsed.chars().take(max_chars).collect();
        }
    }
    String::new()
}

/// One line of a session's ticker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Text(String),
    /// A tool at work (or failed), with its icon.
    Tool(Activity),
    /// A file edit: name, counts, and the stored diff's id.
    Diff { file: String, added: usize, removed: usize, diff_id: u64 },
}

impl Step {
    pub fn text(&self) -> Option<String> {
        match self {
            Step::Text(s) => Some(s.clone()),
            Step::Tool(a) => Some(a.line()),
            Step::Diff { .. } => None,
        }
    }
}

/// The last step that is text, never a diff.
pub fn last_text_step(steps: &[Step]) -> Option<String> {
    steps.iter().rev().find_map(Step::text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_edit_counts_and_hunks() {
        let d = from_edit("a\nb\nc\n", "a\nB\nc\nd\n", "/p/x.rs");
        assert_eq!((d.added, d.removed), (2, 1));
        assert_eq!(d.hunks.len(), 1);
        assert!(!d.too_large);
    }

    #[test]
    fn tool_calls_become_diffs_or_nothing() {
        let e = build_file_diff("Edit", &json!({"file_path":"/a.ts","old_string":"x","new_string":"y"})).unwrap();
        assert_eq!((e.added, e.removed), (1, 1));
        assert!(build_file_diff("Edit", &json!({"file_path":"/a.ts","old_string":"x","new_string":"x"})).is_none());
        let w = build_file_diff("Write", &json!({"file_path":"/n.md","content":"1\n2\n3"})).unwrap();
        assert!(w.is_new_file);
        assert_eq!(w.added, 3);
        let m = build_file_diff(
            "MultiEdit",
            &json!({"file_path":"/m.rs","edits":[{"old_string":"a","new_string":"b"},{"old_string":"c","new_string":"c\nd"}]}),
        )
        .unwrap();
        assert_eq!((m.added, m.removed), (2, 1));
        assert!(build_file_diff("Bash", &json!({"command":"ls"})).is_none());
    }

    #[test]
    fn big_edits_only_count() {
        let big = "line\n".repeat(5000);
        let d = from_edit(&big, "x", "/b");
        assert!(d.too_large);
        assert!(d.hunks.is_empty());
    }

    #[test]
    fn one_line_keeps_the_first_paragraph_in_plain_text() {
        assert_eq!(to_one_line("## Done\n\n- more", 200), "Done");
        assert_eq!(to_one_line("**Fixed** the `bug`\nin two places\n\nDetails…", 200), "Fixed the bug in two places");
        assert_eq!(to_one_line("1. First\n2. Second", 200), "First Second");
        assert_eq!(to_one_line("---\n| a | b |\n\n", 200), "");
        assert_eq!(to_one_line("abcdef", 3), "abc");
    }

    #[test]
    fn file_names_from_either_separator() {
        assert_eq!(file_name(r"C:\p\src\main.rs"), "main.rs");
        assert_eq!(file_name("/p/src/"), "src");
    }
}
