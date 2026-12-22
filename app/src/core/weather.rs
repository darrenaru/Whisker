//! Weather from BMKG's open forecast (api.bmkg.go.id/publik/prakiraan-cuaca,
//! Indonesia only): three days in 3-hour steps for one village (`adm4`).
//! Where the PC is comes from Windows' location service, else from the IP
//! address; OpenStreetMap's Nominatim turns that into a regency and district,
//! which the bundled list of region codes (assets/id_wilayah.tsv, from
//! whisker-old) and wilayah.id's village list turn into an adm4 code.
//! Sunrise and sunset are not in BMKG's data: they are computed (NOAA's
//! formula) from the village's coordinates.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::core::clock::LocalTime;
use crate::core::events::{self, AppEvent};
use crate::core::i18n::{language, t, Lang};
use crate::platform::http;

const BMKG_URL: &str = "https://api.bmkg.go.id/publik/prakiraan-cuaca?adm4=";
const NOMINATIM_URL: &str = "https://nominatim.openstreetmap.org/reverse";
/// Nominatim refuses generic agents: say which app asks (no personal data).
const USER_AGENT: &str = "Whisker-Weather/1.0 (Windows desktop island; BMKG forecast)";
const VILLAGES_URL: &str = "https://wilayah.id/api/villages/";
/// BMKG updates its forecast a few times a day; the current 3-hour step
/// changes every 3 hours. Half an hour keeps it fresh without hammering it.
pub const REFRESH_EVERY: Duration = Duration::from_secs(30 * 60);
const RETRY_AFTER: Duration = Duration::from_secs(3 * 60);
/// Nothing on screen yet (at login the network may still be coming up): sooner.
const FIRST_RETRY_AFTER: Duration = Duration::from_secs(30);
/// The PC moved less than this: the saved village still holds.
const SAME_PLACE_KM: f64 = 3.0;

// ── The forecast ───────────────────────────────────────────────────────────

/// What the sky does, from BMKG's weather code (drives icons and animation).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sky {
    Clear,
    PartlyCloudy,
    Cloudy,
    /// Berawan tebal: heavy grey cover.
    Overcast,
    /// Udara kabur.
    Haze,
    /// Asap.
    Smoke,
    Fog,
    LightRain,
    Rain,
    HeavyRain,
    Thunder,
}

impl Sky {
    /// BMKG's codes (0 Cerah … 97 Hujan Petir); the text decides unknown ones.
    pub fn from_bmkg(code: i64, desc_id: &str, desc_en: &str) -> Sky {
        match code {
            0 => return Sky::Clear,
            1 | 2 => return Sky::PartlyCloudy,
            3 => return Sky::Cloudy,
            4 => return Sky::Overcast,
            5 => return Sky::Haze,
            10 => return Sky::Smoke,
            45 => return Sky::Fog,
            60 | 80 => return Sky::LightRain,
            61 => return Sky::Rain,
            63 | 65 => return Sky::HeavyRain,
            17 | 95 | 97 => return Sky::Thunder,
            _ => {}
        }
        let d = format!("{} {}", desc_id.to_lowercase(), desc_en.to_lowercase());
        let has = |w: &str| d.contains(w);
        if has("petir") || has("thunder") {
            Sky::Thunder
        } else if has("lebat") || has("heavy") {
            Sky::HeavyRain
        } else if has("ringan") || has("lokal") || has("light") {
            Sky::LightRain
        } else if has("hujan") || has("rain") {
            Sky::Rain
        } else if has("kabut") || has("fog") {
            Sky::Fog
        } else if has("asap") || has("smoke") {
            Sky::Smoke
        } else if has("kabur") || has("haze") {
            Sky::Haze
        } else if has("tebal") || has("overcast") {
            Sky::Overcast
        } else if has("cerah berawan") || has("partly") {
            Sky::PartlyCloudy
        } else if has("berawan") || has("cloud") {
            Sky::Cloudy
        } else {
            Sky::Clear
        }
    }


