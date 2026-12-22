//! The clipboard manager's history: everything copied (text, pictures,
//! files), newest first, pinned items kept on top and never trimmed. Kept in
//! %LOCALAPPDATA%\Whisker\clipboard (history.json, one PNG per picture and a
//! small thumbnail beside it) — on this PC only, never roamed or uploaded.
//!
//! The clipboard itself is read and written by `platform::clipboard`; this
//! module only decides what the history becomes.

use crate::core::geom::Pixmap;
use crate::platform::wic;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::core::textfield::TextField;
use crate::platform::clipboard::Content;

/// The thumbnail's box, in pixels (2× the size it is drawn at).
const THUMB_W: u32 = 112;
const THUMB_H: u32 = 72;
pub const DEFAULT_MAX: usize = 100;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Kind {
    Text { text: String },
    /// `file` is the PNG's name inside the history folder.
    Image { file: String, w: u32, h: u32, hash: u64 },
    Files { paths: Vec<String> },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Clip {
    pub id: u64,
    pub kind: Kind,
    /// The app it was copied from ("" when Windows did not say).
    #[serde(default)]
    pub app: String,
    /// When it was copied last (Unix ms).
    pub at_ms: u64,
    #[serde(default)]
    pub pinned: bool,
    /// A picture's thumbnail, premultiplied, ready to draw.
    #[serde(skip)]
    pub thumb: Option<Arc<Pixmap>>,
}

impl Clip {
    /// One line to show for it.
    pub fn title(&self) -> String {
        match &self.kind {
            Kind::Text { text } => {
                let mut line = String::new();
                for word in text.split_whitespace() {
                    if !line.is_empty() {
                        line.push(' ');
                    }
                    line.push_str(word);
                    // Longer than any row: a big text is not read to its end.
                    if line.len() > 2000 {
                        break;
                    }
                }
                line
            }
            Kind::Image { w, h, .. } => format!("{} {w}×{h}", crate::core::i18n::t("Image")),
            Kind::Files { paths } => {
                let names: Vec<&str> = paths.iter().map(|p| p.rsplit(['\\', '/']).next().unwrap_or(p)).collect();
                names.join(", ")
            }
        }
    }

    fn matches(&self, q: &str) -> bool {
        let hit = |s: &str| s.to_lowercase().contains(q);
        hit(&self.app)
            || match &self.kind {
                Kind::Text { text } => hit(text),
                Kind::Image { .. } => hit(&crate::core::i18n::t("Image")) || hit("image"),
                Kind::Files { paths } => paths.iter().any(|p| hit(p)),
            }
    }
}

#[derive(Default)]
pub struct Clips {
    /// Newest first (pinned ones are shown on top, see `visible`).
    pub items: Vec<Clip>,
    /// Where the history lives (None: in memory only — tests, the snapshot).
    pub dir: Option<PathBuf>,
    pub query: TextField,
    pub scroll: f32,
    /// The highlighted row among the visible ones (arrow keys, Enter).
    pub selected: usize,
    /// The search line has the keyboard.
    pub typing: bool,
    /// What just happened, for the bottom line (text, is an error).
    pub status: Option<(String, bool)>,
    /// The first click on Clear arms it; a second one within 3 s clears.
    pub clear_armed: Option<Instant>,
    /// The clipboard's sequence number after Whisker's own write: that
    /// change is not a new copy.
    pub own_seq: Option<u32>,
    /// The item just copied back, and when (it flashes).
    pub flash: Option<(u64, Instant)>,
    next_id: u64,
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

pub fn default_dir() -> PathBuf {
    crate::platform::win::local_dir().join("clipboard")
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

impl Clips {
    pub fn new() -> Self {
        Self { query: TextField::new(200), ..Default::default() }
    }

    /// The history saved in `dir` (an empty one if there is none yet).
    pub fn load(dir: PathBuf) -> Self {
        let mut c = Self::new();
        if let Ok(bytes) = std::fs::read(dir.join("history.json")) {
            c.items = serde_json::from_slice(&bytes).unwrap_or_default();
        }
        // A picture whose file is gone can't be copied back.
        c.items.retain(|i| match &i.kind {
            Kind::Image { file, .. } => dir.join(file).exists(),
            _ => true,
        });
        for i in &mut c.items {
            if let Kind::Image { file, .. } = &i.kind {
                i.thumb = wic::read_png(&dir.join(thumb_name(file))).ok().and_then(|(w, h, px)| pixmap(w, h, &px)).map(Arc::new);
            }
        }
        c.next_id = c.items.iter().map(|i| i.id).max().unwrap_or(0) + 1;
        c.dir = Some(dir);
        c
    }

    fn save(&self) {
        let Some(dir) = &self.dir else { return };
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(dir)?;
            let tmp = dir.join("history.json.tmp");
            std::fs::write(&tmp, serde_json::to_vec(&self.items).map_err(std::io::Error::other)?)?;
            std::fs::rename(tmp, dir.join("history.json"))
        };
        if let Err(e) = write() {
            crate::core::log::line(format!("clipboard save: {e}"));
        }
    }

    /// Something was copied. Copying the same thing again brings it back to
    /// the top (a pin stays). The oldest unpinned items beyond `max` go.
    pub fn add(&mut self, content: Content, app: String, at_ms: u64, max: usize) {
        let (kind, image) = match content {
            Content::Text(text) => (Kind::Text { text }, None),
            Content::Files(paths) => (Kind::Files { paths }, None),
            Content::Image { w, h, rgba } => {
                let hash = fnv(&rgba) ^ ((w as u64) << 32 | h as u64);
                (Kind::Image { file: String::new(), w, h, hash }, Some(rgba))
            }
        };
        let same = |k: &Kind| match (k, &kind) {
            (Kind::Image { hash: a, .. }, Kind::Image { hash: b, .. }) => a == b,
            (a, b) => a == b,
        };
        if let Some(i) = self.items.iter().position(|c| same(&c.kind)) {
            let mut c = self.items.remove(i);
            c.at_ms = at_ms;
            if !app.is_empty() {
                c.app = app;
            }
            self.items.insert(0, c);
        } else {
            let id = self.next_id.max(1);
            self.next_id = id + 1;
            let mut clip = Clip { id, kind, app, at_ms, pinned: false, thumb: None };
            if let (Kind::Image { file, w, h, .. }, Some(rgba)) = (&mut clip.kind, image) {
                *file = format!("{id}.png");
                let (tw, th, small) = thumbnail(*w, *h, &rgba);
                clip.thumb = pixmap(tw, th, &small).map(Arc::new);
                if let Some(dir) = self.dir.clone() {
                    // Large screenshots take a moment to compress: not on the UI thread.
                    let (name, w, h) = (file.clone(), *w, *h);
                    std::thread::spawn(move || {
                        let _ = std::fs::create_dir_all(&dir);
                        let ok = write_png(&dir.join(&name), w, h, &rgba).and_then(|_| write_png(&dir.join(thumb_name(&name)), tw, th, &small));
                        if let Err(e) = ok {
                            crate::core::log::line(format!("clipboard image: {e}"));
                        }
                    });
                }
            }
            self.items.insert(0, clip);
        }
        self.trim(max);
        self.selected = 0;
        self.save();
    }

    fn trim(&mut self, max: usize) {
        let mut kept = 0;
        let mut gone = vec![];
        self.items.retain(|c| {
            if c.pinned {
                return true;
            }
            kept += 1;
            if kept <= max {
                return true;
            }
            gone.push(c.kind.clone());
            false
        });
        for k in gone {
            self.forget_files(&k);
        }
    }

    fn forget_files(&self, kind: &Kind) {
        if let (Some(dir), Kind::Image { file, .. }) = (&self.dir, kind) {
            let _ = std::fs::remove_file(dir.join(file));
            let _ = std::fs::remove_file(dir.join(thumb_name(file)));
        }
    }

    /// What the list shows: pinned first, then the newest; filtered by the search.
    pub fn visible(&self) -> Vec<&Clip> {
        let q = self.query.text.trim().to_lowercase();
        let mut v: Vec<&Clip> = self.items.iter().filter(|c| q.is_empty() || c.matches(&q)).collect();
        v.sort_by_key(|c| !c.pinned);
        v
    }

    pub fn get(&self, id: u64) -> Option<&Clip> {
        self.items.iter().find(|c| c.id == id)
    }

    pub fn toggle_pin(&mut self, id: u64) {
        if let Some(c) = self.items.iter_mut().find(|c| c.id == id) {
            c.pinned = !c.pinned;
            self.save();
        }
    }

    pub fn delete(&mut self, id: u64) {
        if let Some(i) = self.items.iter().position(|c| c.id == id) {
            let c = self.items.remove(i);
            self.forget_files(&c.kind);
            self.save();
        }
    }

    /// Clears everything but the pinned items; how many went.
    pub fn clear(&mut self) -> usize {
        let (pinned, gone): (Vec<Clip>, Vec<Clip>) = std::mem::take(&mut self.items).into_iter().partition(|c| c.pinned);
        self.items = pinned;
        for c in &gone {
            self.forget_files(&c.kind);
        }
        self.selected = 0;
        self.scroll = 0.0;
        self.save();
        gone.len()
    }

    /// What to put back on the clipboard for this item (a picture is read from disk).
    pub fn content(&self, id: u64) -> Option<Content> {
        let c = self.get(id)?;
        Some(match &c.kind {
            Kind::Text { text } => Content::Text(text.clone()),
            Kind::Files { paths } => Content::Files(paths.clone()),
            Kind::Image { file, .. } => {
                let (w, h, rgba) = wic::read_png(&self.dir.as_ref()?.join(file)).ok()?;
                Content::Image { w, h, rgba }
            }
        })
    }

    /// The selection moved by `d` rows (kept inside the list).
    pub fn step(&mut self, d: i32) {
        let n = self.visible().len();
        if n == 0 {
            self.selected = 0;
            return;
        }
        self.selected = (self.selected as i32 + d).clamp(0, n as i32 - 1) as usize;
    }

    pub fn selected_id(&self) -> Option<u64> {
        let v = self.visible();
        v.get(self.selected.min(v.len().saturating_sub(1))).map(|c| c.id)
    }
}

fn thumb_name(file: &str) -> String {
    file.replace(".png", ".thumb.png")
}

/// A picture scaled down (box filter) to fit the thumbnail box.
pub fn thumbnail(w: u32, h: u32, rgba: &[u8]) -> (u32, u32, Vec<u8>) {
    let k = (THUMB_W as f32 / w as f32).min(THUMB_H as f32 / h as f32).min(1.0);
    let (tw, th) = (((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1));
    let mut out = vec![0u8; (tw * th * 4) as usize];
    for ty in 0..th {
        let (y0, y1) = (ty * h / th, ((ty + 1) * h / th).max(ty * h / th + 1));
        for tx in 0..tw {
            let (x0, x1) = (tx * w / tw, ((tx + 1) * w / tw).max(tx * w / tw + 1));
            // At most 8×8 samples per pixel: enough for a thumbnail, cheap on a 4K shot.
            let (sy, sx) = ((y1 - y0).div_ceil(8).max(1), (x1 - x0).div_ceil(8).max(1));
            let mut acc = [0u32; 4];
            let mut n = 0;
            for y in (y0..y1).step_by(sy as usize) {
                for x in (x0..x1).step_by(sx as usize) {
                    let i = ((y * w + x) * 4) as usize;
                    for c in 0..4 {
                        acc[c] += rgba[i + c] as u32;
                    }
                    n += 1;
                }
            }
            let o = ((ty * tw + tx) * 4) as usize;
            for c in 0..4 {
                out[o + c] = (acc[c] / n.max(1)) as u8;
            }
        }
    }
    (tw, th, out)
}

/// Straight RGBA → a premultiplied pixmap.
pub fn pixmap(w: u32, h: u32, rgba: &[u8]) -> Option<Pixmap> {
    let mut px = rgba.to_vec();
    for p in px.as_chunks_mut::<4>().0 {
        let a = p[3] as u32;
        for c in &mut p[..3] {
            *c = ((*c as u32 * a + 127) / 255) as u8;
        }
    }
    Pixmap::from_vec(px, w, h)
}

fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    wic::write_png(&tmp, w, h, rgba).map_err(|e| e.to_string())?;
    std::fs::rename(tmp, path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Content {
        Content::Text(s.into())
    }

    #[test]
    fn copies_are_newest_first_and_repeats_move_up() {
        let mut c = Clips::new();
        c.add(text("a"), "notepad".into(), 1, 10);
        c.add(text("b"), "code".into(), 2, 10);
        c.add(text("a"), "".into(), 3, 10);
        let titles: Vec<String> = c.visible().iter().map(|x| x.title()).collect();
        assert_eq!(titles, ["a", "b"]);
        assert_eq!(c.items[0].app, "notepad", "an unknown app keeps the old name");
        assert_eq!(c.items[0].at_ms, 3);
    }

    #[test]
    fn pins_stay_on_top_and_survive_trim_and_clear() {
        let mut c = Clips::new();
        for (i, s) in ["1", "2", "3"].iter().enumerate() {
            c.add(text(s), String::new(), i as u64, 10);
        }
        let first = c.items.iter().find(|x| x.title() == "1").unwrap().id;
        c.toggle_pin(first);
        assert_eq!(c.visible()[0].id, first, "pinned first");
        c.add(text("4"), String::new(), 9, 2);
        let titles: Vec<String> = c.items.iter().map(|x| x.title()).collect();
        assert_eq!(titles, ["4", "3", "1"], "two unpinned kept, the pin too");
        assert_eq!(c.clear(), 2);
        assert_eq!(c.items.len(), 1);
        c.delete(first);
        assert!(c.items.is_empty());
    }

    #[test]
    fn search_looks_at_text_files_and_app() {
        let mut c = Clips::new();
        c.add(text("Hello World"), "chrome".into(), 1, 10);
        c.add(Content::Files(vec!["C:\\x\\Laporan.docx".into()]), "explorer".into(), 2, 10);
        c.add(Content::Image { w: 2, h: 1, rgba: vec![255; 8] }, "snippingtool".into(), 3, 10);
        c.query.set("world");
        assert_eq!(c.visible().len(), 1);
        c.query.set("laporan");
        assert_eq!(c.visible()[0].title(), "Laporan.docx");
        c.query.set("SNIPPING");
        assert_eq!(c.visible().len(), 1);
        c.query.set("");
        assert_eq!(c.visible().len(), 3);
        c.step(5);
        assert_eq!(c.selected, 2);
        c.step(-9);
        assert_eq!(c.selected_id(), Some(c.visible()[0].id));
    }

    #[test]
    fn the_same_picture_is_kept_once() {
        let mut c = Clips::new();
        let img = || Content::Image { w: 2, h: 2, rgba: vec![9; 16] };
        c.add(img(), String::new(), 1, 10);
        c.add(text("x"), String::new(), 2, 10);
        c.add(img(), String::new(), 3, 10);
        assert_eq!(c.items.len(), 2);
        assert!(matches!(c.items[0].kind, Kind::Image { .. }));
        assert!(c.items[0].thumb.is_some());
    }

    #[test]
    fn history_and_pictures_round_trip_on_disk() {
        let dir = std::env::temp_dir().join(format!("whisker-clips-{}", fastrand::u64(..)));
        let mut c = Clips::load(dir.clone());
        let rgba: Vec<u8> = (0..300 * 200 * 4).map(|i| (i % 251) as u8).collect();
        c.add(Content::Image { w: 300, h: 200, rgba: rgba.clone() }, "paint".into(), 5, 10);
        c.add(text("kept"), String::new(), 6, 10);
        let id = c.items[1].id;
        c.toggle_pin(id);
        // The PNG is written on its own thread.
        for _ in 0..100 {
            if dir.join(format!("{id}.thumb.png")).exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let back = Clips::load(dir.clone());
        assert_eq!(back.items.len(), 2);
        assert!(back.get(id).unwrap().pinned);
        assert!(back.get(id).unwrap().thumb.is_some(), "thumbnail reloaded");
        assert_eq!(back.content(id), Some(Content::Image { w: 300, h: 200, rgba }));
        let mut back = back;
        back.delete(id);
        assert!(!dir.join(format!("{id}.png")).exists(), "the picture's file goes with it");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn thumbnails_fit_the_box() {
        let (w, h, px) = thumbnail(1920, 1080, &vec![200; 1920 * 1080 * 4]);
        assert!(w <= THUMB_W && h <= THUMB_H);
        assert_eq!(px.len(), (w * h * 4) as usize);
        assert_eq!(px[0], 200);
        assert_eq!(thumbnail(10, 5, &[1; 200]).0, 10, "small pictures stay as they are");
    }
}
