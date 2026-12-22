//! What Windows is playing, from the media session (SMTC: Spotify, a browser
//! tab, Media Player…), and its controls. Ported from whisker-old's media
//! worker: a thread polls the current session, sends `AppEvent::Media` to the
//! UI thread and carries out the commands the Home player sends it.

use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use crate::core::geom::Pixmap;
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapBounds, BitmapDecoder, BitmapPixelFormat, BitmapTransform, ColorManagementMode, ExifOrientationMode,
};
use windows::Media::Control::{GlobalSystemMediaTransportControlsSessionManager as Manager, GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status};
use windows::Media::MediaPlaybackAutoRepeatMode as AutoRepeat;
use windows::Storage::Streams::{IRandomAccessStream, IRandomAccessStreamReference};
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::core::Interface;

use crate::core::events::{self, AppEvent};

/// The cover's side in pixels: sharp at 2× for the Home player's artwork.
const COVER_PX: u32 = 256;

/// The album cover, decoded once per track (premultiplied RGBA, square).
#[derive(Clone)]
pub struct Cover {
    /// Changes with each decode: two covers are the same when their ids are.
    pub id: u64,
    pub pixmap: Arc<Pixmap>,
}

impl PartialEq for Cover {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl std::fmt::Debug for Cover {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Cover({}, {}×{})", self.id, self.pixmap.width(), self.pixmap.height())
    }
}

/// The track playing now (default: nothing).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MediaInfo {
    pub active: bool,
    pub playing: bool,
    pub title: String,
    pub artist: String,
    /// The player's name for people ("Spotify"), empty when unknown.
    pub source: String,
    pub position_secs: f64,
    pub duration_secs: f64,
    /// A vivid colour from the cover, for the spectrum (None: no cover).
    pub accent: Option<[u8; 3]>,
    pub cover: Option<Cover>,
    /// The player lets the position be set.
    pub can_seek: bool,
    /// Shuffle and repeat, None when the player does not offer them.
    pub shuffle: Option<bool>,
    pub repeat: Option<Repeat>,
    /// The player's own volume in Windows' mixer, 0..1 (None: not found there).
    pub volume: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Repeat {
    Off,
    List,
    Track,
}

impl Repeat {
    /// What a click on the repeat button turns it to.
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::List,
            Self::List => Self::Track,
            Self::Track => Self::Off,
        }
    }
}

/// What the Home player's buttons ask of the current session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Command {
    PlayPause,
    Next,
    Prev,
    Shuffle(bool),
    Repeat(Repeat),
    /// To this position, in milliseconds.
    Seek(u32),
    /// The player's volume, in percent.
    Volume(u8),
}

static COMMANDS: OnceLock<Mutex<Sender<Command>>> = OnceLock::new();

/// Hands a command to the media thread (it acts at once).
pub fn command(c: Command) {
    if let Some(tx) = COMMANDS.get() {
        let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send(c);
    }
}

/// A missing or unreadable cover is asked for at this many polls in a row,
/// then only at every tenth.
const COVER_TRIES: u32 = 15;

/// The cover of the track playing now.
#[derive(Default)]
struct CoverSlot {
    /// The track it belongs to.
    key: String,
    tries: u32,
    cover: Option<Cover>,
    accent: Option<[u8; 3]>,
    last_id: u64,
}

impl CoverSlot {
    /// The cover once per track; a player may publish it a little after the title.
    fn update(&mut self, key: String, read: impl FnOnce() -> Option<Pixmap>) {
        if self.key != key {
            *self = Self { key, last_id: self.last_id, ..Self::default() };
        }
        if self.cover.is_some() {
            return;
        }
        self.tries += 1;
        if self.tries > COVER_TRIES && !self.tries.is_multiple_of(10) {
            return;
        }
        if let Some(px) = read() {
            self.last_id += 1;
            self.accent = Some(vibrant_accent(px.data()));
            self.cover = Some(Cover { id: self.last_id, pixmap: Arc::new(px) });
        }
    }
}

