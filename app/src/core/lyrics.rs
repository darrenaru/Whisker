//! Lyrics of the song playing, from LRCLIB (lrclib.net, free, no API key).
//! Ported from whisker-old. Synced lyrics (LRC: a timestamp per line) come
//! first, so the line on screen matches the song; plain lyrics are not shown,
//! since nobody knows when each line is sung.

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crate::core::events::{self, AppEvent};
use crate::platform::http;

#[derive(Debug, Clone)]
pub struct LyricLine {
    /// Seconds from the start of the song.
    pub t: f64,
    pub text: String,
}

#[derive(Debug, Clone, Default)]
pub struct Lyrics {
    pub lines: Vec<LyricLine>,
}

impl Lyrics {
    /// The line sung at `pos` (seconds): its index, text and seconds since it began.
    /// An empty line (a musical break) counts as no lyric.
    pub fn line_at(&self, pos: f64) -> Option<(usize, &str, f64)> {
        let idx = self.lines.partition_point(|l| l.t <= pos);
        if idx == 0 {
            return None;
        }
        let i = idx - 1;
        let line = &self.lines[i];
        if line.text.trim().is_empty() {
            return None;
        }
        // The last line must not stay for ever while the song goes on.
        let next_t = self.lines.get(idx).map(|l| l.t).unwrap_or(line.t + 8.0);
        if pos - line.t > (next_t - line.t).max(1.0) + 1.5 {
            return None;
        }
        Some((i, line.text.as_str(), pos - line.t))
    }
}

/// Cache key: the tidied title and artist.
pub fn lyrics_key(title: &str, artist: &str) -> String {
    let (t, a) = clean_track(title, artist);
    format!("{}|{}", t.to_lowercase(), a.to_lowercase())
}

/// Tidies YouTube/Spotify titles: drops "(Official Video)", "[Lyrics]", "feat."…,
/// and splits "Artist - Title" when the artist is empty or just the channel.
pub fn clean_track(title: &str, artist: &str) -> (String, String) {
    let mut title = title.trim().to_string();
    let mut artist = artist.trim().trim_end_matches(" - Topic").trim().to_string();

    let noisy = [
        "official", "video", "lyric", "lirik", "audio", "mv", "hd", "4k", "visualizer", "live",
        "remaster", "music video", "full",
    ];
    // Drop brackets that only describe the video.
    for (open, close) in [('(', ')'), ('[', ']'), ('【', '】')] {
        let mut cursor = 0usize;
        while cursor < title.len() {
            let Some(a_rel) = title[cursor..].find(open) else { break };
            let a = cursor + a_rel;
            let Some(b_rel) = title[a..].find(close) else { break };
            let b = a + b_rel + close.len_utf8();
            let inner = title[a..b].to_lowercase();
            if noisy.iter().any(|w| inner.contains(w)) || inner.contains("feat") || inner.contains("ft.") {
                title.replace_range(a..b, "");
            } else {
                cursor = b;
            }
        }
    }
    if let Some((left, right)) = title.split_once(" - ") {
        let left = left.trim();
        let right = right.trim();
        if artist.is_empty() || left.to_lowercase().contains(&artist.to_lowercase()) {
            artist = left.to_string();
            title = right.to_string();
        }
    }
    for sep in [" feat.", " ft.", " Feat.", " Ft.", " | "] {
        if let Some(i) = title.find(sep) {
            title.truncate(i);
        }
    }
    (title.trim().to_string(), artist.trim().to_string())
}

/// Fetches on a thread of its own; the answer comes back as `AppEvent::Lyrics`.
pub fn fetch_async(key: String, title: String, artist: String, duration: f64) {
    thread::spawn(move || {
        let (t, a) = clean_track(&title, &artist);
        let result = fetch_lrclib(&t, &a, duration).map(Arc::new);
        events::send(AppEvent::Lyrics { key, result });
    });
}

fn get(url: &str) -> Option<serde_json::Value> {
    http::get_json(url, &[], Duration::from_secs(8)).ok()
}