    /// How much a day's summary should show it (rain beats sun).
    fn weight(self) -> u8 {
        match self {
            Sky::Clear => 0,
            Sky::PartlyCloudy => 1,
            Sky::Cloudy => 2,
            Sky::Overcast => 3,
            Sky::Haze | Sky::Smoke => 4,
            Sky::Fog => 5,
            Sky::LightRain => 6,
            Sky::Rain => 7,
            Sky::HeavyRain => 8,
            Sky::Thunder => 9,
        }
    }

    /// The condition in the UI's language (when BMKG's own words are missing).
    pub fn label(self) -> String {
        t(match self {
            Sky::Clear => "Clear sky",
            Sky::PartlyCloudy => "Partly cloudy",
            Sky::Cloudy => "Cloudy",
            Sky::Overcast => "Overcast",
            Sky::Haze => "Haze",
            Sky::Smoke => "Smoke",
            Sky::Fog => "Fog",
            Sky::LightRain => "Light rain",
            Sky::Rain => "Rain",
            Sky::HeavyRain => "Heavy rain",
            Sky::Thunder => "Thunderstorm",
        })
    }
}

/// A local calendar date.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    pub y: i32,
    pub m: u32,
    pub d: u32,
}

impl Date {
    fn days(self) -> i64 {
        days_from_civil(self.y, self.m, self.d)
    }

    pub fn day_of_year(self) -> u32 {
        (self.days() - days_from_civil(self.y, 1, 1)) as u32 + 1
    }

    fn from_days(z: i64) -> Date {
        let (y, m, d) = civil_from_days(z);
        Date { y, m, d }
    }
}

/// One 3-hour step of BMKG's forecast.
#[derive(Debug, Clone)]
pub struct Slot {
    /// Unix seconds.
    pub utc: i64,
    /// Local date and time at the place.
    pub date: Date,
    pub hour: u32,
    pub minute: u32,
    pub temp: f32,
    pub humidity: f32,
    /// Cloud cover, %.
    pub cloud: f32,
    pub wind_kmh: f32,
    /// Where the wind comes from, degrees.
    pub wind_deg: f32,
    pub desc_id: String,
    pub desc_en: String,
    pub sky: Sky,
}

impl Slot {
    /// BMKG's own words for the sky, in the UI's language.
    pub fn description(&self) -> String {
        let s = match language() {
            Lang::Id => &self.desc_id,
            Lang::En => &self.desc_en,
        };
        if s.trim().is_empty() {
            self.sky.label()
        } else {
            s.trim().to_string()
        }
    }

    pub fn hhmm(&self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }

    /// Apparent temperature (Steadman, with BMKG's humidity and wind).
    pub fn feels_like(&self) -> f32 {
        let e = (self.humidity / 100.0) * 6.105 * (17.27 * self.temp / (237.7 + self.temp)).exp();
        self.temp + 0.33 * e - 0.70 * (self.wind_kmh / 3.6) - 4.0
    }

    /// Dew point, °C (Magnus, from the temperature and humidity).
    pub fn dew_point(&self) -> f32 {
        let g = 17.27 * self.temp / (237.7 + self.temp) + (self.humidity.max(1.0) / 100.0).ln();
        237.7 * g / (17.27 - g)
    }

    fn minutes(&self) -> f32 {
        (self.hour * 60 + self.minute) as f32
    }
}

/// One day's summary.
#[derive(Debug, Clone)]
pub struct Day {
    pub min: f32,
    pub max: f32,
    pub sky: Sky,
}

#[derive(Debug, Clone, Default)]
pub struct Forecast {
    pub province: String,
    /// "Manado" (no Kota/Kabupaten).
    pub city: String,
    pub district: String,
    pub lat: f64,
    pub lon: f64,
    /// The place's offset from UTC, minutes (WIB 420, WITA 480, WIT 540).
    pub tz_min: i32,
    pub slots: Vec<Slot>,
}

impl Forecast {
    /// The step nearest to `now` (unix seconds).
    pub fn current(&self, now: i64) -> usize {
        self.slots.iter().enumerate().min_by_key(|(_, s)| (s.utc - now).abs()).map_or(0, |(i, _)| i)
    }

