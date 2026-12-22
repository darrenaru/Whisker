//! `whisker --snapshot <dir>` (or whisker-old's `--verify-render <dir>`):
//! renders the island in each of its views to PNG files, from made-up hook
//! events and songs, so the drawing can be checked without running agents or
//! playing music. Contact sheets (`01_notch_music`, `08b_cat_emotions`,
//! `11_icon_showcase`) put many states in one labelled PNG.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::core::geom::Pixmap;
use crate::core::settings::Settings;
use crate::core::state::{AppState, View};
use crate::ui::canvas::Canvas;
use crate::ui::island::{Island, PANEL_H, PANEL_W};

fn settle(island: &mut Island, st: &AppState) {
    for _ in 0..240 {
        island.step(st, 1.0 / 60.0, 0.0);
    }
}

fn shot(dir: &Path, name: &str, st: &AppState) -> Result<(), String> {
    shot_at(dir, name, st, 0.0)
}

/// A shot taken `secs` after the view first appeared (a live diff typing in).
fn shot_at(dir: &Path, name: &str, st: &AppState, secs: f32) -> Result<(), String> {
    let mut island = Island::new();
    island.set_cursor(PANEL_W / 2.0 + 120.0, 60.0);
    settle(&mut island, st);
    let mut c = Canvas::new(PANEL_W as u32, PANEL_H as u32, 2.0);
    island.draw(&mut c, st);
    for _ in 0..(secs * 60.0) as usize {
        island.step(st, 1.0 / 60.0, 0.0);
    }
    island.draw(&mut c, st);
    composite(&c).save_png(&dir.join(format!("{name}.png")))
}

/// Settings in the island, one PNG per tab, and General scrolled to its end.
fn settings_shots(dir: &Path) -> Result<(), String> {
    use crate::ui::settings::{Status, Tab};
    let mut st = AppState::new(Settings { cat_color: "#CEBEFF".into(), ..Default::default() });
    st.mode = crate::core::state::Mode::Expanded;
    st.view = View::Settings;
    let status = || Status { claude: true, status_line: false, agents: vec![true, false, false, true, false, false, false, false, false], agy_ready: false, autostart: true, key_present: false, claude_code: true };
    let tabs = [(Tab::General, "settings-general"), (Tab::Cat, "settings-cat"), (Tab::Agents, "settings-agents"), (Tab::Chat, "settings-chat"), (Tab::Clipboard, "settings-clipboard"), (Tab::Music, "settings-music"), (Tab::Shortcuts, "settings-shortcuts")];
    for (tab, name) in tabs {
        let mut island = Island::new();
        island.settings.status = status();
        island.settings.set_tab(tab);
        island.set_cursor(PANEL_W / 2.0, 200.0);
        settle(&mut island, &st);
        let mut c = Canvas::new(PANEL_W as u32, PANEL_H as u32, 2.0);
        island.draw(&mut c, &st);
        if tab == Tab::General {
            composite(&c).save_png(&dir.join(format!("{name}.png")))?;
            // Scrolled down: the wheel's far end shows the last rows.
            island.settings.wheel(-100.0);
            island.draw(&mut c, &st);
            island.draw(&mut c, &st);
            composite(&c).save_png(&dir.join("settings-general-scrolled.png"))?;
            continue;
        }
        composite(&c).save_png(&dir.join(format!("{name}.png")))?;
    }
    Ok(())
}

// ── whisker-old's verification harness (`--verify-render`), ported ─────────
// Its contact sheets put many states in one PNG with a label each, over the
// same desktop-like backdrop, so one image shows a whole feature at a glance.

/// The island over whisker-old's backdrop: a soft diagonal gradient, like a
/// wallpaper, so the black notch and its glow read as they do on a desktop.
fn composite(c: &Canvas) -> Canvas {
    let (pw, ph) = ((PANEL_W * c.scale).round() as u32, (PANEL_H * c.scale).round() as u32);
    let mut out = Canvas::new(PANEL_W as u32, PANEL_H as u32, c.scale);
    let mut wall = Pixmap::new(pw, ph);
    {
        let data = wall.data_mut();
        for y in 0..ph {
            let fy = y as f32 / ph as f32;
            for x in 0..pw {
                let fx = x as f32 / pw as f32;
                let i = ((y * pw + x) * 4) as usize;
                data[i] = (36.0 + fx * 38.0 + (1.0 - fy) * 44.0) as u8;
                data[i + 1] = (40.0 + fx * 28.0 + (1.0 - fy) * 46.0) as u8;
                data[i + 2] = (56.0 + fx * 54.0 + (1.0 - fy) * 42.0) as u8;
                data[i + 3] = 255;
            }
        }
    }
    out.draw_pixmap(&wall, 0, 0);
    out.draw_pixmap(&c.pixmap(), 0, 0);
    out
}

/// One PNG of labelled cells (all the same size), `cols` to a row.
fn sheet(dir: &Path, name: &str, cells: &[(String, Pixmap)], cols: usize) -> Result<(), String> {
    let Some((_, first)) = cells.first() else { return Ok(()) };
    let scale = 2.0;
    let (cw, ch) = (first.width() as f32 / scale, first.height() as f32 / scale);
    let label_h = 22.0;
    let rows = cells.len().div_ceil(cols);
    let (sw, sh) = (cw * cols as f32, (ch + label_h) * rows as f32);
    let mut out = Canvas::new(sw as u32, sh as u32, scale);
    out.fill_rect(0.0, 0.0, sw, sh, crate::ui::theme::rgb(22, 22, 34));
    for (i, (label, px)) in cells.iter().enumerate() {
        let (x, y) = ((i % cols) as f32 * cw, (i / cols) as f32 * (ch + label_h));
        out.draw_pixmap(px, (x * scale) as i32, (y * scale) as i32);
        out.text(label, x + 10.0, y + ch + 4.0, 11.0, crate::ui::text::FontWeight::MEDIUM, crate::ui::theme::white(0.7));
        out.draw_line(x, y, x, y + ch + label_h, 1.0, crate::ui::theme::white(0.08));
    }
    eprintln!("{name}: {} cells", cells.len());
    out.save_png(&dir.join(format!("{name}.png")))
}

/// The top `h` logical pixels of a composited frame, `w` wide around the centre.
fn crop_top(c: &Canvas, w: f32, h: f32) -> Pixmap {
    let s = c.scale;
    let x = ((PANEL_W - w) / 2.0 * s) as i32;
    composite(c).pixmap().crop(x as u32, 0, (w * s) as u32, (h * s) as u32)
}

/// The header's tabs: each one under the pointer, in both languages.
fn tab_sheet(dir: &Path) -> Result<(), String> {
    use crate::ui::island::Action;
    let mut cells = vec![];
    for lang in ["id", "en"] {
        crate::core::i18n::set_language(lang);
        for view in [View::Empty, View::Clipboard] {
            let mut st = AppState::new(Settings::default());
            st.mode = crate::core::state::Mode::Expanded;
            st.view = view;
            st.plan_usage = Some((100.0, 100.0));
            st.shelf.unseen = true;
            let hovers = [None, Some(Action::SetView(st.default_view_home())), Some(Action::OpenChat), Some(Action::OpenNotes), Some(Action::OpenClipboard), Some(Action::OpenShelf), Some(Action::OpenWeather)];
            for on in hovers {
                let mut island = Island::new();
                let mut c = Canvas::new(PANEL_W as u32, PANEL_H as u32, 2.0);
                island.set_cursor(PANEL_W / 2.0, 120.0);
                settle(&mut island, &st);
                island.draw(&mut c, &st);
                if let Some(on) = &on {
                    let x = (0..PANEL_W as i32).find(|x| island.hit(*x as f32, 25.0).as_ref() == Some(on)).ok_or("no such tab")?;
                    island.mouse = Some((x as f32 + 15.0, 25.0));
                }
                for _ in 0..60 {
                    island.step(&st, 1.0 / 60.0, 0.0);
                    island.draw(&mut c, &st);
                }
                cells.push((format!("{lang} {view:?} / {on:?}"), crop_top(&c, 660.0, 60.0)));
            }
        }
    }
    crate::core::i18n::set_language("");
    sheet(dir, "03_header_tabs", &cells, 2)
}

/// The notch now. It measures its text while drawing, so it is drawn and
/// settled a few times (the same island across calls keeps its width, as a
/// lyric break does in the app).
fn notch_cell(island: &mut Island, st: &AppState) -> Pixmap {
    let mut c = Canvas::new(PANEL_W as u32, PANEL_H as u32, 2.0);
    for _ in 0..3 {
        settle(island, st);
        island.draw(&mut c, st);
    }
    eprintln!("  notch {:.0}x{:.0}", island.rect().2, island.rect().3);
    crop_top(&c, PANEL_W, 64.0)
}