/// Percent-encodes a query value (RFC 3986 unreserved characters stay).
fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn fetch_lrclib(title: &str, artist: &str, duration: f64) -> Option<Lyrics> {
    if title.is_empty() {
        return None;
    }
    // 1. An exact match (title + artist + duration).
    if !artist.is_empty() {
        let mut url = format!(
            "https://lrclib.net/api/get?track_name={}&artist_name={}",
            enc(title),
            enc(artist)
        );
        if duration > 1.0 {
            url.push_str(&format!("&duration={}", duration.round() as i64));
        }
        if let Some(l) = get(&url).as_ref().and_then(lyrics_from_json) {
            return Some(l);
        }
    }

    // 2. Else search, and take the synced result closest in duration.
    let mut url = format!("https://lrclib.net/api/search?track_name={}", enc(title));
    if !artist.is_empty() {
        url.push_str(&format!("&artist_name={}", enc(artist)));
    }
    let v = get(&url)?;
    let arr = v.as_array()?;
    let best = arr
        .iter()
        .filter(|x| x.get("syncedLyrics").and_then(|s| s.as_str()).is_some_and(|s| !s.is_empty()))
        .min_by_key(|x| {
            let d = x.get("duration").and_then(|d| d.as_f64()).unwrap_or(0.0);
            if duration > 1.0 {
                ((d - duration).abs() * 10.0) as i64
            } else {
                0
            }
        })?;
    if duration > 1.0 {
        let d = best.get("duration").and_then(|d| d.as_f64()).unwrap_or(duration);
        if (d - duration).abs() > 15.0 {
            return None;
        }
    }
    lyrics_from_json(best)
}

fn lyrics_from_json(v: &serde_json::Value) -> Option<Lyrics> {
    if v.get("instrumental").and_then(|b| b.as_bool()) == Some(true) {
        return Some(Lyrics { lines: Vec::new() });
    }
    let synced = v.get("syncedLyrics")?.as_str()?;
    let lines = parse_lrc(synced);
    if lines.is_empty() {
        None
    } else {
        Some(Lyrics { lines })
    }
}

/// Reads LRC: `[mm:ss.xx] text`, with one or more timestamps per line.
pub fn parse_lrc(src: &str) -> Vec<LyricLine> {
    let mut out = Vec::new();
    for raw in src.lines() {
        let mut rest = raw.trim();
        let mut stamps = Vec::new();
        while let Some(stripped) = rest.strip_prefix('[') {
            let Some(end) = stripped.find(']') else { break };
            let tag = &stripped[..end];
            rest = &stripped[end + 1..];
            if let Some(t) = parse_stamp(tag) {
                stamps.push(t);
            }
        }
        let text = rest.trim().to_string();
        for t in stamps {
            out.push(LyricLine { t, text: text.clone() });
        }
    }
    out.sort_by(|a, b| a.t.partial_cmp(&b.t).unwrap_or(std::cmp::Ordering::Equal));
    out
}

fn parse_stamp(tag: &str) -> Option<f64> {
    let (m, s) = tag.split_once(':')?;
    let m: f64 = m.trim().parse().ok()?;
    let s: f64 = s.trim().replace(',', ".").parse().ok()?;
    if !m.is_finite() || !s.is_finite() || m < 0.0 || s < 0.0 {
        return None;
    }
    Some(m * 60.0 + s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lrc_and_finds_line() {
        let l = Lyrics {
            lines: parse_lrc("[00:01.00]Halo\n[00:03.50][00:10.00]Lagi\n[00:05.00]\n"),
        };
        assert_eq!(l.lines.len(), 4);
        assert!(l.line_at(0.5).is_none());
        assert_eq!(l.line_at(2.0).unwrap().1, "Halo");
        assert_eq!(l.line_at(4.0).unwrap().1, "Lagi");
        assert!(l.line_at(6.0).is_none());
        assert_eq!(l.line_at(10.5).unwrap().1, "Lagi");
    }

    #[test]
    fn cleans_youtube_titles() {
        let (t, a) = clean_track("Tulus - Hati-Hati di Jalan (Official Music Video)", "Tulus");
        assert_eq!(t, "Hati-Hati di Jalan");
        assert_eq!(a, "Tulus");
        let (t, a) = clean_track("Monokrom [Lirik]", "TULUS - Topic");
        assert_eq!(t, "Monokrom");
        assert_eq!(a, "TULUS");
    }
}
