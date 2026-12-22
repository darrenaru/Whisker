//! The music in the notch: the track playing (from `platform::media`), its
//! synced lyrics (from `core::lyrics`) and the spectrum's bars (from
//! `platform::audio`). Ported from whisker-old's media state.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::core::lyrics::{self, Lyrics};
use crate::platform::audio::{Levels, SPECTRUM_BANDS};
use crate::platform::media::MediaInfo;

/// A short break before the next lyric keeps the notch as wide as it was,
/// rather than shrinking and growing back for a few seconds.
const GAP_HOLD_SECS: f64 = 5.0;

/// After a click or a drag on the player, readings from before it are ignored this long.
const TOUCH_HOLD: Duration = Duration::from_millis(1200);

/// Lyrics to fetch: (cache key, title, artist, duration).
pub type Fetch = (String, String, String, f64);

#[derive(Default)]
pub struct Music {
    pub media: MediaInfo,
    pub lyrics: Option<Arc<Lyrics>>,
    lyrics_key: String,
    cache: HashMap<String, Option<Arc<Lyrics>>>,
    pub levels: Levels,
    /// The bars as drawn: up fast with the beat, down slowly.
    pub bars: [f32; SPECTRUM_BANDS],
    /// Where the timeline is being dragged to, in seconds.
    pub scrub: Option<f64>,
    /// When the user last changed the position, volume, shuffle or repeat.
    touched: Option<Instant>,
}

impl Music {
    pub fn playing(&self) -> bool {
        self.media.active && self.media.playing
    }

    /// A new reading from the media session. Returns the lyrics to fetch, if any.
    pub fn set_media(&mut self, mut info: MediaInfo, lyrics_on: bool) -> Option<Fetch> {
        let same = info.title == self.media.title && info.artist == self.media.artist;
        if same && self.touched.is_some_and(|t| t.elapsed() < TOUCH_HOLD) {
            info.position_secs = self.media.position_secs;
            info.volume = self.media.volume;
            info.shuffle = self.media.shuffle;
            info.repeat = self.media.repeat;
        }
        self.media = info;
        self.refresh_lyrics(lyrics_on)
    }

    /// The user changed something the player confirms only a moment later.
    pub fn touch(&mut self) {
        self.touched = Some(Instant::now());
    }

    /// The position to show: the song's, or where the timeline is dragged to.
    pub fn shown_position(&self) -> f64 {
        self.scrub.unwrap_or(self.media.position_secs)
    }

    /// Follows the track: the cached lyrics, or what to fetch for it.
    pub fn refresh_lyrics(&mut self, lyrics_on: bool) -> Option<Fetch> {
        if !lyrics_on || !self.media.active || self.media.title.trim().is_empty() {
            self.lyrics = None;
            self.lyrics_key.clear();
            return None;
        }
        let key = lyrics::lyrics_key(&self.media.title, &self.media.artist);
        if key == self.lyrics_key {
            return None;
        }
        self.lyrics_key = key.clone();
        self.lyrics = None;
        if let Some(cached) = self.cache.get(&key) {
            self.lyrics = cached.clone();
            return None;
        }
        Some((key, self.media.title.clone(), self.media.artist.clone(), self.media.duration_secs))
    }

    pub fn lyrics_fetched(&mut self, key: String, result: Option<Arc<Lyrics>>) {
        if self.cache.len() > 40 {
            self.cache.clear();
        }
        self.cache.insert(key.clone(), result.clone());
        if key == self.lyrics_key {
            self.lyrics = result;
        }
    }

    /// Moves the song's position and the bars on by `dt`.
    pub fn advance(&mut self, dt: f32) {
        if self.playing() && self.media.duration_secs > 1.0 {
            self.media.position_secs = (self.media.position_secs + dt as f64).min(self.media.duration_secs);
        }
        let playing = self.playing();
        for (bar, &target) in self.bars.iter_mut().zip(self.levels.bands.iter()) {
            let target = if playing { target } else { 0.0 };
            let rate = if target > *bar { 30.0 } else { 12.0 };
            *bar += (target - *bar) * (1.0 - (-rate * dt).exp());
        }
    }