/// whisker-old's 01 series: the notch while a song plays.
fn music_sheet(dir: &Path) -> Result<(), String> {
    use crate::core::lyrics::{parse_lrc, Lyrics};
    use crate::platform::media::MediaInfo;
    let song = MediaInfo {
        active: true,
        playing: true,
        title: "Midnight Drive".into(),
        artist: "Neon Harbor".into(),
        position_secs: 0.5,
        duration_secs: 215.0,
        accent: Some([236, 72, 128]),
        ..Default::default()
    };
    let lrc = "[00:01.00]Lampu kota berkedip pelan\n\
               [00:05.00]Kita nyanyi sampai pagi datang, jalan ini masih panjang dan kita belum mau pulang\n\
               [00:10.00]Kalau malam ini jadi yang terakhir, biarlah lagu ini terus berputar sampai matahari naik di atas kota yang sepi dan kita masih di sini\n\
               [00:16.00]\n\
               [00:19.00]Jalan ini masih panjang";
    let mut st = AppState::new(Settings::default());
    st.tasks.clear();
    st.music.levels = crate::platform::audio::Levels { bands: [0.8, 0.55, 0.65, 0.35], peak: 0.55, audible: true };
    let fetch = st.music.set_media(song.clone(), true).expect("a fetch");
    st.music.advance(0.3);
    let mut cells = vec![];
    let mut island = Island::new();
    cells.push(("01 title + artist (no lyrics yet)".to_string(), notch_cell(&mut island, &st)));

    st.music.lyrics_fetched(fetch.0, Some(std::sync::Arc::new(Lyrics { lines: parse_lrc(lrc) })));
    for (label, at) in [("01b lyric short", 2.0), ("01c lyric long", 6.0), ("01d lyric huge: smaller, then cut", 11.0)] {
        st.music.media.position_secs = at;
        cells.push((label.to_string(), notch_cell(&mut island, &st)));
    }
    // A break right after the huge line: the notch keeps its width.
    st.music.media.position_secs = 16.5;
    cells.push(("01e lyric gap: width held".to_string(), notch_cell(&mut island, &st)));

    let mut long = Island::new();
    let mut lt = AppState::new(Settings::default());
    lt.tasks.clear();
    lt.music.levels = st.music.levels;
    lt.music.set_media(
        MediaInfo { title: "Hati-Hati di Jalan (Live at Jakarta International Expo, Kemayoran) [Official Video]".into(), artist: "Tulus feat. Orkestra Simfoni".into(), ..song.clone() },
        false,
    );
    lt.music.advance(0.3);
    cells.push(("01f long track, lyrics off".to_string(), notch_cell(&mut long, &lt)));

    st.music.media.position_secs = 2.0;
    st.reveal(Instant::now());
    let mut compact = Island::new();
    cells.push(("01h compact: lyric in the free centre".to_string(), notch_cell(&mut compact, &st)));
    st.handle_hook(&json!({"hook_event_name":"UserPromptSubmit","session_id":"a","cwd":"C:\\code\\whisker","prompt":"Port"}), Instant::now());
    st.handle_hook(&json!({"hook_event_name":"PreToolUse","session_id":"a","cwd":"C:\\code\\whisker","tool_name":"Bash","tool_input":{"command":"cargo test"}}), Instant::now());
    st.handle_hook(&json!({"hook_event_name":"UserPromptSubmit","whisker_agent":"gemini","session_id":"g","prompt":"review"}), Instant::now());
    cells.push(("01i compact: agent first, spectrum + dots".to_string(), notch_cell(&mut compact, &st)));

    let mut paused = AppState::new(Settings::default());
    paused.tasks.clear();
    paused.music.set_media(MediaInfo { playing: false, ..song.clone() }, true);
    cells.push(("01j paused: back to the closed notch".to_string(), notch_cell(&mut Island::new(), &paused)));
    let mut off = AppState::new(Settings { music_in_notch: false, ..Default::default() });
    off.tasks.clear();
    off.music.set_media(song, true);
    cells.push(("01k Settings: music in the notch off".to_string(), notch_cell(&mut Island::new(), &off)));
    sheet(dir, "01_notch_music", &cells, 1)
}

/// whisker-old's 02 series: the music player on Home.
fn home_player_sheet(dir: &Path) -> Result<(), String> {
    use crate::core::lyrics::{parse_lrc, Lyrics};
    use crate::platform::media::{Cover, MediaInfo};
    // A made-up cover: a warm diagonal gradient with a pale disc.
    let mut px = Pixmap::new(256, 256);
    {
        let d = px.data_mut();
        for y in 0..256u32 {
            for x in 0..256u32 {
                let i = ((y * 256 + x) * 4) as usize;
                let (fx, fy) = (x as f32 / 255.0, y as f32 / 255.0);
                let disc = ((fx - 0.62).powi(2) + (fy - 0.38).powi(2)).sqrt() < 0.18;
                let (r, g, b) = if disc { (250.0, 214.0, 170.0) } else { (40.0 + 200.0 * fx, 30.0 + 40.0 * fy, 90.0 + 60.0 * (1.0 - fx)) };
                d[i] = r as u8;
                d[i + 1] = g as u8;
                d[i + 2] = b as u8;
                d[i + 3] = 255;
            }
        }
    }
    let accent = crate::platform::media::vibrant_accent(px.data());
    let song = MediaInfo {
        active: true,
        playing: true,
        title: "Midnight Drive".into(),
        artist: "Neon Harbor".into(),
        source: "Spotify".into(),
        position_secs: 85.0,
        duration_secs: 215.0,
        accent: Some(accent),
        cover: Some(Cover { id: 1, pixmap: std::sync::Arc::new(px) }),
        can_seek: true,
        shuffle: Some(true),
        repeat: Some(crate::platform::media::Repeat::Off),
        volume: Some(0.6),
    };
    let lrc = "[01:16.00]Lampu kota berkedip pelan\n[01:20.00]Kita nyanyi sampai pagi datang\n[01:24.00]Jalan ini masih panjang dan kita belum mau pulang\n[01:30.00]Tetap di sini\n[01:34.00]Sampai matahari naik";
    let expanded = |st: &AppState| {
        let mut island = Island::new();
        let mut c = Canvas::new(PANEL_W as u32, PANEL_H as u32, 2.0);
        for _ in 0..2 {
            settle(&mut island, st);
            island.draw(&mut c, st);
        }
        eprintln!("  home {:.0}x{:.0}", island.rect().2, island.rect().3);
        crop_top(&c, PANEL_W, PANEL_H)
    };
    let open = |st: &mut AppState| {
        st.fsm.force_home();
        st.apply_transitions(Instant::now());
    };
    let mut cells = vec![];

    let mut st = AppState::new(Settings::default());
    st.tasks.clear();
    st.music.levels = crate::platform::audio::Levels { bands: [0.8, 0.55, 0.65, 0.35], peak: 0.55, audible: true };
    let fetch = st.music.set_media(song.clone(), true).expect("a fetch");
    st.music.lyrics_fetched(fetch.0, Some(std::sync::Arc::new(Lyrics { lines: parse_lrc(lrc) })));
    st.music.media.position_secs = 81.0;
    st.music.advance(0.3);
    open(&mut st);
    cells.push(("02 Home, no session: cover, timeline, controls, lyrics".to_string(), expanded(&st)));
    st.settings.player_lyrics = false;
    cells.push(("02a lyrics hidden by their button".to_string(), expanded(&st)));

    // The player's motion, frame by frame: a line change, then the panel closing.
    st.settings.player_lyrics = true;
    let mut film = vec![];
    let mut island = Island::new();
    let mut c = Canvas::new(PANEL_W as u32, PANEL_H as u32, 2.0);
    for _ in 0..2 {
        settle(&mut island, &st);
        island.draw(&mut c, &st);
    }
    st.music.media.position_secs = 83.8;
    island.step(&st, 1.0 / 165.0, 0.0);
    island.draw(&mut c, &st);
    for what in ["next line", "panel closing", "panel opening"] {
        st.settings.player_lyrics = what != "panel closing";
        for frame in 0..=110 {
            if frame % 10 == 0 {
                film.push((format!("{what} +{} ms", frame * 1000 / 165), crop_top(&c, PANEL_W, 220.0)));
            }
            st.music.advance(1.0 / 165.0);
            island.step(&st, 1.0 / 165.0, 0.0);
            island.draw(&mut c, &st);
        }
    }
    sheet(dir, "02_player_motion", &film, 2)?;

    let mut busy = AppState::new(Settings { active_integrations: vec!["integration_github".into()], lyrics_in_notch: false, ..Default::default() });
    busy.handle_hook(&json!({"hook_event_name":"UserPromptSubmit","session_id":"a","cwd":"C:\\code\\whisker","prompt":"Port"}), Instant::now());
    busy.handle_hook(&json!({"hook_event_name":"PreToolUse","session_id":"a","cwd":"C:\\code\\whisker","tool_name":"Bash","tool_input":{"command":"cargo test"}}), Instant::now());
    busy.music.levels = st.music.levels;
    busy.music.set_media(MediaInfo { cover: None, accent: None, title: "A very long song title that has to be cut somewhere".into(), ..song.clone() }, false);
    busy.music.advance(0.3);
    open(&mut busy);
    cells.push(("02b Home with sessions, no cover, lyrics off".to_string(), expanded(&busy)));

    let mut paused = AppState::new(Settings::default());
    paused.tasks.clear();
    paused.music.set_media(MediaInfo { playing: false, source: String::new(), accent: Some([222, 214, 150]), shuffle: None, repeat: None, volume: None, ..song }, false);
    open(&mut paused);
    cells.push(("02c paused, unknown player".to_string(), expanded(&paused)));
    sheet(dir, "02_home_player", &cells, 1)
}

