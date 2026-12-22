//! The Weather view (BMKG's forecast where the PC is) and its short card on
//! Home. Both read the same `st.weather`, so they always agree; the sky
//! behind them is animated by `ui::weather_fx` from the current condition.

use super::*;
use crate::core::weather::{self, Forecast, Sky, Slot};
use crate::ui::weather_fx as fx;

const CARD_BG: [u8; 3] = [0x1D, 0x1E, 0x22];
const TILE_BG: [u8; 3] = [0x26, 0x27, 0x2C];

/// What the sky looks like now: the step's condition, night or day by the
/// sun at the place, and how close sunrise or sunset is (0..1).
struct Now<'a> {
    slot: &'a Slot,
    idx: usize,
    night: bool,
    twilight: f32,
    sun: Option<(f32, f32)>,
    minute: f32,
}

fn now_of(f: &Forecast) -> Now<'_> {
    let unix = weather::unix_now();
    let idx = f.current(unix);
    let (date, minute) = f.local_now(unix);
    let sun = f.sun(date);
    let (night, twilight) = match sun {
        Some((rise, set)) => {
            let near = (minute - rise).abs().min((minute - set).abs());
            (minute < rise || minute >= set, (1.0 - near / 55.0).clamp(0.0, 1.0))
        }
        None => (!(6.0 * 60.0..18.0 * 60.0).contains(&minute), 0.0),
    };
    Now { slot: &f.slots[idx], idx, night, twilight, sun, minute }
}

/// Cloud cover in words, like a UV index's "Moderate".
fn cloud_words(pct: f32) -> String {
    t(match pct {
        p if p < 12.0 => "Clear sky",
        p if p < 37.0 => "Mostly clear",
        p if p < 62.0 => "Partly cloudy",
        p if p < 87.0 => "Mostly cloudy",
        _ => "Overcast",
    })
}

/// A tile: x, y, width, height, and the card's scale.
type Tile = (f32, f32, f32, f32, f32);

fn deg(v: f32) -> String {
    format!("{}°", v.round() as i32)
}

impl Island {
    /// The Weather tab: one card, like a phone's weather widget. The sky now
    /// on top (icon, place, temperature, condition, today's high and low),
    /// four of BMKG's numbers in tiles under it. Laid out for a 760-wide
    /// card and scaled by `k` to the card's real width.
    pub(super) fn view_weather(&mut self, c: &mut Canvas, st: &AppState, vx: f32, vy: f32, vw: f32, vh: f32) {
        let k = vw / 760.0;
        c.fill_rounded_rect(vx, vy, vw, vh, CARD_R, col(CARD_BG, 1.0));
        c.stroke_rounded_rect(vx + 0.5, vy + 0.5, vw - 1.0, vh - 1.0, CARD_R - 0.5, 1.0, white(0.04));
        let Some(f) = st.weather.forecast.clone() else {
            self.weather_waiting(c, st, vx, vy, vw, vh);
            return;
        };
        let n = now_of(&f);
        let s = n.slot;
        let (x, y, w) = (vx, vy, vw);

        // The sky now, a warm glow behind it by day.
        if !n.night {
            c.fill_radial_glow(x + 128.0 * k, y + 78.0 * k, 90.0 * k, col([0xFF, 0x9A, 0x40], 0.16));
        }
        fx::icon(c, s.sky, n.night, x + 112.0 * k, y + 94.0 * k, 150.0 * k, self.t, 1.0);

        // Where and how warm.
        let tx = x + 218.0 * k;
        let right = x + w - 34.0 * k;
        let mid = x + w * 0.64;
        let (city, _) = f.title();
        c.text_fit(&city, tx, y + 40.0 * k, 25.0 * k, W::NORMAL, col(INK, 0.78), mid - tx);
        c.text(&format!("{}°C", s.temp.round() as i32), tx - 3.0 * k, y + 72.0 * k, 68.0 * k, W::NORMAL, col(INK, 0.92));

        // The condition, today's high and low, how it feels.
        let rmax = right - mid;
        let desc = c.fit(&s.description(), 25.0 * k, W::NORMAL, rmax);
        let dw = c.measure(&desc, 25.0 * k, W::NORMAL);
        c.text(&desc, right - dw, y + 40.0 * k, 25.0 * k, W::NORMAL, col(INK, 0.78));
        let unix = weather::unix_now();
        if let Some(d) = f.days(unix, 1).first() {
            let hl = format!(
                "{}   {}",
                t("H:{t}").replace("{t}", &deg(d.max)),
                t("L:{t}").replace("{t}", &deg(d.min))
            );
            let hw = c.measure(&hl, 26.0 * k, W::MEDIUM);
            c.text(&hl, right - hw, y + 74.0 * k, 26.0 * k, W::MEDIUM, col(INK, 0.9));
        }
        let feels = t("Feels like {t}").replace("{t}", &deg(s.feels_like()));
        let fw = c.measure(&feels, 20.0 * k, W::NORMAL);
        c.text(&feels, right - fw, y + 118.0 * k, 20.0 * k, W::NORMAL, col(INK, 0.5));

        // Four tiles along the bottom.
        let (pad, gap, th) = (28.0 * k, 10.0 * k, 124.0 * k);
        let tw = (w - pad * 2.0 - gap * 3.0) / 4.0;
        let ty = y + vh - pad - th;
        for i in 0..4 {
            let tx = x + pad + i as f32 * (tw + gap);
            c.fill_rounded_rect(tx, ty, tw, th, 18.0 * k, col(TILE_BG, 1.0));
            let r = (tx, ty, tw, th, k);
            match i {
                0 => self.tile_cloud(c, s, r),
                1 => self.tile_wind(c, s, r),
                2 => self.tile_sun(c, &n, r),
                _ => self.tile_humidity(c, s, r),
            }
        }
    }