pub fn start() {
    let (tx, rx) = channel();
    let _ = COMMANDS.set(Mutex::new(tx));
    thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let mut manager: Option<Manager> = None;
        let mut cover = CoverSlot::default();
        let mut mixer = Mixer::default();
        let mut last = MediaInfo::default();
        let mut sent_once = false;
        loop {
            if manager.is_none() {
                manager = Manager::RequestAsync().and_then(|op| op.join()).ok();
            }
            let mut info = manager.as_ref().map(|m| poll(m, &mut cover)).unwrap_or_default();
            info.volume = mixer.volume(&info.source);
            // While it plays the position moves every poll: the lyrics follow it.
            if !sent_once || info != last {
                sent_once = true;
                last = info.clone();
                events::send(AppEvent::Media(info));
            }
            match rx.recv_timeout(Duration::from_millis(if last.playing { 600 } else { 1000 })) {
                Ok(first) => {
                    // A dragged volume sends many: only the newest counts.
                    let mut volume = None;
                    let mut acted = false;
                    for cmd in std::iter::once(first).chain(rx.try_iter()) {
                        if let Command::Volume(v) = cmd {
                            volume = Some(v);
                        } else if let Some(session) = manager.as_ref().and_then(|m| m.GetCurrentSession().ok()) {
                            acted = true;
                            let _ = match cmd {
                                Command::PlayPause => session.TryTogglePlayPauseAsync(),
                                Command::Next => session.TrySkipNextAsync(),
                                Command::Prev => session.TrySkipPreviousAsync(),
                                Command::Shuffle(on) => session.TryChangeShuffleActiveAsync(on),
                                Command::Repeat(r) => session.TryChangeAutoRepeatModeAsync(match r {
                                    Repeat::Off => AutoRepeat::None,
                                    Repeat::List => AutoRepeat::List,
                                    Repeat::Track => AutoRepeat::Track,
                                }),
                                // In 100 ns units.
                                Command::Seek(ms) => session.TryChangePlaybackPositionAsync(ms as i64 * 10_000),
                                Command::Volume(_) => continue,
                            }
                            .and_then(|op| op.join());
                        }
                    }
                    if let Some(v) = volume {
                        mixer.set_volume(v as f32 / 100.0);
                    }
                    // The player needs a moment before the session shows the change.
                    if acted {
                        thread::sleep(Duration::from_millis(150));
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    });
}

/// The player's streams in Windows' volume mixer.
#[derive(Default)]
struct Mixer {
    source: String,
    found: Option<Instant>,
    streams: Vec<ISimpleAudioVolume>,
}

impl Mixer {
    /// The player's volume; its streams are looked up again every few seconds.
    fn volume(&mut self, source: &str) -> Option<f32> {
        if self.source != source || self.found.is_none_or(|t| t.elapsed() > Duration::from_secs(4)) {
            self.source = source.to_string();
            self.found = Some(Instant::now());
            self.streams = if source.is_empty() { vec![] } else { unsafe { player_streams(source) }.unwrap_or_default() };
        }
        self.streams.iter().filter_map(|s| unsafe { s.GetMasterVolume() }.ok()).reduce(f32::max)
    }

    fn set_volume(&self, v: f32) {
        for s in &self.streams {
            unsafe {
                let _ = s.SetMasterVolume(v, std::ptr::null());
            }
        }
    }
}

/// The streams on the default speakers whose program is the player `source`
/// (as `source_app_name` calls it).
unsafe fn player_streams(source: &str) -> windows::core::Result<Vec<ISimpleAudioVolume>> {
    let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let manager: IAudioSessionManager2 = devices.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)?;
    let sessions = manager.GetSessionEnumerator()?;
    let mut out = vec![];
    for i in 0..sessions.GetCount()? {
        let Ok(control) = sessions.GetSession(i).and_then(|s| s.cast::<IAudioSessionControl2>()) else { continue };
        let program = control.GetProcessId().ok().filter(|pid| *pid != 0).and_then(crate::platform::clipboard::process_name);
        if program.is_some_and(|p| source_app_name(&p) == source) {
            out.extend(control.cast::<ISimpleAudioVolume>());
        }
    }
    Ok(out)
}

fn poll(mgr: &Manager, slot: &mut CoverSlot) -> MediaInfo {
    let Ok(session) = mgr.GetCurrentSession() else { return MediaInfo::default() };
    let playback = session.GetPlaybackInfo().ok();
    let playing = playback.as_ref().and_then(|p| p.PlaybackStatus().ok()).is_some_and(|s| s == Status::Playing);
    let controls = playback.as_ref().and_then(|p| p.Controls().ok());
    let can_seek = controls.as_ref().and_then(|c| c.IsPlaybackPositionEnabled().ok()).unwrap_or(false);
    let shuffle = controls
        .as_ref()
        .filter(|c| c.IsShuffleEnabled().unwrap_or(false))
        .and(playback.as_ref())
        .map(|p| p.IsShuffleActive().and_then(|v| v.Value()).unwrap_or(false));
    let repeat = controls.as_ref().filter(|c| c.IsRepeatEnabled().unwrap_or(false)).and(playback.as_ref()).map(|p| {
        match p.AutoRepeatMode().and_then(|v| v.Value()) {
            Ok(AutoRepeat::List) => Repeat::List,
            Ok(AutoRepeat::Track) => Repeat::Track,
            _ => Repeat::Off,
        }
    });
    let Ok(props) = session.TryGetMediaPropertiesAsync().and_then(|op| op.join()) else { return MediaInfo::default() };
    let title = props.Title().map(|s| s.to_string_lossy()).unwrap_or_default();
    let artist = props.Artist().map(|s| s.to_string_lossy()).unwrap_or_default();
    if title.trim().is_empty() && artist.trim().is_empty() {
        return MediaInfo::default();
    }

    let (mut position_secs, duration_secs) = session
        .GetTimelineProperties()
        .map(|tl| {
            let pos = tl.Position().map(|d| d.duration as f64 / 1e7).unwrap_or(0.0);
            let end = tl.EndTime().map(|d| d.duration as f64 / 1e7).unwrap_or(0.0);
            // The position is the one at LastUpdatedTime: players report it
            // only now and then, so add the time played since.
            let updated = tl.LastUpdatedTime().map(|t| t.universal_time).unwrap_or(0);
            let since = if playing && updated > 0 { (now_filetime() - updated) as f64 / 1e7 } else { 0.0 };
            let pos = pos.max(0.0);
            let moved = pos + since;
            let pos = if since > 0.0 && (end <= 1.0 || moved <= end + 2.0) { moved } else { pos };
            (pos, end.max(0.0))
        })
        .unwrap_or((0.0, 0.0));
    if duration_secs > 1.0 {
        position_secs = position_secs.min(duration_secs);
    }

    slot.update(format!("{title}||{artist}"), || props.Thumbnail().ok().and_then(|t| cover_pixmap(&t)));
    let source = session.SourceAppUserModelId().map(|s| source_app_name(&s.to_string_lossy())).unwrap_or_default();

    MediaInfo {
        active: true,
        playing,
        title,
        artist,
        source,
        position_secs,
        duration_secs,
        accent: slot.accent,
        cover: slot.cover.clone(),
        can_seek,
        shuffle,
        repeat,
        volume: None,
    }
}

fn now_filetime() -> i64 {
    let ft = unsafe { GetSystemTimeAsFileTime() };
    ((ft.dwHighDateTime as i64) << 32) | ft.dwLowDateTime as i64
}

/// The cover, cropped to its centre square and scaled to `COVER_PX` by
/// Windows' own decoder (a 16:9 video thumbnail loses its sides).
fn cover_pixmap(thumb: &IRandomAccessStreamReference) -> Option<Pixmap> {
    let stream: IRandomAccessStream = thumb.OpenReadAsync().ok()?.join().ok()?.cast().ok()?;
    let decoder = BitmapDecoder::CreateAsync(&stream).ok()?.join().ok()?;
    let (w, h) = (decoder.OrientedPixelWidth().ok()?, decoder.OrientedPixelHeight().ok()?);
    if w == 0 || h == 0 {
        return None;
    }
    let k = COVER_PX as f64 / w.min(h) as f64;
    let (sw, sh) = (((w as f64 * k).round() as u32).max(COVER_PX), ((h as f64 * k).round() as u32).max(COVER_PX));
    let transform = BitmapTransform::new().ok()?;
    transform.SetScaledWidth(sw).ok()?;
    transform.SetScaledHeight(sh).ok()?;
    transform.SetInterpolationMode(windows::Graphics::Imaging::BitmapInterpolationMode::Fant).ok()?;
    transform
        .SetBounds(BitmapBounds { X: (sw - COVER_PX) / 2, Y: (sh - COVER_PX) / 2, Width: COVER_PX, Height: COVER_PX })
        .ok()?;
    let data = decoder
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Rgba8,
            BitmapAlphaMode::Premultiplied,
            &transform,
            ExifOrientationMode::IgnoreExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )
        .ok()?
        .join()
        .ok()?;
    let px = data.DetachPixelData().ok()?.to_vec();
    Pixmap::from_vec(px, COVER_PX, COVER_PX)
}