/// whisker-old's 08b: the cat's emotions and its dances, one cell each.
fn cat_sheet(dir: &Path) -> Result<(), String> {
    use crate::ui::canvas::island_path;
    use crate::ui::cat::{self, CatBrain, CatInputs, Emotion};
    #[derive(Clone, Copy)]
    enum Scene {
        Poke(Emotion, f32),
        Idle(f32, f32),
        /// A song: (title, bpm, loudness, seconds).
        Music(&'static str, f32, f32, f32),
        /// A song with the dance chosen: (title, bpm, loudness, seconds, style).
        Groove(&'static str, f32, f32, f32, &'static str),
        Thinking(f32),
    }
    let scenes: &[(&str, Scene)] = &[
        ("Neutral", Scene::Idle(1.5, 2.0)),
        ("Happy", Scene::Poke(Emotion::Happy, 1.0)),
        ("Curious", Scene::Poke(Emotion::Curious, 1.0)),
        ("Sad", Scene::Poke(Emotion::Sad, 1.6)),
        ("Sleepy (yawn)", Scene::Poke(Emotion::Sleepy, 1.2)),
        ("Surprised", Scene::Poke(Emotion::Surprised, 0.14)),
        ("Asleep", Scene::Idle(9.0, 200.0)),
        ("Thinking (agent works)", Scene::Thinking(1.4)),
        ("Music: party", Scene::Music("Party Remix", 124.0, 0.9, 10.0)),
        ("Music: sad song", Scene::Music("Lagu Galau Patah Hati", 68.0, 0.35, 15.0)),
        ("Music: chill", Scene::Music("Lofi Chill Beats", 82.0, 0.45, 12.0)),
        ("Air drums", Scene::Groove("Party Remix", 120.0, 0.85, 12.0, "drums")),
        ("Headbang", Scene::Groove("Party Remix", 128.0, 0.9, 12.0, "headbang")),
        ("Slow sway", Scene::Groove("Lofi Chill Beats", 82.0, 0.45, 13.4, "sway")),
        ("Dance", Scene::Groove("Dance Party", 124.0, 0.85, 12.12, "dance")),
    ];
    let mut cells = vec![];
    for (i, &(label, scene)) in scenes.iter().enumerate() {
        let mut brain = CatBrain::with_seed(11 + i as u64);
        let (mut title, mut thinking) = ("", false);
        let (secs, idle, music) = match scene {
            Scene::Poke(e, secs) => {
                brain.poke(e);
                (secs, 2.0, None)
            }
            Scene::Idle(secs, idle) => (secs, idle, None),
            Scene::Music(t, bpm, loud, secs) => {
                title = t;
                (secs, 1.0, Some((bpm, loud)))
            }
            Scene::Groove(t, bpm, loud, secs, style) => {
                title = t;
                brain.prefer_groove(style);
                (secs, 1.0, Some((bpm, loud)))
            }
            Scene::Thinking(secs) => {
                thinking = true;
                (secs, 1.0, None)
            }
        };
        let (cw, ch) = (240.0, 64.0);
        let mut c = Canvas::new(cw as u32, ch as u32, 2.0);
        let (nw, nh) = (180.0, 38.0);
        let draw = |c: &mut Canvas, brain: &CatBrain| {
            c.clear();
            if let Some(path) = island_path((cw - nw) / 2.0, 0.0, nw, nh, 18.0, 10.0) {
                c.fill_path(&path, crate::ui::theme::col([0, 0, 0], 1.0));
            }
            cat::draw_cat(c, brain, cw / 2.0, nh / 2.0 - 1.5, 1.3, [255, 255, 255], crate::ui::theme::ACCENT_RGB, &crate::ui::theme::DARK);
        };
        // Drawn once first, so the brain knows where its face is.
        draw(&mut c, &brain);
        let dt = 1.0 / 60.0;
        for n in 0..(secs / dt) as usize {
            let tt = n as f32 * dt;
            let peak = music.map_or(0.0, |(bpm, loud): (f32, f32)| {
                let ph = (tt * bpm / 60.0).fract();
                (loud * (0.35 + 0.65 * (-ph * 7.0).exp())).min(1.0)
            });
            brain.step(&CatInputs {
                dt,
                cursor: (cw / 2.0 + 90.0, 160.0),
                cursor_idle: 10.0,
                cursor_near: false,
                idle_secs: idle + tt,
                collapsed: true,
                playing: music.is_some(),
                audio_peak: peak,
                title,
                artist: "",
                ai_thinking: thinking,
                celebration: 0.0,
            });
        }
        draw(&mut c, &brain);
        let mut bg = Canvas::new(cw as u32, ch as u32, 2.0);
        bg.fill_rect(0.0, 0.0, cw, ch, crate::ui::theme::rgb(54, 60, 82));
        bg.draw_pixmap(&c.pixmap(), 0, 0);
        cells.push((label.to_string(), bg.pixmap()));
    }
    sheet(dir, "08b_cat_emotions", &cells, 3)
}

/// whisker-old's 11: every icon, at the sizes the island uses.
fn icon_sheet(dir: &Path) -> Result<(), String> {
    use crate::ui::icons::{self, Icon};
    let all = [
        ("House", Icon::House),
        ("Bubble", Icon::Bubble),
        ("TabHome", Icon::TabHome),
        ("TabChat", Icon::TabChat),
        ("TabNotes", Icon::TabNotes),
        ("TabSettings", Icon::TabSettings),
        ("TabShelf", Icon::TabShelf),
        ("TabClipboard", Icon::TabClipboard),
        ("TabWeather", Icon::TabWeather),
        ("Plus", Icon::Plus),
        ("Terminal", Icon::Terminal),
        ("Gear", Icon::Gear),
        ("Speaker", Icon::Speaker),
        ("SpeakerOff", Icon::SpeakerOff),
        ("Close", Icon::Close),
        ("ChevronUp", Icon::ChevronUp),
        ("ArrowUpRight", Icon::ArrowUpRight),
        ("Check", Icon::Check),
        ("Bang", Icon::Bang),
        ("Paw", Icon::Paw),
        ("Shelf", Icon::Shelf),
        ("Clipboard", Icon::Clipboard),
        ("Pin", Icon::Pin),
        ("PinOn", Icon::PinOn),
        ("Trash", Icon::Trash),
        ("Search", Icon::Search),
        ("Picture", Icon::Picture),
        ("ArrowDown", Icon::ArrowDown),
        ("File", Icon::File),
        ("Note", Icon::Note),
        ("Undo", Icon::Undo),
        ("Redo", Icon::Redo),
        ("ChevronDown", Icon::ChevronDown),
        ("ListBullet", Icon::ListBullet),
        ("ListNumber", Icon::ListNumber),
        ("AlignLeft", Icon::AlignLeft),
        ("AlignCenter", Icon::AlignCenter),
        ("AlignRight", Icon::AlignRight),
        ("More", Icon::More),
        ("Expand", Icon::Expand),
        ("Shrink", Icon::Shrink),
        ("Restore", Icon::Restore),
        ("Italic", Icon::Italic),
        ("ActSearch", Icon::ActSearch),
        ("ActEdit", Icon::ActEdit),
        ("ActRun", Icon::ActRun),
        ("ActWeb", Icon::ActWeb),
        ("ActAsk", Icon::ActAsk),
        ("ActDone", Icon::ActDone),
        ("ActFailed", Icon::ActFailed),
        ("ActAgent", Icon::ActAgent),
        ("ActTool", Icon::ActTool),
        ("ActRead", Icon::ActRead),
        ("ActBrowser", Icon::ActBrowser),
        ("ActSkill", Icon::ActSkill),
        ("ActPlan", Icon::ActPlan),
        ("ActWrite", Icon::ActWrite),
        ("ActTodo", Icon::ActTodo),
        ("ActPermission", Icon::ActPermission),
        ("ActLimit", Icon::ActLimit),
        ("ActCompact", Icon::ActCompact),
        ("Folder", Icon::Folder),
    ];
    let mut cells = vec![];
    for (name, icon) in all {
        let (cw, ch) = (150.0, 48.0);
        let mut c = Canvas::new(cw as u32, ch as u32, 2.0);
        c.fill_rect(0.0, 0.0, cw, ch, crate::ui::theme::rgb(0, 0, 0));
        for (k, size) in [12.0, 15.0, 22.0, 32.0].iter().enumerate() {
            let cx = 18.0 + [0.0, 22.0, 50.0, 90.0][k];
            icons::draw(&mut c, icon, cx, ch / 2.0, *size, crate::ui::theme::white(0.92));
        }
        cells.push((name.to_string(), c.pixmap()));
    }
    sheet(dir, "11_icon_showcase", &cells, 4)
}

/// Each activity icon moving: a row per kind, 12 frames a second for 3 s.
fn motion_sheet(dir: &Path) -> Result<(), String> {
    use crate::core::activity::Kind::*;
    let kinds = [Thinking, Read, Search, Write, Edit, Run, Web, Browser, Subagent, Skill, Plan, Todo, Compact, Other, NeedsYou, Permission, Done, Failed, Limit];
    let mut cells = vec![];
    for kind in kinds {
        for i in 0..36 {
            let mut c = Canvas::new(36, 36, 2.0);
            c.fill_rect(0.0, 0.0, 36.0, 36.0, crate::ui::theme::rgb(0, 0, 0));
            crate::ui::icons_motion::draw(&mut c, kind, i as f32 / 12.0, 18.0, 18.0, 24.0, crate::ui::theme::white(0.92));
            cells.push((if i == 0 { format!("{kind:?}") } else { String::new() }, c.pixmap()));
        }
    }
    sheet(dir, "14_activity_motion", &cells, 36)
}

/// What a session does, in the notch: every icon in both languages, a change
/// frame by frame, and the steps on Home.
fn activity_sheet(dir: &Path) -> Result<(), String> {
    use crate::core::i18n;
    let now = Instant::now();
    let ev = |st: &mut AppState, name: &str, tool: &str, input: serde_json::Value| {
        st.handle_hook(&json!({"hook_event_name":name,"session_id":"a","request_id":"r","cwd":"C:\\code\\whisker","prompt":"go","tool_name":tool,"tool_input":input}), now);
    };
    let read = json!({"file_path":"C:\\code\\whisker\\island.rs"});
    let all = [
        ("thinking", "UserPromptSubmit", "", json!({})),
        ("Read", "PreToolUse", "Read", read.clone()),
        ("Grep", "PreToolUse", "Grep", json!({"pattern":"x"})),
        ("Write", "PreToolUse", "Write", json!({"file_path":"C:\\code\\whisker\\new.rs"})),
        ("Edit", "PreToolUse", "Edit", json!({"file_path":"C:\\code\\whisker\\canvas.rs"})),
        ("Bash, description", "PreToolUse", "Bash", json!({"command":"S=/c/Users/Darren/x; ls $S","description":"List files in /c/Users/Darren/x"})),
        ("Bash, no description", "PreToolUse", "Bash", json!({"command":"S=/c/Users/Darren/x; cd $S && cargo test --release"})),
        ("Bash, unknown", "PreToolUse", "Bash", json!({"command":"$(x)"})),
        ("WebSearch", "PreToolUse", "WebSearch", json!({"query":"direct2d icons"})),
        ("WebFetch", "PreToolUse", "WebFetch", json!({"url":"https://docs.rs/windows?token=1"})),
        ("Agent", "PreToolUse", "Agent", json!({"description":"Explore the code"})),
        ("browser", "PreToolUse", "mcp__claude-in-chrome__read_page", json!({})),
        ("Skill", "PreToolUse", "Skill", json!({"skill":"code-review"})),
        ("plan", "PreToolUse", "EnterPlanMode", json!({})),
        ("TodoWrite", "PreToolUse", "TodoWrite", json!({})),
        ("compact", "PreCompact", "", json!({})),
        ("another tool", "PreToolUse", "mcp__notion__search", json!({})),
        ("permission", "PermissionRequest", "Bash", json!({"command":"rm x"})),
        ("question", "PreToolUse", "AskUserQuestion", json!({})),
        ("tool failed", "PostToolUseFailure", "Read", read.clone()),
        ("turn failed", "StopFailure", "", json!({})),
        ("usage limit", "StopFailure", "", json!({})),
        ("done", "Stop", "", json!({})),
    ];
    let before = i18n::language();
    let mut cells = vec![];
    for (label, name, tool, input) in &all {
        for lang in ["id", "en"] {
            i18n::set_language(lang);
            let mut st = AppState::new(Settings::default());
            if *name == "PostToolUseFailure" {
                ev(&mut st, "PreToolUse", tool, input.clone());
            }
            if *label == "usage limit" {
                st.handle_hook(&json!({"hook_event_name":name,"session_id":"a","error":"rate_limit"}), now);
            } else {
                ev(&mut st, name, tool, input.clone());
            }
            st.collapse(now);
            let mut c = Canvas::new(PANEL_W as u32, PANEL_H as u32, 2.0);
            let mut island = Island::new();
            settle(&mut island, &st);
            island.draw(&mut c, &st);
            let s = c.scale;
            let px = composite(&c).pixmap().crop(((PANEL_W - 330.0) / 2.0 * s) as u32, 0, (330.0 * s) as u32, (50.0 * s) as u32);
            cells.push((format!("{label} ({lang})"), px));
        }
    }
    sheet(dir, "12_activity_notch", &cells, 2)?;

    i18n::set_language("id");
    let mut st = AppState::new(Settings::default());
    ev(&mut st, "PreToolUse", "Read", read);
    let mut island = Island::new();
    settle(&mut island, &st);
    ev(&mut st, "PreToolUse", "Edit", json!({"file_path":"canvas.rs"}));
    let mut frames = vec![];
    for i in 0..12 {
        let mut c = Canvas::new(PANEL_W as u32, PANEL_H as u32, 2.0);
        island.draw(&mut c, &st);
        frames.push((format!("{} ms", i * 40), crop_top(&c, 330.0, 50.0)));
        island.step(&st, 0.04, 0.0);
    }
    sheet(dir, "13_activity_change", &frames, 3)?;

    // The cat between the notch with words and the closed one, there and back.
    let mut still = AppState::new(Settings::default());
    ev(&mut still, "Stop", "", json!({}));
    still.collapse(now);
    let mut island = Island::new();
    settle(&mut island, &still);
    let mut frames = vec![];
    for (name, mode) in [("fold", crate::core::state::Mode::Hidden), ("open", crate::core::state::Mode::Compact)] {
        still.mode = mode;
        for i in 0..14 {
            let mut c = Canvas::new(PANEL_W as u32, PANEL_H as u32, 2.0);
            island.draw(&mut c, &still);
            frames.push((format!("{name} {} ms", i * 24), crop_top(&c, 330.0, 50.0)));
            for _ in 0..4 {
                island.step(&still, 0.006, 0.0);
            }
        }
        settle(&mut island, &still);
    }
    sheet(dir, "15_cat_move", &frames, 4)?;

    ev(&mut st, "PreToolUse", "Bash", json!({"command":"cargo test","description":"Jalankan semua tes"}));
    ev(&mut st, "PreToolUse", "WebSearch", json!({"query":"ikon direct2d"}));
    st.fsm.force_home();
    st.apply_transitions(now);
    shot(dir, "home-steps", &st)?;
    st.handle_hook(&json!({"hook_event_name":"Stop","session_id":"a","cwd":"C:\\code\\whisker","last_assistant_message":"File zip sudah jadi dan sudah dicek"}), now);
    st.set_view(View::Overview, now);
    shot(dir, "home-steps-done", &st)?;
    i18n::set_language(if before == i18n::Lang::Id { "id" } else { "en" });
    Ok(())
}

/// The closed notch opening on hover, frame by frame, stacked in one PNG.
fn open_strip(dir: &Path) -> Result<(), String> {
    let now = Instant::now();
    let mut st = AppState::new(Settings::default());
    st.tasks.clear();
    let mut island = Island::new();
    settle(&mut island, &st);
    st.fsm.force_home();
    st.apply_transitions(now);
    let times = [0.04, 0.08, 0.12, 0.16, 0.22, 0.30, 0.40, 0.60];
    let fh = 330.0;
    let mut out = Canvas::new(PANEL_W as u32, (fh * times.len() as f32) as u32, 1.0);
    out.fill_rect(0.0, 0.0, PANEL_W, fh * times.len() as f32, crate::ui::theme::rgb(70, 74, 82));
    let mut t = 0.0;
    let mut heights = Vec::new();
    for (i, at) in times.iter().enumerate() {
        while t < *at {
            island.step(&st, 1.0 / 120.0, 0.0);
            t += 1.0 / 120.0;
        }
        let mut c = Canvas::new(PANEL_W as u32, PANEL_H as u32, 1.0);
        island.draw(&mut c, &st);
        heights.push(format!("{:.0}x{:.0}", island.rect().2, island.rect().3));
        out.draw_pixmap(&c.pixmap(), 0, (fh * i as f32) as i32);
    }
    eprintln!("open: {}", heights.join(" "));
    out.save_png(&dir.join("open-strip.png"))
}

pub fn run(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    open_strip(dir)?;
    let now = Instant::now();
    let base = || AppState::new(Settings { active_integrations: vec!["integration_github".into()], ..Default::default() });

    settings_shots(dir)?;
    music_sheet(dir)?;
    home_player_sheet(dir)?;
    tab_sheet(dir)?;
    cat_sheet(dir)?;
    icon_sheet(dir)?;
    activity_sheet(dir)?;
    motion_sheet(dir)?;
    weather_shots(dir)?;
    let mut st = base();
    shot(dir, "hidden", &st)?;

    st.reveal(now);
    st.handle_hook(&json!({"hook_event_name":"UserPromptSubmit","session_id":"a","cwd":"C:\\code\\whisker","prompt":"Port the island to Rust"}), now);
    st.handle_hook(&json!({"hook_event_name":"PreToolUse","session_id":"a","cwd":"C:\\code\\whisker","tool_name":"Bash","tool_input":{"command":"cargo test --workspace"}}), now);
    shot(dir, "compact", &st)?;

    st.handle_hook(
        &json!({"hook_event_name":"PostToolUse","session_id":"a","cwd":"C:\\code\\whisker","tool_name":"Edit","tool_input":{"file_path":"C:\\code\\whisker\\src\\island.rs","old_string":"fn a() {}\nfn b() {}\n","new_string":"fn a() {}\nfn b() { todo!() }\nfn c() {}\n"}}),
        now,
    );
    st.handle_hook(&json!({"hook_event_name":"UserPromptSubmit","whisker_agent":"gemini","session_id":"g","prompt":"review"}), now);
    st.fsm.force_home();
    st.apply_transitions(now);
    shot(dir, "overview", &st)?;

    let diff_id = st.task("integration_claude").and_then(|t| {
        t.steps.iter().find_map(|s| match s {
            crate::core::diff::Step::Diff { diff_id, .. } => Some(*diff_id),
            _ => None,
        })
    });
    if let Some(id) = diff_id {
        st.open_diff = Some(("integration_claude".into(), id));
        st.set_view(View::Diff, now);
        shot(dir, "diff", &st)?;
        st.open_diff = None;
    }

    // Watching the session in the open island: the next edit types itself in.
    st.set_focus("integration_claude");
    st.set_view(View::Overview, now);
    let file = "C:\\code\\whisker\\src\\invoice.ts";
    st.handle_hook(&json!({"hook_event_name":"PreToolUse","session_id":"a","cwd":"C:\\code\\whisker","tool_name":"Read","tool_input":{"file_path":file}}), now);
    st.handle_hook(&json!({"hook_event_name":"PreToolUse","session_id":"a","cwd":"C:\\code\\whisker","tool_name":"Edit","tool_input":{"file_path":file}}), now);
    st.handle_hook(
        &json!({"hook_event_name":"PostToolUse","session_id":"a","cwd":"C:\\code\\whisker","tool_name":"Edit","tool_input":{"file_path":file,
            "old_string":"import { Item } from './types'\n\nconst TVA = 0.196\n\nexport function total(items: Item[]) {\n  const sum = items.reduce((s, i) => s + i.price, 0)\n  return sum * (1 + TVA)\n}\n",
            "new_string":"import { Item } from './types'\n\nconst TVA = 0.2\n\nexport function total(items: Item[]) {\n  const sum = items.reduce((s, i) => s + i.price, 0)\n  return round(sum * (1 + TVA))\n}\n"}}),
        now,
    );
    assert_eq!(st.view, View::Diff, "the open island follows the edit");
    shot_at(dir, "diff-live", &st, 0.9)?;
    st.handle_hook(&json!({"hook_event_name":"PreToolUse","session_id":"a","cwd":"C:\\code\\whisker","tool_name":"Bash","tool_input":{"command":"npm test"}}), now);
    shot_at(dir, "diff-live-done", &st, 2.0)?;
    st.open_diff = None;

    st.handle_hook(
        &json!({"hook_event_name":"PermissionRequest","request_id":"r1","session_id":"a","cwd":"C:\\code\\whisker","tool_name":"Bash","tool_input":{"command":"Remove-Item -Recurse target"}}),
        now,
    );
    st.handle_hook(
        &json!({"hook_event_name":"PermissionRequest","request_id":"r2","session_id":"a","cwd":"C:\\code\\whisker","tool_name":"Write","tool_input":{"file_path":"C:\\x"}}),
        now,
    );
    st.tick(now + Duration::from_secs(1));
    shot(dir, "approval", &st)?;
    st.decide(true, now);
    st.decide(false, now);
    for (name, command) in [("approval-agy", "npm install".to_string()), ("approval-agy-long", format!("npm install {}&& del /s /q C:\\", "left-pad ".repeat(20)))] {
        st.handle_hook(
            &json!({"hook_event_name":"PermissionRequest","request_id":name,"session_id":"g","cwd":"C:\\code\\whisker","whisker_agent":"antigravity",
                "whisker_kind":"agy_pre_tool","tool_name":"run_command","tool_input":{"command":command}}),
            now,
        );
        shot(dir, name, &st)?;
        st.answer_in_terminal(now);
    }
    for (name, command) in [("approval-long", format!("npm install {}&& del x", "left-pad ".repeat(20))), ("approval-lines", "npm install\ndel x\ndel y".to_string())] {
        st.handle_hook(
            &json!({"hook_event_name":"PermissionRequest","request_id":name,"session_id":"a","cwd":"C:\\code\\whisker","tool_name":"Bash","tool_input":{"command":command}}),
            now,
        );
        shot(dir, name, &st)?;
        st.answer_in_terminal(now);
    }

    let q = json!({"questions":[{"question":"Which renderer should the island use?","options":[{"label":"tiny-skia"},{"label":"Direct2D"},{"label":"WebView"}]}]});
    st.handle_hook(&json!({"hook_event_name":"PermissionRequest","request_id":"q1","session_id":"a","cwd":"C:\\code\\whisker","tool_name":"AskUserQuestion","tool_input":q}), now);
    shot(dir, "question", &st)?;
    st.answer_in_terminal(now);

    st.handle_hook(
        &json!({"hook_event_name":"Stop","session_id":"a","cwd":"C:\\code\\whisker","last_assistant_message":"**Done.** The island now renders natively with tiny-skia and all tests pass. The chat phase is ready too, with file drop and a settings tab for the provider and key."}),
        now,
    );
    shot(dir, "finished", &st)?;

    st.handle_hook(&json!({"hook_event_name":"StopFailure","session_id":"a","cwd":"C:\\code\\whisker"}), now);
    shot(dir, "error", &st)?;

    let mut st = AppState::new(Settings::default());
    st.fsm.launch();
    st.apply_transitions(now);
    shot(dir, "greeting", &st)?;

    let mut st = AppState::new(Settings::default());
    st.tasks.clear();
    st.fsm.force_home();
    st.apply_transitions(now);
    st.view = View::Empty;
    shot(dir, "empty", &st)?;

    // The chat: a file attached, a question, an answer with a list, one in flight.
    use crate::core::chat::{FileContext, Role, Shown};
    st.view = View::Chat;
    st.chat.file = Some(FileContext { name: "notes.pdf".into(), path: "C:\\x\\notes.pdf".into() });
    st.chat.shown = vec![
        Shown { role: Role::User, text: "What does this file say about the release?".into() },
        Shown { role: Role::Assistant, text: "The release is planned for **Friday**. Three things are left:\n\n- finish the `installer`\n- update the docs\n- one last test on Windows 10".into() },
        Shown { role: Role::User, text: "Who owns the installer?".into() },
    ];
    st.chat.busy = true;
    st.chat_input.set("And the docs?");
    shot(dir, "chat", &st)?;

    // The Shelf: not connected yet, then a room with a file that just came in.
    use crate::core::shelf::{Peer, RemoteFile, Shelf};
    st.view = View::Shelf;
    st.shelf = Shelf::default();
    shot(dir, "shelf-invite", &st)?;
    st.shelf.ready = true;
    st.shelf.room = "WHISKER-HOME".into();
    st.shelf.synced = true;
    st.shelf.clock_ms = 200_000_000;
    st.shelf.peers = vec![Peer { id: "b".into(), name: "LAPTOP-BUDI".into() }];
    let f = |id: &str, name: &str, sender: &str, size: u64, ago_s: u64| RemoteFile { id: id.into(), name: name.into(), size_bytes: size, sender: sender.into(), uploaded_at_ms: 200_000_000 - ago_s * 1000 };
    st.shelf.files = vec![
        f("1", "Laporan Akhir Pemodelan Sistem (revisi 3).docx", "LAPTOP-BUDI", 2_400_000, 20),
        f("2", "foto-kelas.jpg", "DESKTOP-DARREN", 860_000, 600),
        f("3", "dataset.csv", "LAPTOP-BUDI", 48_000, 7200),
        f("4", "slides.pdf", "LAPTOP-BUDI", 5_100_000, 90_000),
    ];
    st.shelf.local.insert("2".into(), "C:\\x".into());
    st.shelf.incoming = Some("1".into());
    st.shelf.status = Some(("LAPTOP-BUDI sent you Laporan Akhir Pemodelan Sistem (revisi 3).docx".into(), false));
    shot(dir, "shelf", &st)?;
    st.shelf.incoming = None;
    st.shelf.status = None;
    st.shelf.fetching.insert("3".into());
    st.shelf.transfer = Some(("dataset.csv".into(), 30_000, 48_000, false));
    shot(dir, "shelf-download", &st)?;
    st.shelf.unseen = true;
    st.view = View::Chat;
    shot(dir, "shelf-unseen-dot", &st)?;
    st.shelf.unseen = false;

    // The clipboard history: empty, full (a picture, files, text, a pin),
    // searching from the keyboard, nothing found.
    use crate::core::clips::{now_ms, Clips};
    use crate::platform::clipboard::Content;
    st.view = View::Clipboard;
    st.clips = Clips::new();
    shot(dir, "clipboard-empty", &st)?;
    let t0 = now_ms();
    let (w, h) = (320u32, 200u32);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let sky = y < h * 2 / 3;
            rgba.extend_from_slice(&if sky { [70 + (x * 120 / w) as u8, 120, 220, 255] } else { [60, 150 + (y % 40) as u8, 80, 255] });
        }
    }
    st.clips.add(Content::Text("ssh me@server.example".into()), "WindowsTerminal".into(), t0 - 7_200_000, 100);
    st.clips.add(Content::Files(vec!["C:\\Users\\Darren\\Documents\\Laporan Akhir.docx".into(), "C:\\Users\\Darren\\Pictures\\erd.png".into()]), "explorer".into(), t0 - 1_800_000, 100);
    st.clips.add(Content::Image { w, h, rgba }, "SnippingTool".into(), t0 - 240_000, 100);
    st.clips.add(
        Content::Text("pub fn visible(&self) -> Vec<&Clip> {\n    let q = self.query.text.trim().to_lowercase();\n    // pinned first, then the newest\n}".into()),
        "Code".into(),
        t0 - 30_000,
        100,
    );
    st.clips.add(Content::Text("Rapat Pemodelan Sistem dipindah ke Kamis jam 10.00 di Lab 3".into()), "WhatsApp".into(), t0 - 5_000, 100);
    let pin = st.clips.items.iter().find(|i| i.app == "WindowsTerminal").map(|i| i.id).unwrap_or(0);
    st.clips.toggle_pin(pin);
    shot(dir, "clipboard", &st)?;
    st.clips.typing = true;
    st.clips.query.set("pemodelan");
    st.clips.status = Some(("Copied. Paste it with Ctrl+V.".into(), false));
    shot(dir, "clipboard-search", &st)?;
    st.clips.query.set("zzz");
    st.clips.status = None;
    shot(dir, "clipboard-no-match", &st)?;
    notes_shots(dir, &mut st)
}