    /// The local date and minute of the day at the place.
    pub fn local_now(&self, now: i64) -> (Date, f32) {
        let local = now + self.tz_min as i64 * 60;
        (Date::from_days(local.div_euclid(86_400)), local.rem_euclid(86_400) as f32 / 60.0)
    }

    /// Sunrise and sunset, local minutes after midnight (None: polar day/night).
    pub fn sun(&self, date: Date) -> Option<(f32, f32)> {
        sun_times(self.lat, self.lon, date.day_of_year(), self.tz_min)
    }

    /// Whether a step falls between sunset and sunrise.
    pub fn is_night(&self, s: &Slot) -> bool {
        match self.sun(s.date) {
            Some((rise, set)) => s.minutes() < rise || s.minutes() >= set,
            None => !(6..18).contains(&s.hour),
        }
    }

    /// Up to `n` days from today: lowest and highest temperature, and the
    /// day's most telling sky (daytime steps first).
    pub fn days(&self, now: i64, n: usize) -> Vec<Day> {
        let (today, _) = self.local_now(now);
        let mut by_day: BTreeMap<Date, Day> = BTreeMap::new();
        let mut weight: BTreeMap<Date, u8> = BTreeMap::new();
        for s in &self.slots {
            if s.date < today {
                continue;
            }
            let w = s.sky.weight() + if self.is_night(s) { 0 } else { 20 };
            let day = by_day.entry(s.date).or_insert(Day { min: s.temp, max: s.temp, sky: s.sky });
            day.min = day.min.min(s.temp);
            day.max = day.max.max(s.temp);
            let best = weight.entry(s.date).or_insert(w);
            if w > *best {
                *best = w;
                day.sky = s.sky;
            }
        }
        by_day.into_values().take(n).collect()
    }

    /// "Manado" and "Sulawesi Utara" for the header.
    pub fn title(&self) -> (String, String) {
        let city = if self.city.is_empty() { self.district.clone() } else { self.city.clone() };
        (city, self.province.clone())
    }
}