/// A vivid, readable colour from the cover's RGBA pixels (whisker-old's).
pub fn vibrant_accent(rgba: &[u8]) -> [u8; 3] {
    let mut best_score = 0.0f32;
    let mut best = [124u8, 140, 255];
    for px in rgba.as_chunks::<4>().0.iter().step_by(7) {
        let r = px[0] as f32 / 255.0;
        let g = px[1] as f32 / 255.0;
        let b = px[2] as f32 / 255.0;
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let sat = if max > 0.001 { (max - min) / max } else { 0.0 };
        let lum = 0.299 * r + 0.587 * g + 0.114 * b;
        // Saturated, medium-bright colours glow nicely on the black notch.
        if lum > 0.22 && lum < 0.85 {
            let score = sat * (1.0 - (lum - 0.55).abs());
            if score > best_score {
                best_score = score;
                best = [px[0], px[1], px[2]];
            }
        }
    }
    best
}

/// A readable player name from the media session's app id (from whisker-old):
/// "Spotify.exe" → "Spotify", "AppleInc.AppleMusicWin_xxx!App" → "Apple Music".
/// Empty when the id can't be read.
pub fn source_app_name(app_id: &str) -> String {
    let id = app_id.trim();
    if id.is_empty() {
        return String::new();
    }
    let lower = id.to_lowercase();
    // Order matters: the more specific first (YouTube Music before Chrome).
    const KNOWN: &[(&str, &str)] = &[
        ("spotify", "Spotify"),
        ("applemusic", "Apple Music"),
        ("itunes", "iTunes"),
        ("zunemusic", "Media Player"),
        ("zunevideo", "Films & TV"),
        ("wmplayer", "Windows Media Player"),
        ("vlc", "VLC"),
        ("foobar2000", "foobar2000"),
        ("musicbee", "MusicBee"),
        ("aimp", "AIMP"),
        ("winamp", "Winamp"),
        ("tidal", "TIDAL"),
        ("deezer", "Deezer"),
        ("amazonmusic", "Amazon Music"),
        ("amazon music", "Amazon Music"),
        ("youtube music", "YouTube Music"),
        ("youtube-music", "YouTube Music"),
        ("ytmdesktop", "YouTube Music"),
        ("soundcloud", "SoundCloud"),
        ("potplayer", "PotPlayer"),
        ("mpc-hc", "MPC-HC"),
        ("mpc-be", "MPC-BE"),
        ("plex", "Plex"),
        ("msedge", "Microsoft Edge"),
        ("chrome", "Google Chrome"),
        ("firefox", "Firefox"),
        ("308046b0af4a39cb", "Firefox"),
        ("brave", "Brave"),
        ("opera", "Opera"),
        ("vivaldi", "Vivaldi"),
        ("thebrowsercompany", "Arc"),
        ("discord", "Discord"),
        ("telegram", "Telegram"),
        ("whatsapp", "WhatsApp"),
    ];
    if let Some((_, name)) = KNOWN.iter().find(|(key, _)| lower.contains(key)) {
        return (*name).to_string();
    }

    // Unknown: tidy the id itself.
    let mut name = id.rsplit(['\\', '/']).next().unwrap_or(id);
    name = name.split('!').next().unwrap_or(name);
    // A Store package "Publisher.AppName_hash" → "AppName".
    if let Some((family, _)) = name.split_once('_') {
        name = family.split_once('.').map(|(_, app)| app).unwrap_or(family);
    }
    if let Some(tail) = name.get(name.len().saturating_sub(4)..) {
        if name.len() > 4 && tail.eq_ignore_ascii_case(".exe") {
            name = &name[..name.len() - 4];
        }
    }
    let name = name.trim();
    // A random id (a hex hash) means nothing to people.
    let looks_like_hash = name.len() >= 12 && name.chars().all(|c| c.is_ascii_hexdigit());
    if name.is_empty() || looks_like_hash {
        String::new()
    } else {
        name.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::{source_app_name, vibrant_accent, CoverSlot, COVER_TRIES};
    use crate::core::geom::Pixmap;

    #[test]
    fn a_cover_is_read_once_and_a_missing_one_ever_less_often() {
        let mut slot = CoverSlot::default();
        let mut reads = 0;
        for _ in 0..100 {
            slot.update("no cover".into(), || {
                reads += 1;
                None
            });
        }
        assert_eq!(reads, COVER_TRIES + 9, "15 in a row, then the 20th, 30th … 100th");
        reads = 0;
        for _ in 0..3 {
            slot.update("late cover".into(), || {
                reads += 1;
                (reads > 1).then(|| Pixmap::from_vec(vec![200; 16], 2, 2)).flatten()
            });
        }
        assert_eq!(reads, 2, "read until it came, then kept");
        assert!(slot.cover.is_some() && slot.accent.is_some());
        slot.update("next track".into(), || None);
        assert!(slot.cover.is_none() && slot.accent.is_none(), "the old cover goes with its track");
    }

    #[test]
    fn names_common_players() {
        assert_eq!(source_app_name("Spotify.exe"), "Spotify");
        assert_eq!(source_app_name("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"), "Spotify");
        assert_eq!(source_app_name("AppleInc.AppleMusicWin_nzyj5cx40ttqa!App"), "Apple Music");
        assert_eq!(source_app_name("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"), "Media Player");
        assert_eq!(source_app_name("C:\\Program Files\\VideoLAN\\VLC\\vlc.exe"), "VLC");
        assert_eq!(source_app_name("MSEdge"), "Microsoft Edge");
        assert_eq!(source_app_name("308046B0AF4A39CB"), "Firefox");
    }

    #[test]
    fn tidies_unknown_ids() {
        assert_eq!(source_app_name("Contoso.Melodi_abc123!App"), "Melodi");
        assert_eq!(source_app_name("C:\\Apps\\Kicau\\Kicau.exe"), "Kicau");
        assert_eq!(source_app_name("A1B2C3D4E5F60718"), "");
        assert_eq!(source_app_name("  "), "");
    }

    #[test]
    fn picks_the_vivid_colour_over_grey() {
        let mut px = Vec::new();
        for i in 0..70 {
            px.extend_from_slice(if i % 2 == 0 { &[128, 128, 128, 255] } else { &[230, 60, 90, 255] });
        }
        assert_eq!(vibrant_accent(&px), [230, 60, 90]);
    }

    /// Reads the player running now, changing nothing: cargo test -- --ignored --nocapture live_player
    #[test]
    #[ignore]
    fn live_player() {
        use super::*;
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let manager = Manager::RequestAsync().and_then(|op| op.join()).unwrap();
        let m = poll(&manager, &mut CoverSlot::default());
        let volume = Mixer::default().volume(&m.source);
        println!("{:?} seek {} shuffle {:?} repeat {:?} volume {volume:?}", m.source, m.can_seek, m.shuffle, m.repeat);
    }
}