/// Notes, in Indonesian: a report being written (a selection, italics, a
/// list), a dropdown open, renaming a tab, the trash, maximized, empty.
fn notes_shots(dir: &Path, st: &mut AppState) -> Result<(), String> {
    use crate::core::notes::{Align, Attr, Block, Focus, Menu, Notes, Pos};
    crate::core::i18n::set_language("id");
    let now = Instant::now();
    st.view = View::Notes;
    st.notes = Notes::new();
    shot(dir, "notes-empty", st)?;

    let n = &mut st.notes;
    let write = |n: &mut Notes, text: &str| {
        let (paras, ed) = n.edit(now).expect("an open note");
        ed.insert(paras, text, now);
    };
    let todo = n.create(now);
    write(n, "To-Do Community Day\nBooth Whisker\nStiker kucing\nDemo notch");
    {
        let (paras, ed) = n.edit(now).unwrap();
        ed.move_to(paras, Pos::new(1, 0), false);
        ed.move_to(paras, Pos::new(3, 2), true);
        ed.set_block(paras, Block::Bullet, now);
    }
    n.create(now);
    write(n, "Catatan KP\nMinggu ke-3: modul laporan selesai.");
    let ide = n.create(now);
    write(n, "Ide Fitur Whisker\nNotes di notch, seperti Word mini.");
    n.toggle_pin(ide);
    let lap = n.create(now);
    write(
        n,
        "Laporan Sistem Pakar\n1. Pendahuluan\nSistem pakar merupakan salah satu cabang dari kecerdasan buatan yang berfungsi untuk meniru kemampuan seorang pakar dalam mengambil keputusan berdasarkan pengetahuan yang dimiliki.\nDiagnosa penyakit tanaman\nMetode forward chaining\nCertainty Factor (CF)\n",
    );
    {
        let (paras, ed) = n.edit(now).unwrap();
        ed.move_to(paras, Pos::new(0, 0), false);
        ed.set_block(paras, Block::H1, now);
        ed.move_to(paras, Pos::new(1, 0), false);
        ed.set_block(paras, Block::H2, now);
        let body: String = paras[2].string();
        let at = |w: &str| body.chars().count() - body[body.find(w).unwrap()..].chars().count();
        let (a, b) = (at("berdasarkan"), at(" yang dimiliki"));
        ed.move_to(paras, Pos::new(2, a), false);
        ed.move_to(paras, Pos::new(2, b), true);
        ed.toggle(paras, Attr::Italic, now);
        ed.move_to(paras, Pos::new(3, 0), false);
        ed.move_to(paras, Pos::new(5, 1), true);
        ed.set_block(paras, Block::Bullet, now);
        ed.move_to(paras, Pos::new(4, 7), false);
        ed.move_to(paras, Pos::new(4, 23), true);
        ed.toggle(paras, Attr::Italic, now);
        ed.move_to(paras, Pos::new(5, 0), false);
        ed.move_to(paras, Pos::new(5, 17), true);
        ed.toggle(paras, Attr::Italic, now);
        let (a, b) = (at("kecerdasan"), at(" yang berfungsi"));
        ed.move_to(paras, Pos::new(2, a), false);
        ed.move_to(paras, Pos::new(2, b), true);
    }
    n.open(ide);
    n.open(lap);
    n.tabs.retain(|t| *t == lap || *t == ide);
    n.tabs.sort_by_key(|t| *t != lap);
    n.focus = Focus::Editor;
    n.flush();
    shot(dir, "notes", st)?;

    st.notes.menu = Some(Menu::Block);
    shot(dir, "notes-menu-block", st)?;
    st.notes.menu = Some(Menu::Color);
    shot(dir, "notes-menu-color", st)?;
    st.notes.menu = None;

    {
        let n = &mut st.notes;
        let (paras, ed) = n.edit(now).unwrap();
        ed.move_to(paras, Pos::new(6, 0), false);
        ed.insert(paras, "Teks di tengah, tebal dan bergaris bawah", now);
        ed.set_align(paras, Align::Center, now);
        ed.move_to(paras, Pos::new(6, 15), false);
        ed.move_to(paras, Pos::new(6, 20), true);
        ed.toggle(paras, Attr::Bold, now);
        ed.move_to(paras, Pos::new(6, 25), false);
        ed.move_to(paras, Pos::new(6, 40), true);
        ed.toggle(paras, Attr::Underline, now);
        ed.set_color(paras, 5, now);
        ed.move_to(paras, Pos::new(6, 40), false);
        ed.enter(paras, now);
        ed.insert(paras, "Coret ini", now);
        ed.set_align(paras, Align::Right, now);
        ed.move_to(paras, Pos::new(7, 0), false);
        ed.move_to(paras, Pos::new(7, 9), true);
        ed.toggle(paras, Attr::Strike, now);
        ed.move_to(paras, Pos::new(7, 9), false);
        n.flush();
    }
    shot(dir, "notes-formatting", st)?;
    st.notes.set_maximized(true);
    shot(dir, "notes-maximized", st)?;
    st.notes.set_maximized(false);

    st.notes.start_rename(lap);
    shot(dir, "notes-rename", st)?;
    st.notes.cancel_rename();

    st.notes.trash(todo);
    st.notes.show_trash = true;
    st.notes.delete_armed = Some((todo, Instant::now()));
    shot(dir, "notes-trash", st)?;
    st.notes.show_trash = false;
    st.notes.delete_armed = None;
    st.notes.focus = Focus::Search;
    st.notes.search.set("kp");
    shot(dir, "notes-search", st)?;
    st.notes.search.clear();
    st.notes.focus = Focus::Editor;
    for name in ["Jadwal UAS", "Resep Kopi", "Daftar Belanja", "Ide Skripsi", "Rapat Himpunan"] {
        let id = st.notes.create(now);
        let (paras, ed) = st.notes.edit(now).unwrap();
        ed.insert(paras, name, now);
        let _ = id;
    }
    shot(dir, "notes-many-tabs", st)?;

    // Text of every kind: wrapping, emoji, other scripts, fonts, sizes, rules, a selection.
    {
        st.notes.create(now);
        let (paras, ed) = st.notes.edit(now).unwrap();
        let text = "Uji teks: fi ffl AV To -> x² ½\nParagraf panjang yang harus turun ke baris berikutnya dengan rapi, lalu katayangsangatpanjangsekalitanpaspasisupayaterpaksadipotongditengahkarenatidakmuatdalamsatubarishalaman selesai.\nEmoji: 😀 👍🏽 👩‍💻 ❤️ 🇮🇩 dan teks biasa\n日本語の入力、한국어, العربية, Ελληνικά, é e\u{301}\nTebal miring garis coret besar kecil\nSegoe Georgia Consolas";
        ed.insert(paras, text, now);
        let mut style = |p: usize, a: usize, b: usize, f: &dyn Fn(&mut crate::core::notes::Editor, &mut Vec<crate::core::notes::Para>)| {
            ed.move_to(paras, Pos::new(p, a), false);
            ed.move_to(paras, Pos::new(p, b), true);
            f(ed, paras);
        };
        style(4, 0, 5, &|e, p| e.toggle(p, Attr::Bold, now));
        style(4, 6, 12, &|e, p| e.toggle(p, Attr::Italic, now));
        style(4, 13, 18, &|e, p| e.toggle(p, Attr::Underline, now));
        style(4, 19, 24, &|e, p| e.toggle(p, Attr::Strike, now));
        style(4, 25, 30, &|e, p| e.set_size(p, 24, now));
        style(4, 31, 36, &|e, p| e.set_size(p, 10, now));
        style(5, 0, 5, &|e, p| e.set_font(p, 1, now));
        style(5, 6, 13, &|e, p| e.set_font(p, 2, now));
        style(5, 14, 22, &|e, p| e.set_font(p, 3, now));
        ed.move_to(paras, Pos::new(1, 20), false);
        ed.move_to(paras, Pos::new(2, 12), true);
    }
    st.notes.set_maximized(true);
    shot(dir, "notes-teks", st)?;
    st.notes.set_maximized(false);
    crate::core::i18n::set_language("en");
    Ok(())
}