    /// A tile's small icon and capitalised name.
    fn tile_head(&mut self, c: &mut Canvas, icon: Icon, label: &str, (x, y, w, _, k): Tile) {
        icons::draw(c, icon, x + 24.0 * k, y + 24.0 * k, 15.0 * k, col(INK, 0.55));
        c.text_fit(&label.to_uppercase(), x + 37.0 * k, y + 15.0 * k, 13.0 * k, W::NORMAL, col(INK, 0.55), w - 48.0 * k);
    }

    /// A tile's big number.
    fn tile_value(c: &mut Canvas, v: &str, (x, y, w, _, k): Tile) {
        c.text_fit(v, x + 16.0 * k, y + 36.0 * k, 24.0 * k, W::NORMAL, col(INK, 1.0), w - 32.0 * k);
    }

    /// A tile's dim line at the bottom.
    fn tile_foot(c: &mut Canvas, v: &str, (x, y, w, h, k): Tile) {
        c.text_fit(v, x + 16.0 * k, y + h - 30.0 * k, 13.5 * k, W::NORMAL, col(INK, 0.5), w - 32.0 * k);
    }

    /// Cloud cover: the share, in words, and on a clear → overcast bar.
    fn tile_cloud(&mut self, c: &mut Canvas, s: &Slot, r: Tile) {
        let (x, y, w, _, k) = r;
        self.tile_head(c, Icon::WxCloud, &t("Cloud cover"), r);
        Self::tile_value(c, &format!("{}%", s.cloud.round() as i32), r);
        c.text_fit(&cloud_words(s.cloud), x + 16.0 * k, y + 66.0 * k, 16.0 * k, W::NORMAL, col(INK, 0.95), w - 32.0 * k);
        let (bx, by, bw, bh) = (x + 16.0 * k, y + 100.0 * k, w - 32.0 * k, 6.0 * k);
        let stops = [
            (0.0, col([0x5C, 0xC8, 0xFF], 1.0)),
            (0.5, col([0xB9, 0xC6, 0xD6], 1.0)),
            (1.0, col([0x6E, 0x74, 0x80], 1.0)),
        ];
        c.fill_rounded_rect_hgradient(bx, by, bw, bh, bh / 2.0, &stops);
        let kx = bx + 4.0 * k + (bw - 8.0 * k) * (s.cloud / 100.0).clamp(0.0, 1.0);
        c.fill_circle(kx, by + bh / 2.0, 6.5 * k, col(TILE_BG, 1.0));
        c.fill_circle(kx, by + bh / 2.0, 5.0 * k, col(INK, 1.0));
    }

    /// Wind: how fast, and where from.
    fn tile_wind(&mut self, c: &mut Canvas, s: &Slot, r: Tile) {
        self.tile_head(c, Icon::WxWind, &t("Wind"), r);
        Self::tile_value(c, &format!("{} {}", s.wind_kmh.round() as i32, t("km/h")), r);
        Self::tile_foot(c, &t("From {dir}").replace("{dir}", &weather::compass(s.wind_deg)), r);
    }