/// Parses BMKG's answer (`lokasi` + `data[0].cuaca`, a list of days of steps).
pub fn parse(json: &serde_json::Value) -> Result<Forecast, String> {
    let loc = &json["lokasi"];
    let s = |v: &serde_json::Value| v.as_str().unwrap_or("").trim().to_string();
    let mut f = Forecast {
        province: s(&loc["provinsi"]),
        city: strip_regency_prefix(&s(&loc["kotkab"])).to_string(),
        district: s(&loc["kecamatan"]),
        lat: num(&loc["lat"]).unwrap_or(0.0),
        lon: num(&loc["lon"]).unwrap_or(0.0),
        tz_min: match loc["timezone"].as_str() {
            Some("Asia/Makassar") => 480,
            Some("Asia/Jayapura") => 540,
            _ => 420,
        },
        slots: vec![],
    };
    let days = json["data"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(|d| d["cuaca"].as_array())
        .ok_or_else(|| t("BMKG's answer is not in the expected format."))?;
    for item in days.iter().filter_map(|d| d.as_array()).flatten() {
        let Some(utc) = item["utc_datetime"].as_str().and_then(parse_stamp) else { continue };
        let Some(local) = item["local_datetime"].as_str().and_then(parse_stamp) else { continue };
        let utc_secs = stamp_secs(utc);
        // The offset in the data itself beats the zone's name.
        f.tz_min = ((stamp_secs(local) - utc_secs) / 60) as i32;
        let code = item["weather"].as_i64().unwrap_or(-1);
        let desc_id = s(&item["weather_desc"]);
        let desc_en = s(&item["weather_desc_en"]);
        f.slots.push(Slot {
            utc: utc_secs,
            date: Date { y: local.0, m: local.1, d: local.2 },
            hour: local.3,
            minute: local.4,
            temp: num(&item["t"]).unwrap_or(f64::NAN) as f32,
            humidity: num(&item["hu"]).unwrap_or(0.0).clamp(0.0, 100.0) as f32,
            cloud: num(&item["tcc"]).unwrap_or(0.0).clamp(0.0, 100.0) as f32,
            wind_kmh: num(&item["ws"]).unwrap_or(0.0).max(0.0) as f32,
            wind_deg: num(&item["wd_deg"]).unwrap_or(0.0) as f32,
            sky: Sky::from_bmkg(code, &desc_id, &desc_en),
            desc_id,
            desc_en,
        });
    }
    f.slots.retain(|s| s.temp.is_finite());
    f.slots.sort_by_key(|s| s.utc);
    if f.slots.is_empty() {
        return Err(t("BMKG has no forecast for this area right now."));
    }
    Ok(f)
}

fn num(v: &serde_json::Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

/// `2026-12-17 14:00:00` → (y, m, d, h, min).
fn parse_stamp(s: &str) -> Option<(i32, u32, u32, u32, u32)> {
    let (date, time) = s.trim().split_once([' ', 'T'])?;
    let mut d = date.split('-').map(|p| p.parse::<u32>().ok());
    let (y, m, dd) = (d.next()??, d.next()??, d.next()??);
    let mut tm = time.split(':').map(|p| p.trim_end_matches('Z').parse::<u32>().ok());
    let (h, mi) = (tm.next()??, tm.next()??);
    Some((y as i32, m, dd, h, mi))
}

fn stamp_secs((y, m, d, h, mi): (i32, u32, u32, u32, u32)) -> i64 {
    days_from_civil(y, m, d) * 86_400 + h as i64 * 3600 + mi as i64 * 60
}

/// Days since 1970-01-01 (Howard Hinnant's algorithm).
fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = (yoe + era * 400) as i32 + i32::from(m <= 2);
    (y, m, d)
}

/// The render harness pins the clock here (0: the real one).
static TEST_NOW: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

pub fn set_now_for_test(unix: i64) {
    TEST_NOW.store(unix, std::sync::atomic::Ordering::Relaxed);
}

pub fn unix_now() -> i64 {
    let pinned = TEST_NOW.load(std::sync::atomic::Ordering::Relaxed);
    if pinned != 0 {
        return pinned;
    }
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Sunrise and sunset in local minutes (NOAA's general solar position).
fn sun_times(lat: f64, lon: f64, day_of_year: u32, tz_min: i32) -> Option<(f32, f32)> {
    use std::f64::consts::PI;
    let g = 2.0 * PI / 365.0 * (day_of_year as f64 - 1.0);
    let eqtime = 229.18
        * (0.000075 + 0.001868 * g.cos() - 0.032077 * g.sin() - 0.014615 * (2.0 * g).cos() - 0.040849 * (2.0 * g).sin());
    let decl = 0.006918 - 0.399912 * g.cos() + 0.070257 * g.sin() - 0.006758 * (2.0 * g).cos() + 0.000907 * (2.0 * g).sin()
        - 0.002697 * (3.0 * g).cos()
        + 0.00148 * (3.0 * g).sin();
    let phi = lat.to_radians();
    let cos_ha = 90.833f64.to_radians().cos() / (phi.cos() * decl.cos()) - phi.tan() * decl.tan();
    if !(-1.0..=1.0).contains(&cos_ha) {
        return None;
    }
    let ha = cos_ha.acos().to_degrees();
    let rise = 720.0 - 4.0 * (lon + ha) - eqtime + tz_min as f64;
    let set = 720.0 - 4.0 * (lon - ha) - eqtime + tz_min as f64;
    Some((rise.rem_euclid(1440.0) as f32, set.rem_euclid(1440.0) as f32))
}

/// "Timur", "Barat Laut"… for where the wind comes from.
pub fn compass(deg: f32) -> String {
    const KEYS: [&str; 8] = ["North", "Northeast", "East", "Southeast", "South", "Southwest", "West", "Northwest"];
    let i = ((deg.rem_euclid(360.0) + 22.5) / 45.0) as usize % 8;
    t(KEYS[i])
}

pub fn minutes_label(m: f32) -> String {
    let m = m.round() as i32;
    format!("{:02}:{:02}", m / 60 % 24, m % 60)
}

// ── Finding the place ──────────────────────────────────────────────────────

/// The village last used, kept so a PC that did not move skips geocoding.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Place {
    pub adm4: String,
    pub lat: f64,
    pub lon: f64,
}

/// How the place was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Source {
    /// Windows' location service.
    Device,
    /// The IP address (city level).
    Network,
    /// Detection failed: the last known place.
    #[default]
    Saved,
}

fn place_path() -> std::path::PathBuf {
    crate::platform::win::config_dir().join("weather.json")
}

fn load_place() -> Option<Place> {
    let bytes = std::fs::read(place_path()).ok()?;
    serde_json::from_slice::<Place>(&bytes).ok().filter(|p| is_adm4(&p.adm4))
}

fn save_place(p: &Place) {
    let path = place_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(b) = serde_json::to_vec_pretty(p) {
        let _ = std::fs::write(path, b);
    }
}

struct Regency {
    adm2: String,
    default_adm4: String,
    norm_full: String,
    norm_short: String,
    norm_prov: String,
    is_kota: bool,
}

struct District {
    adm3: String,
    adm2: String,
    norm: String,
}

struct Wilayah {
    regencies: Vec<Regency>,
    districts: Vec<District>,
}

static WILAYAH: OnceLock<Wilayah> = OnceLock::new();

/// The bundled list: `2\tadm2\tname\tprovince\tdefault adm4` and `3\tadm3\tname`.
fn wilayah() -> &'static Wilayah {
    WILAYAH.get_or_init(|| {
        let raw = include_str!("../../../assets/id_wilayah.tsv");
        let mut w = Wilayah { regencies: Vec::with_capacity(520), districts: Vec::with_capacity(7400) };
        for line in raw.lines() {
            let p: Vec<&str> = line.split('\t').collect();
            match p.as_slice() {
                ["2", adm2, name, prov, adm4, ..] => {
                    let short = strip_regency_prefix(name).to_string();
                    w.regencies.push(Regency {
                        adm2: adm2.to_string(),
                        norm_full: normalize(name),
                        norm_short: normalize(&short),
                        norm_prov: normalize(prov),
                        default_adm4: adm4.to_string(),
                        is_kota: name.to_ascii_lowercase().starts_with("kota"),
                    });
                }
                ["3", adm3, name, ..] => {
                    let adm2 = adm3.rsplit_once('.').map_or("", |(a, _)| a).to_string();
                    w.districts.push(District { adm3: adm3.to_string(), adm2, norm: normalize(name) });
                }
                _ => {}
            }
        }
        w
    })
}