/// A made-up BMKG answer for Manado: 3-hour steps from 2026-12-17 00:00 WITA,
/// the first step's sky given by `code`, the rest varied.
fn weather_forecast(code: i64) -> crate::core::weather::Forecast {
    let descs = |c: i64| match c {
        0 => ("Cerah", "Sunny"),
        1 | 2 => ("Cerah Berawan", "Partly Cloudy"),
        3 => ("Berawan", "Mostly Cloudy"),
        4 => ("Berawan Tebal", "Overcast"),
        5 => ("Udara Kabur", "Haze"),
        10 => ("Asap", "Smoke"),
        45 => ("Kabut", "Fog"),
        60 => ("Hujan Ringan", "Light Rain"),
        61 => ("Hujan Sedang", "Rain"),
        63 => ("Hujan Lebat", "Heavy Rain"),
        _ => ("Hujan Petir", "Thunderstorm"),
    };
    let rest = [2, 3, 1, 60, 95, 3, 2, 0, 1, 61, 4, 3, 2, 60, 1, 3, 63, 2, 0, 1, 3, 2, 4, 1];
    let mut steps = vec![];
    for i in 0..24i64 {
        let c = if (3..8).contains(&i) || i % 8 == 0 { code } else { rest[i as usize] };
        let (id, en) = descs(c);
        let lh = (i * 3) % 24;
        let day = 17 + i * 3 / 24;
        let uh = (lh + 24 - 8) % 24;
        let uday = if lh < 8 { day - 1 } else { day };
        let temp = 24.0 + 5.0 * (((lh as f32) - 6.0) / 24.0 * std::f32::consts::TAU).sin().max(-0.6) + (i % 3) as f32 * 0.4;
        steps.push(json!({
            "t": temp.round(), "tcc": 40 + (i * 7) % 60, "weather": c, "weather_desc": id, "weather_desc_en": en,
            "wd_deg": (90 + i * 20) % 360, "ws": 6.0 + (i % 5) as f64 * 2.5, "hu": 70 + (i * 3) % 28,
            "utc_datetime": format!("2026-12-{uday:02} {uh:02}:00:00"),
            "local_datetime": format!("2026-12-{day:02} {lh:02}:00:00"),
        }));
    }
    let v = json!({
        "lokasi": {"adm4": "71.71.06.1001", "provinsi": "Sulawesi Utara", "kotkab": "Kota Manado", "kecamatan": "Sario",
                   "desa": "Sario Utara", "lat": 1.4714, "lon": 124.834, "timezone": "Asia/Makassar"},
        "data": [{"cuaca": [steps]}]
    });
    crate::core::weather::parse(&v).expect("sample forecast")
}