    /// The sun's next turn (sunset by day, sunrise by night) and where it is
    /// on its arc.
    fn tile_sun(&mut self, c: &mut Canvas, n: &Now, r: Tile) {
        let (x, y, w, h, k) = r;
        let Some((rise, set)) = n.sun else {
            self.tile_head(c, Icon::WxSunset, &t("Sunset"), r);
            Self::tile_value(c, "—", r);
            return;
        };
        let (label, at) = if n.night { (t("Sunrise"), rise) } else { (t("Sunset"), set) };
        self.tile_head(c, Icon::WxSunset, &label, r);
        Self::tile_value(c, &weather::minutes_label(at), r);

        // A soft hill from sunrise to sunset over a bright horizon.
        let base = y + h - 10.0 * k;
        let (ax, aw, amp) = (x + 8.0 * k, w - 16.0 * k, 34.0 * k);
        let hill = |u: f32| (ax + aw * u, base - amp * (std::f32::consts::PI * u).sin().max(0.0).powf(1.8));
        let mut pb = crate::core::geom::PathBuilder::new();
        pb.move_to(ax, base);
        for i in 1..=48 {
            let (px, py) = hill(i as f32 / 48.0);
            pb.line_to(px, py);
        }
        if let Some(p) = pb.finish() {
            c.stroke_path(&p, (2.0 * k).max(1.2), white(0.7));
        }
        let line = [(0.0, white(0.0)), (0.5, white(0.7)), (1.0, white(0.0))];
        c.fill_rounded_rect_hgradient(x + 4.0 * k, base - 0.75, w - 8.0 * k, 1.5, 0.75, &line);
        if !n.night {
            let u = ((n.minute - rise) / (set - rise)).clamp(0.0, 1.0);
            let (sx, sy) = hill(u);
            let pulse = 1.0 + 0.12 * (self.t * 2.2).sin();
            c.fill_radial_glow(sx, sy, 20.0 * k * pulse, white(0.55));
            c.fill_circle(sx, sy, 7.5 * k, col(INK, 1.0));
        }
    }

    /// Humidity, and the dew point it makes.
    fn tile_humidity(&mut self, c: &mut Canvas, s: &Slot, r: Tile) {
        self.tile_head(c, Icon::WxHumidity, &t("Humidity"), r);
        Self::tile_value(c, &format!("{}%", s.humidity.round() as i32), r);
        Self::tile_foot(c, &t("The dew point is {t}").replace("{t}", &deg(s.dew_point())), r);
    }

    /// No forecast yet: what is happening, on the empty card.
    fn weather_waiting(&mut self, c: &mut Canvas, st: &AppState, x: f32, y: f32, w: f32, h: f32) {
        let hour = crate::core::clock::now().hour;
        let night = !(6..18).contains(&hour);
        let (msg, sub) = match &st.weather.error {
            Some(e) if !st.weather.busy => (t("Could not get the weather"), e.clone()),
            _ => (t("Finding where you are…"), t("Then BMKG's forecast for your area is fetched.")),
        };
        let k = w / 760.0;
        let tx = x + 218.0 * k;
        fx::icon(c, Sky::PartlyCloudy, night, x + 112.0 * k, y + h / 2.0, 130.0 * k, self.t, 1.0);
        c.text(&msg, tx, y + h / 2.0 - 40.0, 17.0, W::NORMAL, col(INK, 0.9));
        c.text_wrapped(&sub, tx, y + h / 2.0 - 14.0, x + w - 24.0 - tx, 12.0, W::NORMAL, col(INK, 0.55), 16.0, 3);
        if st.weather.error.is_some() && !st.weather.busy {
            self.button(c, tx, y + h / 2.0 + 36.0, &t("Try again"), true, Action::WeatherRefresh, true);
        }
    }