fn strip_regency_prefix(name: &str) -> &str {
    let s = name.trim();
    for prefix in ["kota administrasi ", "kabupaten administrasi ", "kab. adm. ", "kabupaten ", "kota ", "kab. ", "kab "] {
        if s.len() >= prefix.len() && s.is_char_boundary(prefix.len()) && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
            return s[prefix.len()..].trim();
        }
    }
    s
}

fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for word in s.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&word.to_ascii_lowercase());
    }
    out
}

fn strip_area_prefix(norm: &str) -> &str {
    for prefix in ["kecamatan ", "kec ", "kelurahan ", "kel ", "desa "] {
        if let Some(rest) = norm.strip_prefix(prefix) {
            return rest;
        }
    }
    norm
}

fn is_adm4(s: &str) -> bool {
    let p: Vec<&str> = s.split('.').collect();
    p.len() == 4 && [2, 2, 2, 4].iter().zip(&p).all(|(n, x)| x.len() == *n && x.bytes().all(|b| b.is_ascii_digit()))
}

fn regency_exact<'a>(w: &'a Wilayah, norm: &str, prov: &str, prefer_kota: bool) -> Option<&'a Regency> {
    let stripped = normalize(strip_regency_prefix(norm));
    let explicit_kota = norm.starts_with("kota ");
    let explicit_kab = norm.starts_with("kab ") || norm.starts_with("kabupaten ");
    w.regencies.iter().filter(|r| r.norm_full == norm || r.norm_short == stripped).max_by_key(|r| {
        let kind = if explicit_kota || explicit_kab { r.is_kota == explicit_kota } else { r.is_kota == prefer_kota };
        (r.norm_full == norm, r.norm_prov == prov, kind)
    })
}