/// The Weather tab (whole, in a few skies, loading and failed), the Home
/// card, and `12_weather_skies*`: every sky's hero card by day and by night.
fn weather_shots(dir: &Path) -> Result<(), String> {
    use crate::core::weather::set_now_for_test;
    // `at(h, m)`: 2026-12-17 h:m WITA (UTC+8).
    let at = |h: i64, m: i64| 1_797_465_600 - 8 * 3600 + h * 3600 + m * 60;
    let mut st = AppState::new(Settings { language: "id".into(), ..Default::default() });
    crate::core::i18n::set_language("id");
    st.mode = crate::core::state::Mode::Expanded;
    st.view = View::Weather;
    st.weather.busy = true;
    shot(dir, "weather-loading", &st)?;
    st.weather.busy = false;
    st.weather.error = Some("Lokasi PC tidak ditemukan. Aktifkan lokasi untuk aplikasi desktop di Pengaturan Windows → Privasi → Lokasi.".into());
    shot(dir, "weather-error", &st)?;
    st.weather.error = None;

    for (name, code, h, m) in [("weather", 2, 15, 0), ("weather-night-thunder", 95, 21, 0), ("weather-rain", 61, 9, 0), ("weather-sunset", 0, 17, 25)] {
        set_now_for_test(at(h, m));
        st.weather.set_for_test(weather_forecast(code));
        shot(dir, name, &st)?;
    }

    // The Home card, with and without a song playing.
    set_now_for_test(at(15, 0));
    st.weather.set_for_test(weather_forecast(2));
    st.view = View::Empty;
    shot(dir, "home-weather", &st)?;
    st.view = View::Weather;

    // Every sky by day and night: the hero card, cropped.
    for (suffix, h) in [("day", 12), ("night", 22)] {
        set_now_for_test(at(h, 0));
        let mut cells = vec![];
        for (label, code) in [("Cerah", 0), ("Cerah Berawan", 1), ("Berawan", 3), ("Berawan Tebal", 4), ("Udara Kabur", 5), ("Asap", 10), ("Kabut", 45), ("Hujan Ringan", 60), ("Hujan Sedang", 61), ("Hujan Lebat", 63), ("Hujan Petir", 95)] {
            st.weather.set_for_test(weather_forecast(code));
            let mut island = Island::new();
            island.set_cursor(10.0, 400.0);
            settle(&mut island, &st);
            // Thunder: catch a flash.
            let extra = if code == 95 { 52 } else { 0 };
            for _ in 0..extra {
                island.step(&st, 1.0 / 60.0, 0.0);
            }
            let mut c = Canvas::new(PANEL_W as u32, PANEL_H as u32, 2.0);
            island.draw(&mut c, &st);
            cells.push((label.to_string(), crop_top(&c, 800.0, 280.0)));
        }
        sheet(dir, &format!("12_weather_skies_{suffix}"), &cells, 3)?;
    }
    set_now_for_test(0);
    crate::core::i18n::set_language("");
    Ok(())
}

