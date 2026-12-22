//! Whisker's settings, in %APPDATA%\Whisker\settings.json (Coucou's Settings).

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub sound_enabled: bool,
    pub sound_volume: f32,
    /// Seconds the open island stays after the pointer leaves.
    pub auto_close_interval: u64,
    /// Hovering opens the island all the way (off: hovering only peeks).
    pub open_on_hover: bool,
    /// Open the island for a moment when any pill finishes or hits an error.
    pub alerts_from_all_pills: bool,
    /// Time in the middle of the compact island.
    pub show_clock: bool,
    /// A click on an agent's pill brings its terminal or editor forward too.
    pub click_opens_window: bool,
    /// Declared pills next to the main one (at most 4), in the order added.
    pub active_integrations: Vec<String>,
    /// The always-on workspace pill.
    pub main_pill: String,
    pub autostart: bool,
    /// Claude model used by the chat.
    pub model: String,
    /// "" follows Windows, else "en" or "id".
    pub language: String,
    /// A colour of the user's own for a pill's cat, by pill ID ("#RRGGBB").
    pub pill_colors: BTreeMap<String, String>,
    /// Settings → Agents → Antigravity → Approve commands from the island.
    pub agy_approvals_enabled: bool,
    /// The cat's colour when no pill colours it ("#RRGGBB").
    pub cat_color: String,
    /// Global shortcuts the user changed, by action id.
    pub shortcuts: BTreeMap<String, String>,
    /// Who the chat talks to: "anthropic", "openai", "google", "ollama", "lmstudio".
    pub chat_provider: String,
    pub chat_models: BTreeMap<String, String>,
    pub ollama_url: String,
    pub lmstudio_url: String,
    /// The cat's outfit: "auto", "none" or an outfit id.
    pub outfit: String,
    /// The cat lives on the desktop rather than in the island.
    pub cat_on_desktop: bool,
    /// Projects the launch card offers, most recent first.
    pub recent_projects: Vec<String>,
    /// The hook installer was offered once, at first start.
    pub hooks_offered: bool,
    /// Shelf: the relay's address and the room shared with the other PCs.
    pub shelf_server: String,
    pub shelf_room: String,
    /// This PC's id on the relay (made once).
    pub shelf_device_id: String,
    /// Upload time (relay clock, ms) of the newest shelf file already looked
    /// at: only newer ones from others are announced.
    pub shelf_seen_ms: u64,
    /// The song playing shows in the notch, with the spectrum on its right.
    pub music_in_notch: bool,
    /// The folded island steps aside when the active window needs the top
    /// of the screen and the pointer comes near (whisker-old's yield).
    pub smart_hide: bool,
    /// Synced lyrics (LRCLIB) in the notch and the Home player.
    pub lyrics_in_notch: bool,
    /// The Home player's lyrics column shows (its own button hides it).
    pub player_lyrics: bool,
    /// The clipboard manager keeps what is copied (off: nothing new is kept).
    pub clipboard_history: bool,
    /// Most unpinned items kept in the clipboard history.
    pub clipboard_max: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            sound_enabled: true,
            sound_volume: 0.12,
            auto_close_interval: 15,
            open_on_hover: true,
            alerts_from_all_pills: false,
            show_clock: false,
            click_opens_window: false,
            active_integrations: vec![],
            main_pill: crate::core::pills::DEFAULT_MAIN_PILL.into(),
            autostart: false,
            model: "claude-opus-5-5".into(),
            language: String::new(),
            pill_colors: BTreeMap::new(),
            agy_approvals_enabled: false,
            cat_color: "#FFFFFF".into(),
            shortcuts: BTreeMap::new(),
            chat_provider: "anthropic".into(),
            chat_models: BTreeMap::new(),
            ollama_url: String::new(),
            lmstudio_url: String::new(),
            outfit: "auto".into(),
            cat_on_desktop: false,
            recent_projects: vec![],
            hooks_offered: false,
            shelf_server: crate::core::shelf::DEFAULT_SERVER.into(),
            shelf_room: crate::core::shelf::DEFAULT_ROOM.into(),
            shelf_device_id: String::new(),
            shelf_seen_ms: 0,
            music_in_notch: true,
            smart_hide: true,
            lyrics_in_notch: true,
            player_lyrics: true,
            clipboard_history: true,
            clipboard_max: crate::core::clips::DEFAULT_MAX,
        }
    }
}

pub fn path() -> PathBuf {
    crate::platform::win::config_dir().join("settings.json")
}

pub fn load() -> Settings {
    std::fs::read(path())
        .ok()
        .and_then(|b| serde_json::from_slice::<Settings>(b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&b)).ok())
        .unwrap_or_default()
}

/// Written whole to a temporary file, then renamed over the old one.
pub fn save(s: &Settings) -> std::io::Result<()> {
    let p = path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(s).map_err(std::io::Error::other)?)?;
    std::fs::rename(tmp, p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_take_their_defaults() {
        let s: Settings = serde_json::from_str(r#"{"openOnHover":true}"#).unwrap();
        assert!(s.open_on_hover);
        assert_eq!(s.auto_close_interval, 15);
        assert_eq!(s.main_pill, "integration_claude");
    }
}