/// The adm4 codes to try for these coordinates, best first.
fn candidates(lat: f64, lon: f64) -> Result<Vec<String>, String> {
    let url = format!("{NOMINATIM_URL}?format=jsonv2&lat={lat:.5}&lon={lon:.5}&zoom=14&addressdetails=1&accept-language=id");
    let json = http::get_json(&url, &[("User-Agent", USER_AGENT)], Duration::from_secs(10))?;
    let addr = &json["address"];
    if addr["country_code"].as_str() != Some("id") {
        return Err(t("This PC seems to be outside Indonesia; BMKG only covers Indonesia."));
    }
    let get = |k: &str| addr[k].as_str().map(normalize).filter(|s| !s.is_empty());
    let prov = get("state").unwrap_or_default();
    let w = wilayah();
    let reg = [("city", true), ("county", false), ("state_district", false), ("municipality", false), ("town", true)]
        .iter()
        .filter_map(|&(k, kota)| get(k).map(|n| (n, kota)))
        .find_map(|(n, kota)| regency_exact(w, &n, &prov, kota))
        .ok_or_else(|| t("Could not match this location to a regency or city."))?;

    let village = ["village", "suburb", "hamlet", "neighbourhood", "quarter"].iter().find_map(|k| get(k)).map(|v| strip_area_prefix(&v).to_string());
    let mut out = vec![];
    for key in ["district", "city_district", "municipality", "county", "suburb", "town", "village"] {
        let Some(n) = get(key) else { continue };
        let n = strip_area_prefix(&n);
        let Some(dist) = w.districts.iter().find(|d| d.adm2 == reg.adm2 && d.norm == n) else { continue };
        out.extend(villages(&dist.adm3, village.as_deref()));
        break;
    }
    out.push(reg.default_adm4.clone());
    out.dedup();
    Ok(out)
}

/// A district's villages from wilayah.id: the ones named like `wanted`
/// first, then the rest (BMKG does not cover every village).
fn villages(adm3: &str, wanted: Option<&str>) -> Vec<String> {
    let Ok(json) = http::get_json(&format!("{VILLAGES_URL}{adm3}.json"), &[], Duration::from_secs(8)) else { return vec![] };
    let Some(list) = json["data"].as_array() else { return vec![] };
    let mut hits = vec![];
    let mut rest = vec![];
    for v in list {
        let Some(code) = v["code"].as_str().filter(|c| is_adm4(c)) else { continue };
        let name = normalize(v["name"].as_str().unwrap_or(""));
        match wanted {
            Some(w) if name == w || name.starts_with(w) || (w.len() >= 4 && name.contains(w)) => hits.push(code.to_string()),
            _ => rest.push(code.to_string()),
        }
    }
    hits.into_iter().chain(rest).take(3).collect()
}

fn distance_km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let a = ((p2 - p1) / 2.0).sin().powi(2) + p1.cos() * p2.cos() * ((lon2 - lon1).to_radians() / 2.0).sin().powi(2);
    6371.0 * 2.0 * a.sqrt().asin()
}

fn fetch(adm4: &str) -> Result<Forecast, String> {
    let json = http::get_json(&format!("{BMKG_URL}{adm4}"), &[], Duration::from_secs(12))?;
    parse(&json)
}

/// What the worker brings back.
#[derive(Debug)]
pub struct Fetched {
    pub forecast: Forecast,
    pub place: Place,
    pub source: Source,
}