    /// The short weather card on Home; a click opens the Weather tab.
    pub(super) fn weather_card(&mut self, c: &mut Canvas, st: &AppState, x: f32, y: f32, w: f32, h: f32) {
        let rect = (x, y, w, h);
        let hk = self.hover_k(rect, &Action::OpenWeather);
        let w_state = &st.weather;
        let Some(f) = w_state.forecast.clone() else {
            c.fill_rounded_rect(x, y, w, h, CARD_R, col(CARD, 1.0));
            c.stroke_rounded_rect(x + 0.5, y + 0.5, w - 1.0, h - 1.0, CARD_R - 0.5, 1.0, white(0.035 + 0.06 * hk));
            let night = !(6..18).contains(&crate::core::clock::now().hour);
            fx::icon(c, Sky::PartlyCloudy, night, x + 44.0, y + h / 2.0, 48.0, self.t, 1.0);
            let msg = match &w_state.error {
                Some(e) if !w_state.busy => e.clone(),
                _ => t("Getting BMKG's weather for your area…"),
            };
            c.text(&t("Weather"), x + 84.0, y + h / 2.0 - 28.0, 13.5, W::SEMIBOLD, col(INK, 1.0));
            c.text_wrapped(&msg, x + 84.0, y + h / 2.0 - 8.0, w - 100.0, 11.5, W::NORMAL, col(DIM, 1.0), 15.0, 2);
            self.hits.push((rect, Action::OpenWeather));
            return;
        };
        let n = now_of(&f);
        let s = n.slot;
        fx::sky(c, s.sky, n.night, n.twilight, x, y, w, h, CARD_R, (x + 38.0, y + 42.0), self.t);
        c.stroke_rounded_rect(x + 0.5, y + 0.5, w - 1.0, h - 1.0, CARD_R - 0.5, 1.0, white(0.06 + 0.12 * hk));

        // The sky now: icon and temperature.
        fx::icon(c, s.sky, n.night, x + 38.0, y + 42.0, 50.0, self.t, 1.0);
        let tw = c.text(&deg(s.temp), x + 70.0, y + 21.0, 32.0, W::SEMIBOLD, col(INK, 1.0));

        // Where, the condition, BMKG's numbers, when.
        let mx = x + 70.0 + tw.max(50.0) + 14.0;
        let mw = x + w - 14.0 - mx;
        let (city, prov) = f.title();
        icons::draw(c, Icon::WxLocation, mx + 5.5, y + 19.0, 13.0, col(INK, 0.85));
        let place = if prov.is_empty() { city } else { format!("{city}, {prov}") };
        c.text_fit(&place, mx + 16.0, y + 11.0, 12.5, W::SEMIBOLD, col(INK, 1.0), mw - 22.0);
        c.text_fit(&s.description(), mx, y + 28.0, 12.0, W::MEDIUM, col(INK, 0.9), mw);
        let feels = t("Feels like {t}").replace("{t}", &deg(s.feels_like()));
        let nums = format!("{feels} · {} {}%", t("Humidity"), s.humidity.round() as i32);
        c.text_fit(&nums, mx, y + 45.0, 11.0, W::NORMAL, col(INK, 0.78), mw);
        let when = match &w_state.updated {
            Some(at) => format!("{} · BMKG", t("Updated {when}").replace("{when}", &at.hm())),
            None => "BMKG".into(),
        };
        let when = format!("{} {} {} · {when}", t("Wind"), s.wind_kmh.round() as i32, t("km/h"));
        c.text_fit(&when, mx, y + 60.0, 10.5, W::NORMAL, col(INK, 0.6), mw);

        // The next three steps, along the bottom.
        let (pad, gap, ch) = (12.0, 6.0, 28.0);
        let cw = (w - pad * 2.0 - gap * 2.0) / 3.0;
        let cy = y + h - pad - ch / 2.0;
        for (i, slot) in f.slots.iter().skip(n.idx + 1).take(3).enumerate() {
            let sx = x + pad + i as f32 * (cw + gap);
            c.fill_rounded_rect(sx, cy - ch / 2.0, cw, ch, ch / 2.0, col([0, 0, 0], 0.22));
            c.text_centered(&slot.hhmm(), sx + cw * 0.24, cy - 6.5, 10.0, W::MEDIUM, col(INK, 0.75));
            fx::icon(c, slot.sky, f.is_night(slot), sx + cw * 0.53, cy, 20.0, self.t + i as f32 * 0.7, 1.0);
            c.text_centered(&deg(slot.temp), sx + cw * 0.80, cy - 7.5, 12.0, W::SEMIBOLD, col(INK, 1.0));
        }
        self.restore_clip(c);
        self.hits.push((rect, Action::OpenWeather));
    }
}