    /// The synced lyrics, when the track has some with words in them.
    pub fn synced_lyrics(&self) -> Option<&Arc<Lyrics>> {
        if !self.media.active || self.media.duration_secs <= 1.0 {
            return None;
        }
        self.lyrics.as_ref().filter(|l| l.lines.iter().any(|x| !x.text.trim().is_empty()))
    }

    /// The line sung now: (text, seconds since it began).
    pub fn line(&self) -> Option<(&str, f64)> {
        let (_, text, since) = self.synced_lyrics()?.line_at(self.media.position_secs)?;
        Some((text.trim(), since))
    }

    /// A short break before the next line (the notch keeps its width).
    pub fn in_gap(&self) -> bool {
        let Some(ly) = self.synced_lyrics() else { return false };
        let pos = self.media.position_secs;
        ly.lines.iter().find(|l| l.t > pos && !l.text.trim().is_empty()).is_some_and(|l| l.t - pos <= GAP_HOLD_SECS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::lyrics::parse_lrc;

    fn song() -> MediaInfo {
        MediaInfo { active: true, playing: true, title: "Monokrom".into(), artist: "Tulus".into(), duration_secs: 200.0, ..Default::default() }
    }

    #[test]
    fn fetches_once_per_track_and_uses_the_cache() {
        let mut m = Music::default();
        let f = m.set_media(song(), true).expect("first time: fetch");
        assert!(m.set_media(song(), true).is_none(), "same track: no second fetch");
        m.lyrics_fetched(f.0.clone(), Some(Arc::new(Lyrics { lines: parse_lrc("[00:01.00]Halo") })));
        assert!(m.lyrics.is_some());
        let other = MediaInfo { title: "Lain".into(), ..song() };
        assert!(m.set_media(other, true).is_some());
        assert!(m.set_media(song(), true).is_none(), "back to the first: from the cache");
        assert!(m.lyrics.is_some());
    }

    #[test]
    fn a_late_reading_does_not_undo_a_change() {
        let mut m = Music::default();
        let song = MediaInfo { active: true, title: "A".into(), position_secs: 10.0, volume: Some(0.2), ..Default::default() };
        m.set_media(song.clone(), false);
        m.media.position_secs = 90.0;
        m.media.volume = Some(0.8);
        m.touch();
        m.set_media(song.clone(), false);
        assert_eq!((m.media.position_secs, m.media.volume), (90.0, Some(0.8)));
        // Another song starts where it says.
        m.set_media(MediaInfo { title: "B".into(), ..song }, false);
        assert_eq!(m.media.position_secs, 10.0);
    }

    #[test]
    fn lyrics_off_fetches_nothing() {
        let mut m = Music::default();
        assert!(m.set_media(song(), false).is_none());
        assert!(m.lyrics.is_none());
    }

    #[test]
    fn the_line_follows_the_position_and_gaps_hold() {
        let mut m = Music::default();
        let f = m.set_media(song(), true).unwrap();
        m.lyrics_fetched(f.0, Some(Arc::new(Lyrics { lines: parse_lrc("[00:01.00]Halo\n[00:03.00]\n[00:06.00]Lagi") })));
        m.media.position_secs = 1.5;
        assert_eq!(m.line().unwrap().0, "Halo");
        m.advance(2.0);
        assert!(m.line().is_none(), "the empty line is a break");
        assert!(m.in_gap(), "the next line is 2.5 s away");
        m.advance(3.0);
        assert_eq!(m.line().unwrap().0, "Lagi");
    }

    #[test]
    fn bars_fall_when_the_music_stops() {
        let mut m = Music { media: song(), ..Default::default() };
        m.levels.bands = [1.0; SPECTRUM_BANDS];
        m.advance(0.2);
        assert!(m.bars[0] > 0.9);
        m.media.playing = false;
        m.advance(0.5);
        assert!(m.bars[0] < 0.01);
    }
}