/// Find the PC, then fetch its village's forecast (blocking).
fn locate_and_fetch(saved: Option<Place>) -> Result<Fetched, String> {
    let found = crate::platform::geo::device_coords()
        .map(|c| (c, Source::Device))
        .or_else(|| crate::platform::geo::network_coords().map(|c| (c, Source::Network)));

    if let Some(((lat, lon), source)) = found {
        let same = saved.as_ref().filter(|s| distance_km(s.lat, s.lon, lat, lon) < SAME_PLACE_KM);
        if let Some(s) = same {
            if let Ok(forecast) = fetch(&s.adm4) {
                return Ok(Fetched { forecast, place: s.clone(), source });
            }
        }
        match candidates(lat, lon) {
            Ok(codes) => {
                let mut last = String::new();
                for code in codes {
                    match fetch(&code) {
                        // Keep the PC's own coordinates, not the village's, for the next distance check.
                        Ok(forecast) => return Ok(Fetched { forecast, place: Place { adm4: code, lat, lon }, source }),
                        Err(e) => last = e,
                    }
                }
                if saved.is_none() {
                    return Err(last);
                }
            }
            Err(e) if saved.is_none() => return Err(e),
            Err(_) => {}
        }
    }
    match saved {
        Some(s) => fetch(&s.adm4).map(|forecast| Fetched { forecast, place: s, source: Source::Saved }),
        None => Err(t("Could not find where this PC is. Turn on location for desktop apps in Windows Settings → Privacy → Location.")),
    }
}

// ── State on the UI thread ─────────────────────────────────────────────────

#[derive(Default)]
pub struct Weather {
    pub forecast: Option<Arc<Forecast>>,
    pub source: Source,
    pub busy: bool,
    pub error: Option<String>,
    /// When the forecast on screen came in (local clock).
    pub updated: Option<LocalTime>,
    next_at: Option<Instant>,
    saved: Option<Place>,
    loaded: bool,
}

impl Weather {
    /// Time to fetch again (at once on the first frame).
    pub fn due(&self, now: Instant) -> bool {
        !self.busy && self.next_at.is_none_or(|t| now >= t)
    }

    /// Starts a refresh on a worker thread; the answer comes as `AppEvent::Weather`.
    pub fn refresh(&mut self, now: Instant) {
        if self.busy {
            return;
        }
        if !self.loaded {
            self.loaded = true;
            self.saved = load_place();
        }
        self.busy = true;
        self.next_at = Some(now + REFRESH_EVERY);
        let saved = self.saved.clone();
        std::thread::spawn(move || {
            // WinRT (the location service) wants COM on this thread.
            unsafe {
                let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
            }
            let result = locate_and_fetch(saved);
            events::send(AppEvent::Weather(Box::new(result)));
        });
    }

    pub fn finished(&mut self, result: Result<Fetched, String>, now: Instant) {
        self.busy = false;
        match result {
            Ok(f) => {
                save_place(&f.place);
                self.saved = Some(f.place);
                self.source = f.source;
                self.forecast = Some(Arc::new(f.forecast));
                self.updated = Some(crate::core::clock::now());
                self.error = None;
                self.next_at = Some(now + REFRESH_EVERY);
            }
            Err(e) => {
                crate::core::log::line(format!("weather: {e}"));
                self.error = Some(e);
                let wait = if self.forecast.is_some() { RETRY_AFTER } else { FIRST_RETRY_AFTER };
                self.next_at = Some(now + wait);
            }
        }
    }

    /// For the render harness: a forecast without the network.
    pub fn set_for_test(&mut self, f: Forecast) {
        self.forecast = Some(Arc::new(f));
        self.updated = Some(LocalTime { year: 2026, month: 12, day: 17, weekday: 4, hour: 17, minute: 9, second: 0 });
        self.source = Source::Device;
        self.next_at = Some(Instant::now() + Duration::from_secs(1 << 30));
        self.loaded = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
        "lokasi": {"adm4": "71.71.06.1001", "provinsi": "Sulawesi Utara", "kotkab": "Kota Manado",
                   "kecamatan": "Sario", "desa": "Sario Utara", "lon": 124.834, "lat": 1.4714, "timezone": "Asia/Makassar"},
        "data": [{"cuaca": [
            [{"t": 25, "tcc": 82, "weather": 2, "weather_desc": "Cerah Berawan", "weather_desc_en": "Partly Cloudy",
              "wd_deg": 121, "ws": 6.3, "hu": 90, "utc_datetime": "2026-12-17 14:00:00", "local_datetime": "2026-12-17 22:00:00"}],
            [{"t": 24, "tcc": 90, "weather": 61, "weather_desc": "Hujan Sedang", "weather_desc_en": "Moderate Rain",
              "wd_deg": 90, "ws": 7.2, "hu": 95, "utc_datetime": "2026-12-17 17:00:00", "local_datetime": "2026-12-18 01:00:00"},
             {"t": 30, "tcc": 40, "weather": 1, "weather_desc": "Cerah Berawan", "weather_desc_en": "Partly Cloudy",
              "wd_deg": 180, "ws": 10.8, "hu": 70, "utc_datetime": "2026-12-18 05:00:00", "local_datetime": "2026-12-18 13:00:00"}]
        ]}]
    }"#;