#[cfg(test)]
mod frame_bench_tmp {
    use super::*;
    use crate::core::state::Mode;

    fn run(label: &str, st: &AppState) {
        let mut island = Island::new();
        island.set_cursor(PANEL_W / 2.0 + 120.0, 60.0);
        settle(&mut island, st);
        let mut c = Canvas::new(PANEL_W as u32, PANEL_H as u32, 1.25);
        let (mut ts, mut td, mut tp, mut worst) = (0.0, 0.0, 0.0, 0.0f64);
        let n = 300;
        for _ in 0..n {
            let a = Instant::now();
            island.step(st, 1.0 / 60.0, 0.0);
            let b = Instant::now();
            island.draw(&mut c, st);
            let d = Instant::now();
            c.finish().unwrap();
            let e = Instant::now();
            ts += (b - a).as_secs_f64(); td += (d - b).as_secs_f64(); tp += (e - d).as_secs_f64();
            worst = worst.max((e - a).as_secs_f64());
        }
        let k = 1000.0 / n as f64;
        eprintln!("{label:>12}: step {:.2} ms  draw {:.2} ms  EndDraw {:.2} ms  worst {:.2} ms", ts * k, td * k, tp * k, worst * 1000.0);
    }

    #[test]
    #[ignore]
    fn frame_cost() {
        let mut st = AppState::new(Settings::default());
        st.tasks.clear();
        st.mode = Mode::Hidden;
        run("hidden", &st);
        st.mode = Mode::Compact;
        run("compact", &st);
        st.mode = Mode::Expanded;
        st.view = View::Overview; run("overview", &st); st.view = View::Weather; run("weather", &st); st.view = View::Notes;
        run("notes", &st);
    }
}