    #[test]
    fn parses_bmkg() {
        let f = parse(&serde_json::from_str(SAMPLE).unwrap()).unwrap();
        assert_eq!(f.city, "Manado");
        assert_eq!(f.province, "Sulawesi Utara");
        assert_eq!(f.tz_min, 480);
        assert_eq!(f.slots.len(), 3);
        assert_eq!(f.slots[1].sky, Sky::Rain);
        assert_eq!(f.slots[1].date, Date { y: 2026, m: 12, d: 18 });
        // 2026-12-17 15:00 UTC is nearest the first step.
        let now = stamp_secs((2026, 12, 17, 15, 0));
        assert_eq!(f.current(now), 0);
        let days = f.days(now, 3);
        assert_eq!(days.len(), 2);
        // The rain at night loses to the daytime sky for the 18th.
        assert_eq!(days[1].sky, Sky::PartlyCloudy);
        assert_eq!((days[1].min, days[1].max), (24.0, 30.0));
        assert!(f.is_night(&f.slots[0]));
        assert!(!f.is_night(&f.slots[2]));
    }

    #[test]
    fn calendar_math() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(days_from_civil(2026, 12, 17)), (2026, 12, 17));
        assert_eq!(Date { y: 2026, m: 12, d: 31 }.day_of_year(), 365);
    }

    #[test]
    fn sunrise_in_manado() {
        // Manado (124.8° E, 1.5° N), mid-December: solar noon about 11:37 WITA,
        // about 12 h of day: sunrise near 05:38, sunset near 17:37.
        let (rise, set) = sun_times(1.4714, 124.834, 351, 480).unwrap();
        assert!((rise - (5.0 * 60.0 + 38.0)).abs() < 5.0, "{}", minutes_label(rise));
        assert!((set - (17.0 * 60.0 + 37.0)).abs() < 5.0, "{}", minutes_label(set));
    }

    #[test]
    fn sky_codes() {
        assert_eq!(Sky::from_bmkg(0, "Cerah", "Sunny"), Sky::Clear);
        assert_eq!(Sky::from_bmkg(4, "Berawan Tebal", "Overcast"), Sky::Overcast);
        assert_eq!(Sky::from_bmkg(95, "Hujan Petir", "Thunderstorm"), Sky::Thunder);
        assert_eq!(Sky::from_bmkg(-1, "Hujan Lebat", ""), Sky::HeavyRain);
        assert_eq!(Sky::from_bmkg(-1, "Kabut", "Fog"), Sky::Fog);
    }

    #[test]
    fn wilayah_list_loads() {
        let w = wilayah();
        assert!(w.regencies.len() > 500 && w.districts.len() > 7000);
        let manado = regency_exact(w, "kota manado", "sulawesi utara", true).unwrap();
        assert_eq!(manado.adm2, "71.71");
        assert!(is_adm4(&manado.default_adm4));
    }

    /// Hits the network: `cargo test live_weather -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_weather() {
        let f = locate_and_fetch(None).expect("weather");
        let now = unix_now();
        let s = &f.forecast.slots[f.forecast.current(now)];
        println!("{:?} {} {:?} {} {}°C {}", f.source, f.place.adm4, f.forecast.title(), f.forecast.district, s.temp, s.desc_id);
        println!("sun {:?}", f.forecast.sun(f.forecast.local_now(now).0).map(|(a, b)| (minutes_label(a), minutes_label(b))));
    }

}