#[cfg(test)]
mod sky_bench_tmp {
    use super::*;
    use crate::ui::theme::rgb;
    fn time(label: &str, c: &mut Canvas, f: &mut dyn FnMut(&mut Canvas)) {
        let n = 100;
        let a = Instant::now();
        for _ in 0..n { f(c); }
        eprintln!("{label:>28}: {:.3} ms", a.elapsed().as_secs_f64() * 1000.0 / n as f64);
    }
    #[test]
    #[ignore]
    fn sky_parts() {
        use crate::core::weather::Sky;
        let mut c = Canvas::new(PANEL_W as u32, PANEL_H as u32, 1.25);
        let (x, y, w, h) = (80.0, 100.0, 760.0, 390.0);
        time("clear", &mut c, &mut |c| c.clear());
        time("set_clip", &mut c, &mut |c| c.set_clip(Some((x, y, w, h, 20.0))));
        time("vgradient card (clipped)", &mut c, &mut |c| c.fill_rounded_rect_vgradient(x, y, w, h, 20.0, rgb(10, 20, 30), rgb(40, 50, 60)));
        time("solid card (clipped)", &mut c, &mut |c| c.fill_rounded_rect(x, y, w, h, 20.0, rgb(10, 20, 30)));
        time("hgradient card (clipped)", &mut c, &mut |c| c.fill_rounded_rect_hgradient(x, y, w, h, 20.0, &[(0.0, crate::ui::theme::white(0.4)), (1.0, crate::ui::theme::white(0.1))]));
        time("radial glow r=257", &mut c, &mut |c| c.fill_radial_glow(x + 500.0, y + 100.0, 257.0, crate::ui::theme::white(0.4)));
        c.set_clip(None);
        time("vgradient card (no clip)", &mut c, &mut |c| c.fill_rounded_rect_vgradient(x, y, w, h, 20.0, rgb(10, 20, 30), rgb(40, 50, 60)));
        time("solid card (no clip)", &mut c, &mut |c| c.fill_rounded_rect(x, y, w, h, 20.0, rgb(10, 20, 30)));
        time("sky cloudy (full)", &mut c, &mut |c| crate::ui::weather_fx::sky(c, Sky::Cloudy, false, 0.0, x, y, w, h, 20.0, (x + w * 0.7, y + h * 0.25), 3.0));
        time("sky rain (full)", &mut c, &mut |c| crate::ui::weather_fx::sky(c, Sky::Rain, false, 0.0, x, y, w, 150.0, 20.0, (x + w * 0.7, y + h * 0.25), 3.0));
    }
}

/// Opens and closes the island in a real window, paced as the app paces it,
/// and prints how evenly the pictures come and what each part costs.
#[cfg(test)]
mod pacing {
    use super::*;
    use crate::core::state::Mode;
    use crate::platform::window::Overlay;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{DefWindowProcW, DispatchMessageW, PeekMessageW, MSG, PM_REMOVE};

    unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        DefWindowProcW(h, m, w, l)
    }

    #[test]
    #[ignore]
    fn open_close() {
        crate::platform::window::enable_dpi_awareness();
        let mut o = Overlay::create(Some(proc), PANEL_W, PANEL_H).unwrap();
        let mut c = o.canvas().unwrap();
        Island::warm_up(&mut c);
        let pacer = crate::platform::window::FramePacer::new();
        let mut st = AppState::new(Settings::default());
        st.tasks.clear();
        st.view = View::Empty;
        let mut island = Island::new();
        st.weather.forecast = Some(std::sync::Arc::new(weather_forecast(2)));
        for mode in [Mode::Expanded, Mode::Hidden, Mode::Compact, Mode::Hidden, Mode::Compact, Mode::Hidden, Mode::Expanded, Mode::Hidden] {
            std::thread::sleep(std::time::Duration::from_millis(100));
            st.mode = mode;
            let mut rows: Vec<[f64; 5]> = Vec::new();
            let begin = Instant::now();
            let mut last = begin;
            while begin.elapsed().as_millis() < 700 {
                let a = Instant::now();
                let dt = (a - last).as_secs_f64();
                last = a;
                unsafe {
                    let mut m = MSG::default();
                    while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() { DispatchMessageW(&m); }
                }
                let moving = island.step(&st, dt as f32, 0.0);
                let (r, e, g) = island.outline(&st);
                let s0 = Instant::now();
                let smooth = island.shifting() || island.fading_in() || island.gliding();
                if island.shifting() { o.set_shape((60.0, 0.0, 840.0, 200.0), 0.0, 20.0, 4.0, 0.0) } else { o.set_shape(island.rect(), r, e, g, 0.0) }
                let s1 = Instant::now();
                island.draw(&mut c, &st);
                let s2 = Instant::now();
                o.present(&c, 0.0, smooth).unwrap();
                let s3 = Instant::now();
                rows.push([dt * 1e3, (s1 - s0).as_secs_f64() * 1e3, (s2 - s1).as_secs_f64() * 1e3, (s3 - s2).as_secs_f64() * 1e3, moving as u8 as f64]);
                if !smooth {
                    if rows.len() > 5 { break; }
                    pacer.wait(16_000);
                }
            }
            let m = |i: usize| { let mut v: Vec<f64> = rows.iter().skip(1).map(|r| r[i]).collect(); v.sort_by(f64::total_cmp); (v[v.len() / 2], v[v.len() - 1]) };
            eprintln!("{:9} {:3} frames | gap med/max {:.1?} | shape {:.2?} | draw {:.2?} | present {:.2?}", format!("{mode:?}"), rows.len(), m(0), m(1), m(2), m(3));
        }
        drop(c);
        drop(o);
        crate::platform::gpu::forget();
    }

    /// The Home player: its panel closing and opening, and lyric lines changing.
    #[test]
    #[ignore]
    fn player() {
        use crate::core::lyrics::{parse_lrc, Lyrics};
        crate::platform::window::enable_dpi_awareness();
        let mut o = Overlay::create(Some(proc), PANEL_W, PANEL_H).unwrap();
        let mut c = o.canvas().unwrap();
        let mut st = AppState::new(Settings::default());
        st.tasks.clear();
        st.view = View::Empty;
        st.mode = Mode::Expanded;
        let song = crate::platform::media::MediaInfo { active: true, playing: true, title: "A".into(), duration_secs: 200.0, volume: Some(0.5), ..Default::default() };
        let key = st.music.set_media(song, true).unwrap().0;
        let lrc: String = (0..60).map(|i| format!("[{:02}:{:02}.00]Baris lirik nomor {i}\n", i * 3 / 60, i * 3 % 60)).collect();
        st.music.lyrics_fetched(key, Some(std::sync::Arc::new(Lyrics { lines: parse_lrc(&lrc) })));
        let mut island = Island::new();
        for _ in 0..3 {
            settle(&mut island, &st);
            island.draw(&mut c, &st);
        }
        o.set_shape(island.rect(), island.outline(&st).0, 0.0, 0.0, 0.0);
        for what in ["close panel", "open panel", "next line", "next line"] {
            match what {
                "close panel" => st.settings.player_lyrics = false,
                "open panel" => st.settings.player_lyrics = true,
                _ => st.music.media.position_secs += 3.0,
            }
            // The first picture sets the springs off.
            island.draw(&mut c, &st);
            let mut gaps: Vec<f64> = Vec::new();
            let mut last = Instant::now();
            loop {
                let dt = last.elapsed().as_secs_f32();
                last = Instant::now();
                unsafe {
                    let mut m = MSG::default();
                    while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() { DispatchMessageW(&m); }
                }
                island.step(&st, dt, 0.0);
                if !island.gliding() || gaps.len() > 400 { break; }
                island.draw(&mut c, &st);
                o.present(&c, 0.0, true).unwrap();
                gaps.push(dt as f64 * 1e3);
            }
            let n = gaps.len();
            let secs: f64 = gaps.iter().sum::<f64>() / 1e3;
            let mut v = gaps.split_off(2);
            v.sort_by(f64::total_cmp);
            eprintln!("{what}: {n} frames in {secs:.2} s | gap med/max {:.1}/{:.1} ms", v[v.len() / 2], v[v.len() - 1]);
        }
        drop(c);
        drop(o);
        crate::platform::gpu::forget();
    }
}
