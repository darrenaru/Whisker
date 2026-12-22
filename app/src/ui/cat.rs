//! Whisker si kucing: otak emosi, "telinga" musik, dan gambar wajahnya di notch.
//!
//! Alurnya per frame:
//! 1. `CatBrain::step` baca keadaan sekitar (mouse, notifikasi, baterai, lagu, lama ditinggal).
//! 2. Keadaan itu jadi "dorongan" emosi, lalu emosinya dihaluskan pelan-pelan.
//! 3. Semua emosi dicampur jadi satu pose target, dan pose dikejar pakai pegas
//!    biar geraknya organik (ada sedikit ayunan, nggak pernah loncat tiba-tiba).
//! 4. Aksi sekali jalan (menguap, meregang, celingukan, dst.) ditumpuk di atasnya.
//!
//! `draw_cat` cuma menggambar hasil akhirnya, jadi logika dan gambar nggak campur aduk.

use crate::ui::canvas::Canvas;
use crate::ui::theme::{rgba, Theme};
use std::cell::Cell;
use std::f32::consts::{PI, TAU};
use crate::core::geom::PathBuilder;

// ---------------------------------------------------------------------------
// Emosi
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Emotion {
    Happy,
    Curious,
    Sad,
    Sleepy,
    Surprised,
}

impl Emotion {
    fn idx(self) -> usize {
        self as usize
    }
}

/// Seberapa sering layar perlu digambar ulang demi si kucing
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CatActivity {
    /// Cuma napas pelan: cukup 30 fps
    Calm,
    /// Lagi gerak beneran (kedip, aksi, joget): pakai refresh rate monitor
    Lively,
}

// ---------------------------------------------------------------------------
// Pegas: inti dari semua gerakan halus
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct Spring {
    x: f32,
    v: f32,
}

impl Spring {
    const fn at(x: f32) -> Self {
        Self { x, v: 0.0 }
    }

    /// Pegas teredam (semi-implicit Euler, dipecah jadi langkah kecil biar stabil di fps rendah)
    fn step(&mut self, target: f32, hz: f32, zeta: f32, dt: f32) {
        let w = TAU * hz;
        let n = ((dt * w / 0.35).ceil() as usize).clamp(1, 12);
        let h = dt / n as f32;
        for _ in 0..n {
            let a = w * w * (target - self.x) - 2.0 * zeta * w * self.v;
            self.v += a * h;
            self.x += self.v * h;
        }
    }
}

// ---------------------------------------------------------------------------
// Pose wajah
// ---------------------------------------------------------------------------

const OPEN: usize = 0; // tinggi mata (1 = normal)
const WIDE: usize = 1; // lebar mata
const HAPPY: usize = 2; // mata melengkung ^ ^
const SLANT: usize = 3; // + sedih (ujung luar turun), - kesal (ujung dalam turun)
const LID: usize = 4; // kelopak atas berat
const MOUTH: usize = 5; // mulut terbuka
const SMILE: usize = 6; // + senyum, - cemberut
const HEAD_Y: usize = 7; // px, + = kepala turun
const HEAD_X: usize = 8; // px
const TILT: usize = 9; // radian
const SX: usize = 10; // skala horizontal (napas, meregang)
const SY: usize = 11; // skala vertikal
const GLOW: usize = 12; // terang cahaya mata
const ASYM: usize = 13; // satu mata lebih lebar (penasaran)
const ROUND: usize = 14; // bentuk mulut: + bulat "o", - lebar/meringis
const N: usize = 15;

const NEUTRAL: [f32; N] = [1.0, 1.0, 0.0, 0.0, 0.08, 0.0, 0.25, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 0.0, 0.0];

/// Perubahan pose untuk tiap emosi (ditambahkan ke NEUTRAL sesuai kadarnya)
const EMOTION_POSE: [[f32; N]; 5] = [
    // Senang: mata ^ ^, senyum lebar, kepala sedikit naik, cahaya hangat
    [0.0, 0.02, 0.85, 0.0, -0.08, 0.10, 0.75, -0.6, 0.0, 0.0, 0.02, 0.0, 0.25, 0.0, -0.45],
    // Penasaran: mata membesar, satu mata lebih lebar, kepala miring (arah diatur terpisah)
    [0.12, 0.05, 0.0, 0.0, -0.08, 0.0, -0.12, -0.4, 0.0, 0.0, 0.0, 0.0, 0.12, 0.07, 0.3],
    // Sedih: ujung luar mata turun, cemberut, kepala menunduk, cahaya meredup
    [-0.12, -0.02, 0.0, 0.9, 0.22, 0.0, -1.15, 1.6, 0.0, 0.0, -0.02, -0.03, -0.35, 0.0, 0.2],
    // Ngantuk: kelopak berat, kepala turun, redup
    [-0.1, 0.0, 0.0, 0.15, 0.55, 0.0, -0.15, 0.9, 0.0, 0.0, 0.0, -0.02, -0.3, 0.0, 0.0],
    // Kaget: mata bulat besar, mulut "o", kepala tersentak ke atas
    [0.26, 0.22, 0.0, 0.0, -0.08, 0.38, -0.35, -1.2, 0.0, 0.0, -0.03, 0.07, 0.5, 0.0, 0.95],
];

/// Kekakuan pegas tiap bagian pose: (frekuensi Hz, redaman)
const POSE_SPRING: [(f32, f32); N] = [
    (5.0, 0.62),
    (4.5, 0.6),
    (3.6, 0.8),
    (3.0, 0.85),
    (3.2, 0.9),
    (5.0, 0.7),
    (3.4, 0.8),
    (3.2, 0.5),
    (2.0, 0.7),
    (2.2, 0.62),
    (4.0, 0.45),
    (4.0, 0.45),
    (2.0, 1.0),
    (2.5, 0.8),
    (4.5, 0.8),
];

/// Waktu paruh dorongan sesaat (detik) per emosi
const IMPULSE_HALF_LIFE: [f32; 5] = [3.0, 2.5, 6.0, 4.0, 0.9];
/// Kecepatan emosi naik / turun
const ATTACK: [f32; 5] = [6.0, 5.0, 1.8, 0.9, 22.0];
const RELEASE: [f32; 5] = [1.6, 2.0, 0.8, 1.4, 2.5];

// ---------------------------------------------------------------------------
// Aksi sekali jalan
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Act {
    None,
    Yawn,
    Stretch,
    LookAround,
    HeadTilt,
    Shake,
    Hop,
    Sigh,
    NodOff,
    Sniff,
    Startle,
    Dream,
    /// Ikan turun dari atas notch, ditangkap lalu dikunyah
    FishSnack,
    /// Jilat-jilat bersihin badan, mata merem keenakan
    Groom,
    /// Ngintai kunang-kunang terus nerkam
    Play,
    /// Bosan: lirik ke atas, muter mata, "..."
    Bored,
    /// Lidah melet dikit, muka polos
    Blep,
    /// Hidung gatal, terus bersin
    Sneeze,
    /// Ngeong: "mi" lebar, "a" nganga, lalu membulat jadi "ow"
    Meow,
}

impl Act {
    fn duration(self) -> f32 {
        match self {
            Act::None => 0.0,
            Act::Yawn => 2.8,
            Act::Stretch => 2.4,
            Act::LookAround => 3.4,
            Act::HeadTilt => 2.6,
            Act::Shake => 1.0,
            Act::Hop => 0.75,
            Act::Sigh => 2.4,
            Act::NodOff => 3.2,
            Act::Sniff => 1.2,
            Act::Startle => 0.9,
            Act::Dream => 0.9,
            Act::FishSnack => 7.5,
            Act::Groom => 3.8,
            Act::Play => 3.6,
            Act::Bored => 4.5,
            Act::Blep => 2.8,
            Act::Sneeze => 1.5,
            Act::Meow => 0.95,
        }
    }
}

/// Efek aksi ke pose (langsung ditambahkan setelah pegas karena kurvanya sudah halus)
struct ActFx {
    d: [f32; N],
    lid: f32,
    gaze: Option<(f32, f32)>,
    nose: f32,
    props: Props,
}

/// Benda-benda kecil di sekitar wajah (koordinat lokal, satuan = skala kucing).
/// Ikan & kunang-kunang nggak ikut gerak kepala, jadi posisinya relatif ke titik jangkar.
#[derive(Clone, Copy, Default)]
struct Props {
    tongue: f32,
    fish_x: f32,
    fish_y: f32,
    fish_a: f32,
    fish_bite: f32,
    fish_wiggle: f32,
    line_y: f32,
    line_a: f32,
    mote_x: f32,
    mote_y: f32,
    mote_a: f32,
    dots: f32,
    /// Stik drum bayangan: 0 = terangkat, 1 = lagi mukul (kiri, kanan)
    drum: [f32; 2],
    drum_a: f32,
}

// ---------------------------------------------------------------------------
// Telinga musik
// ---------------------------------------------------------------------------

const EAR_HZ: f32 = 30.0;
const EAR_N: usize = 240; // 8 detik riwayat

const M_SAD: usize = 0;
const M_PARTY: usize = 1;
const M_UPBEAT: usize = 2;
const M_CHILL: usize = 3;

/// "Telinga" si kucing: dari level volume keluaran, tebak tempo, ketukan, dan suasana lagu.
/// Datanya cuma level puncak suara (bukan spektrum), jadi suasana lagu ditebak dari
/// tempo, kerasnya, kerapatan hentakan, dan seberapa jelas beat-nya, plus petunjuk dari judul.
struct MusicEar {
    acc: f32,
    onset: [f32; EAR_N],
    head: usize,
    filled: usize,
    prev: [f32; 3],
    energy: f32,
    fast_energy: f32,
    density: f32,
    onset_mean: f32,
    onset_var: f32,
    since_onset: f32,
    bpm: f32,
    clarity: f32,
    phase: f32,
    phase_fix: f32,
    beat_pulse: f32,
    beats: u32,
    analyze_cd: f32,
    listening: f32,
    quiet_for: f32,
    surge: f32,
    groove: f32,
    /// Lagi beneran ada suara? (status "play" doang nggak cukup, bisa aja volume 0 / mute)
    hearing: bool,
    silent_for: f32,
    /// Intensitas suara saat ini (cepat naik, cepat turun), sudah ikut volume
    level: f32,
    /// Denyut dari hentakan yang beneran kedeteksi di audio
    hit: f32,
    hint: [f32; 4],
    title_key: u64,
    mood_target: [f32; 4],
    mood: [f32; 4],
}

impl MusicEar {
    fn new() -> Self {
        Self {
            acc: 0.0,
            onset: [0.0; EAR_N],
            head: 0,
            filled: 0,
            prev: [0.0; 3],
            energy: 0.0,
            fast_energy: 0.0,
            density: 0.0,
            onset_mean: 0.02,
            onset_var: 0.0004,
            since_onset: 1.0,
            bpm: 110.0,
            clarity: 0.0,
            phase: 0.0,
            phase_fix: 0.0,
            beat_pulse: 0.0,
            beats: 0,
            analyze_cd: 0.0,
            listening: 0.0,
            quiet_for: 0.0,
            surge: 0.0,
            groove: 0.0,
            hearing: false,
            silent_for: 10.0,
            level: 0.0,
            hit: 0.0,
            hint: [0.0; 4],
            title_key: 0,
            mood_target: [0.0; 4],
            mood: [0.0; 4],
        }
    }

    /// Seberapa yakin si kucing sama tebakannya (naik setelah beberapa detik dengerin)
    fn confidence(&self) -> f32 {
        smoothstep(1.5, 5.0, self.listening)
    }

    fn moods(&self) -> [f32; 4] {
        let c = self.confidence();
        [self.mood[0] * c, self.mood[1] * c, self.mood[2] * c, self.mood[3] * c]
    }

    /// Mengembalikan true kalau barusan lewat satu ketukan
    fn update(&mut self, dt: f32, playing: bool, peak: f32, title: &str, artist: &str) -> bool {
        self.beat_pulse *= (-dt * 7.0).exp();
        self.surge *= (-dt * 1.6).exp();
        self.hit *= (-dt * 9.0).exp();

        // Cuma dianggap "dengar musik" kalau pemutar lagi play DAN suaranya kedengeran
        let lvl = if playing { peak.clamp(0.0, 1.0) } else { 0.0 };
        if lvl > 0.015 {
            self.silent_for = 0.0;
        } else {
            self.silent_for += dt;
        }
        let hearing = playing && self.silent_for < 0.5;
        self.hearing = hearing;
        let rate = if lvl > self.level { 25.0 } else { 7.0 };
        self.level += (lvl - self.level) * (1.0 - (-dt * rate).exp());

        let key = hash_str(title) ^ hash_str(artist).rotate_left(17);
        if key != self.title_key {
            self.title_key = key;
            self.hint = title_hints(title, artist);
            // Lagu baru: dengerin dulu dari awal
            self.listening = self.listening.min(0.8);
        }

        let target_groove = if hearing {
            smoothstep(0.1, 0.42, self.clarity) * smoothstep(0.06, 0.3, self.energy)
        } else {
            0.0
        };
        // Suara hilang -> joget cepat berhenti, balik ke idle
        let groove_rate = if hearing { 1.8 } else { 6.0 };
        self.groove += (target_groove - self.groove) * (1.0 - (-dt * groove_rate).exp());

        if !hearing {
            self.listening = (self.listening - dt * 0.6).max(0.0);
            let k = 1.0 - (-dt / 2.5).exp();
            for m in self.mood.iter_mut() {
                *m -= *m * k;
            }
            self.quiet_for += dt;
            if self.quiet_for > 4.0 {
                self.filled = 0;
                self.clarity *= 0.5;
            }
            return false;
        }
        self.quiet_for = 0.0;
        self.listening += dt;

        self.acc += dt;
        let step = 1.0 / EAR_HZ;
        while self.acc >= step {
            self.acc -= step;
            self.push(peak);
        }

        // Fase ketukan maju sesuai tempo; koreksi fase dicicil biar joget nggak tersentak
        let fix = self.phase_fix * (dt * 6.0).min(1.0);
        self.phase_fix -= fix;
        self.phase += dt * self.bpm / 60.0 + fix;
        let mut beat = false;
        while self.phase >= 1.0 {
            self.phase -= 1.0;
            self.beats = self.beats.wrapping_add(1);
            self.beat_pulse = 1.0;
            beat = true;
        }
        while self.phase < 0.0 {
            self.phase += 1.0;
        }

        self.analyze_cd -= dt;
        if self.analyze_cd <= 0.0 {
            self.analyze_cd = 0.5;
            self.analyze();
        }
        let k = 1.0 - (-dt / 3.0).exp();
        for i in 0..4 {
            self.mood[i] += (self.mood_target[i] - self.mood[i]) * k;
        }
        beat
    }

    fn push(&mut self, peak: f32) {
        let step = 1.0 / EAR_HZ;
        let e = peak.clamp(0.0, 1.0).powf(0.6);
        let avg = (self.prev[0] + self.prev[1] + self.prev[2]) / 3.0;
        let o = (e - avg).max(0.0);
        self.prev = [e, self.prev[0], self.prev[1]];

        self.onset[self.head] = o;
        self.head = (self.head + 1) % EAR_N;
        self.filled = (self.filled + 1).min(EAR_N);

        self.energy += (e - self.energy) * (step / 2.0);
        self.fast_energy += (e - self.fast_energy) * (step / 0.3).min(1.0);
        if self.fast_energy - self.energy > 0.16 {
            self.surge = 1.0;
        }

        let k = step / 4.0;
        self.onset_mean += (o - self.onset_mean) * k;
        self.onset_var += ((o - self.onset_mean).powi(2) - self.onset_var) * k;
        self.density *= (-step / 3.0).exp();
        self.since_onset += step;

        let thr = self.onset_mean + 1.4 * self.onset_var.max(0.0).sqrt() + 0.01;
        if o > thr && self.since_onset > 0.2 {
            self.since_onset = 0.0;
            self.density += 1.0 / 3.0;
            // Hentakan asli: makin keras suaranya, makin kuat denyutnya
            self.hit = (0.4 + 0.6 * smoothstep(0.05, 0.6, e)).max(self.hit);
            // Tarik fase ke ketukan terdekat (phase-locked loop sederhana)
            let p = self.phase + self.phase_fix;
            let err = if p > 0.5 { p - 1.0 } else { p };
            self.phase_fix -= err * (0.15 + 0.25 * self.clarity);
        }
    }

    fn analyze(&mut self) {
        let n = self.filled;
        if n < 90 {
            return;
        }
        let start = (self.head + EAR_N - n) % EAR_N;
        let mut o: Vec<f32> = (0..n).map(|i| self.onset[(start + i) % EAR_N]).collect();
        let mean = o.iter().sum::<f32>() / n as f32;
        for v in o.iter_mut() {
            *v -= mean;
        }
        let r0 = o.iter().map(|v| v * v).sum::<f32>() / n as f32;
        if r0 < 1e-7 {
            self.clarity *= 0.6;
            self.compute_mood();
            return;
        }
        let acf = |lag: usize| -> f32 {
            if lag >= n {
                return 0.0;
            }
            let mut s = 0.0;
            for i in lag..n {
                s += o[i] * o[i - lag];
            }
            s / (n - lag) as f32
        };
        let mut best_lag = 0usize;
        let mut best_score = f32::MIN;
        let mut r = [0.0f32; 34];
        for (lag, slot) in r.iter_mut().enumerate().take(34).skip(9) {
            *slot = acf(lag);
        }
        for (lag, &corr) in r.iter().enumerate().take(33).skip(10) {
            let bpm = 60.0 * EAR_HZ / lag as f32;
            let harmonic = if lag * 2 + 30 < n { acf(lag * 2) * 0.5 } else { 0.0 };
            let prior = (-0.5 * ((bpm / 118.0).log2() / 0.75).powi(2)).exp();
            let score = (corr + harmonic) * prior;
            if score > best_score {
                best_score = score;
                best_lag = lag;
            }
        }
        if best_lag == 0 {
            return;
        }
        // Haluskan lag pakai interpolasi parabola
        let (a, b, c) = (r[best_lag - 1], r[best_lag], r[(best_lag + 1).min(33)]);
        let denom = a - 2.0 * b + c;
        let shift = if denom.abs() > 1e-9 { (0.5 * (a - c) / denom).clamp(-0.5, 0.5) } else { 0.0 };
        let lag_f = best_lag as f32 + shift;
        let bpm_new = 60.0 * EAR_HZ / lag_f;
        let clar = (b / r0).clamp(0.0, 1.0);

        if clar > 0.12 {
            if (bpm_new / self.bpm - 1.0).abs() < 0.08 {
                self.bpm += (bpm_new - self.bpm) * 0.3;
            } else if clar > self.clarity * 0.8 || self.clarity < 0.2 {
                self.bpm = bpm_new;
            }
        }
        self.clarity += (clar - self.clarity) * 0.35;
        self.compute_mood();
    }

    fn compute_mood(&mut self) {
        let tempo_n = smoothstep(70.0, 140.0, self.bpm);
        let loud = smoothstep(0.15, 0.55, self.energy);
        let busy = smoothstep(0.6, 3.2, self.density);
        let groove = smoothstep(0.12, 0.45, self.clarity);
        let arousal = (0.38 * tempo_n + 0.37 * loud + 0.25 * busy) * (0.7 + 0.3 * groove);
        let dance_band = smoothstep(96.0, 108.0, self.bpm) * (1.0 - smoothstep(140.0, 155.0, self.bpm));

        let mut party = smoothstep(0.5, 0.75, arousal) * groove * dance_band;
        let mut upbeat = smoothstep(0.38, 0.6, arousal) * (1.0 - party * 0.7);
        let calm = 1.0 - smoothstep(0.28, 0.5, arousal);
        let mut chill = calm * (0.45 + 0.55 * groove);
        let mut sad = calm * (1.0 - groove) * 0.85;

        let h = self.hint;
        sad += 0.9 * h[M_SAD];
        party += 0.7 * h[M_PARTY];
        upbeat += 0.6 * h[M_UPBEAT];
        chill += 0.7 * h[M_CHILL];
        if h[M_SAD] > 0.0 {
            party *= 0.4;
            upbeat *= 0.4;
            chill *= 0.6;
        }
        let mut m = [sad, party, upbeat, chill];
        let sum: f32 = m.iter().sum();
        if sum > 1.0 {
            for v in m.iter_mut() {
                *v /= sum;
            }
        }
        self.mood_target = m;
    }
}

/// Petunjuk suasana dari judul/artis: [sedih, party, ceria, santai]
fn title_hints(title: &str, artist: &str) -> [f32; 4] {
    let text = format!("{} {}", title, artist).to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    let mut h = [0.0f32; 4];
    if has(&[
        "sad", "galau", "sedih", "patah hati", "broken", "cry", "lonely", "alone", "rindu", "hurt",
        "tears", "menangis", "kenangan", "goodbye", "sendiri", "sakit hati", "kehilangan", "pergi",
        "heartbreak", "miss you", "luka", "terluka",
    ]) {
        h[M_SAD] = 1.0;
    }
    if has(&[
        "remix", "dj ", "dj-", "party", "dance", "edm", "club", "house", "techno", "koplo",
        "jedag", "funkot", "breakbeat", "disco", "rave", "bass boost", "drop",
    ]) {
        h[M_PARTY] = 1.0;
    }
    if has(&["happy", "summer", "sunshine", "ceria", "fun", "senang", "bahagia", "joy", "good vibes"]) {
        h[M_UPBEAT] = 1.0;
    }
    if has(&[
        "lofi", "lo-fi", "chill", "relax", "sleep", "calm", "ambient", "acoustic", "piano",
        "rain", "study", "santai", "tidur", "meditation", "jazz", "slow",
    ]) {
        h[M_CHILL] = 1.0;
    }
    h
}

fn hash_str(s: &str) -> u64 {
    // FNV-1a: cukup buat tahu judulnya ganti atau nggak
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

// ---------------------------------------------------------------------------
// Gaya joget: gantian tiap beberapa birama biar nggak monoton
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Groove {
    /// Ngangguk-ngangguk santai ngikutin ketukan
    Bob,
    /// Goyang kiri-kanan pelan satu birama penuh, mata sayu
    Sway,
    /// Joget: mantul tiap ketukan sambil geser kiri-kanan
    Dance,
    /// Main drum bayangan, stik kiri-kanan gantian mukul di ketukan
    Drums,
    /// Headbang: kepala dihentak dalam tiap ketukan, mata merem
    Headbang,
}

const GROOVES: [Groove; 5] = [Groove::Bob, Groove::Sway, Groove::Dance, Groove::Drums, Groove::Headbang];

impl Groove {
    fn idx(self) -> usize {
        self as usize
    }
}

/// Efek satu gaya joget ke wajah (ditimbang lalu ditambahkan ke frame)
#[derive(Clone, Copy, Default)]
struct GrooveFx {
    head_x: f32,
    head_y: f32,
    tilt: f32,
    sx: f32,
    sy: f32,
    mouth: f32,
    happy: f32,
    slant: f32,
    lid: f32,
    smile: f32,
    glow: f32,
    gaze_x: f32,
    gaze_y: f32,
    drum: [f32; 2],
    drum_a: f32,
}

impl GrooveFx {
    fn add(&mut self, o: &GrooveFx, w: f32) {
        self.head_x += o.head_x * w;
        self.head_y += o.head_y * w;
        self.tilt += o.tilt * w;
        self.sx += o.sx * w;
        self.sy += o.sy * w;
        self.mouth += o.mouth * w;
        self.happy += o.happy * w;
        self.slant += o.slant * w;
        self.lid += o.lid * w;
        self.smile += o.smile * w;
        self.glow += o.glow * w;
        self.gaze_x += o.gaze_x * w;
        self.gaze_y += o.gaze_y * w;
        self.drum[0] += o.drum[0] * w;
        self.drum[1] += o.drum[1] * w;
        self.drum_a += o.drum_a * w;
    }
}

/// Hentakan yang nyambung mulus: mulai turun sebelum ketukan, mentok tepat di ketukan, lalu balik.
/// `ph` = fase dalam ketukan (0..1). Nilainya 1 tepat di ketukan, jadi nggak ada lompatan pas fase muter.
fn beat_hit(ph: f32, pre: f32, post: f32) -> f32 {
    smoothstep(1.0 - pre, 1.0, ph).max(1.0 - smoothstep(0.0, post, ph))
}

// ---------------------------------------------------------------------------
// Partikel kecil: air mata dan "z" waktu tidur
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Tear {
    side: f32,
    age: f32,
}

#[derive(Clone, Copy)]
struct Zz {
    age: f32,
    drift: f32,
    size: f32,
}

/// Not balok yang melayang waktu joget
#[derive(Clone, Copy)]
struct Note {
    age: f32,
    side: f32,
    drift: f32,
    /// false = ♪ (satu), true = ♫ (dua not disambung)
    double: bool,
}

const TEAR_LIFE: f32 = 1.9;
const Z_LIFE: f32 = 3.4;
const NOTE_LIFE: f32 = 1.7;

// ---------------------------------------------------------------------------
// Input dari dunia luar
// ---------------------------------------------------------------------------

pub struct CatInputs<'a> {
    pub dt: f32,
    /// Posisi mouse di koordinat kanvas
    pub cursor: (f32, f32),
    /// Detik sejak mouse terakhir bergerak
    pub cursor_idle: f32,
    pub cursor_near: bool,
    /// Detik sejak pengguna terakhir aktif (mouse / keyboard)
    pub idle_secs: f32,
    pub collapsed: bool,
    pub playing: bool,
    /// Level suara mentah (nggak ikut volume master), dipakai buat nangkep ketukan
    pub audio_peak: f32,
    pub title: &'a str,
    pub artist: &'a str,
    pub ai_thinking: bool,
    pub celebration: f32,
}

/// Hasil akhir yang dibaca `draw_cat`
#[derive(Clone, Copy, Default)]
struct CatFrame {
    open: f32,
    wide: f32,
    happy: f32,
    slant: f32,
    lid_heavy: f32,
    closure: f32,
    mouth: f32,
    /// Bentuk mulut: + bulat "o", - lebar/meringis
    round: f32,
    smile: f32,
    head_x: f32,
    head_y: f32,
    tilt: f32,
    sx: f32,
    sy: f32,
    glow: f32,
    asym: f32,
    gaze_x: f32,
    gaze_y: f32,
    yaw: f32,
    nose: f32,
    rim: f32,
    /// Kedip sebelah (mata kiri, mata kanan), 1 = merem
    wink: [f32; 2],
    props: Props,
}

// ---------------------------------------------------------------------------
// Otak
// ---------------------------------------------------------------------------

pub struct CatBrain {
    rng: fastrand::Rng,
    t: f32,

    // Kepribadian (diacak tiap sesi biar nggak pernah persis sama)
    playful: f32,
    sleepyhead: f32,
    drift_phase: [f32; 3],

    // Emosi
    level: [f32; 5],
    impulse: [f32; 5],
    hold: [f32; 5],
    tilt_sign: f32,
    asym_sign: f32,

    // Pose
    pose: [Spring; N],

    // Tatapan
    gaze_x: Spring,
    gaze_y: Spring,
    attention: f32,
    wander_at: f32,
    wander: (f32, f32),
    micro_at: f32,
    micro: (f32, f32),
    last_gaze_target: (f32, f32),

    // Kedip
    next_blink: f32,
    blink_t: f32,
    blink_dur: f32,
    blink_again: bool,

    // Tidur
    asleep: bool,
    sleep_amt: Spring,
    fell_asleep_at: f32,

    // Napas & postur
    breath_phase: f32,
    posture_at: f32,
    posture: (f32, f32),

    // Aksi
    act: Act,
    act_t: f32,
    act_sign: f32,
    act_amp: f32,
    last_act: Act,
    /// Beberapa aksi terakhir, biar nggak itu-itu terus
    recent_acts: [Act; 4],
    /// Kebiasaan favorit sesi ini (lebih sering dilakuin)
    habit: Act,
    last_snack: f32,
    /// Kapan tidur siangnya selesai sendiri
    nap_until: f32,
    /// Habis bangun, jangan langsung tidur lagi sebelum waktu ini
    doze_after: f32,
    next_idle_act: f32,
    queued: Option<(f32, Act)>,

    // Sensor mouse
    prev_cursor: (f32, f32),
    cursor_speed: f32,
    quiet_for: f32,
    burst_for: f32,
    surprise_cd: f32,

    // Ingatan kejadian
    prev_celebration: f32,
    prev_collapsed: bool,
    open_for: f32,
    prev_idle: f32,
    sad_music_for: f32,

    // Gaya joget
    groove_style: Groove,
    groove_prev: Groove,
    /// 0..1 progres peralihan dari gaya lama ke gaya baru
    groove_blend: f32,
    /// Ketukan ke berapa boleh ganti gaya lagi
    groove_switch_beat: u32,
    groove_recent: [Groove; 2],
    /// Selera joget sesi ini (diacak), biar tiap hari kucingnya punya gaya favorit beda
    groove_taste: [f32; 5],
    /// Barusan ada "drop": boleh langsung ganti gaya di ketukan berikutnya
    groove_drop: bool,
    prev_surge: f32,
    /// Hentakan kick yang dihaluskan dikit (naik ~20 ms) biar kepala nggak loncat dalam satu frame
    hit_follow: Spring,
    /// Seberapa heboh jogetnya, ikut kerasnya lagu tapi dihaluskan (kalau ikut tiap kick, anggukannya loncat)
    groove_intensity: f32,
    wink_t: f32,
    wink_side: f32,
    notes: Vec<Note>,
    note_cd: f32,

    // Musik & partikel
    ear: MusicEar,
    tears: Vec<Tear>,
    next_tear: f32,
    zs: Vec<Zz>,
    next_z: f32,

    frame: CatFrame,

    /// Posisi & skala terakhir waktu digambar (buat hitung arah mouse)
    anchor: Cell<(f32, f32, f32)>,
}

impl Default for CatBrain {
    fn default() -> Self {
        Self::new()
    }
}

impl CatBrain {
    pub fn new() -> Self {
        Self::with_rng(fastrand::Rng::new())
    }

    /// Versi dengan seed tetap, dipakai buat render verifikasi
    pub fn with_seed(seed: u64) -> Self {
        Self::with_rng(fastrand::Rng::with_seed(seed))
    }

    fn with_rng(mut rng: fastrand::Rng) -> Self {
        let playful = 0.85 + rng.f32() * 0.3;
        let sleepyhead = 0.85 + rng.f32() * 0.3;
        let drift_phase = [rng.f32() * TAU, rng.f32() * TAU, rng.f32() * TAU];
        let mut pose = [Spring::at(0.0); N];
        for (i, p) in pose.iter_mut().enumerate() {
            *p = Spring::at(NEUTRAL[i]);
        }
        let next_blink = 1.0 + rng.f32() * 2.0;
        let next_idle_act = 6.0 + rng.f32() * 6.0;
        let habit = [Act::Groom, Act::Play, Act::Sniff, Act::LookAround, Act::Blep][rng.usize(..5)];
        let mut groove_taste = [1.0f32; 5];
        for v in groove_taste.iter_mut() {
            *v = 0.6 + rng.f32() * 0.8;
        }
        Self {
            rng,
            t: 0.0,
            playful,
            sleepyhead,
            drift_phase,
            level: [0.0; 5],
            impulse: [0.0; 5],
            hold: [0.0; 5],
            tilt_sign: 1.0,
            asym_sign: 1.0,
            pose,
            gaze_x: Spring::at(0.0),
            gaze_y: Spring::at(0.0),
            attention: 0.0,
            wander_at: 0.0,
            wander: (0.0, 0.0),
            micro_at: 0.0,
            micro: (0.0, 0.0),
            last_gaze_target: (0.0, 0.0),
            next_blink,
            blink_t: -1.0,
            blink_dur: 0.24,
            blink_again: false,
            asleep: false,
            sleep_amt: Spring::at(0.0),
            fell_asleep_at: -100.0,
            breath_phase: 0.0,
            posture_at: 4.0,
            posture: (0.0, 0.0),
            act: Act::None,
            act_t: 0.0,
            act_sign: 1.0,
            act_amp: 1.0,
            last_act: Act::None,
            next_idle_act,
            queued: None,
            recent_acts: [Act::None; 4],
            habit,
            last_snack: -1000.0,
            nap_until: 0.0,
            doze_after: 0.0,
            prev_cursor: (0.0, 0.0),
            cursor_speed: 0.0,
            quiet_for: 0.0,
            burst_for: 0.0,
            surprise_cd: 0.0,
            prev_celebration: 0.0,
            prev_collapsed: true,
            open_for: 0.0,
            prev_idle: 0.0,
            sad_music_for: 0.0,
            groove_style: Groove::Bob,
            groove_prev: Groove::Bob,
            groove_blend: 1.0,
            groove_switch_beat: 0,
            groove_recent: [Groove::Bob; 2],
            groove_taste,
            groove_drop: false,
            prev_surge: 0.0,
            hit_follow: Spring::at(0.0),
            groove_intensity: 0.3,
            wink_t: -1.0,
            wink_side: 1.0,
            notes: Vec::with_capacity(4),
            note_cd: 0.0,
            ear: MusicEar::new(),
            tears: Vec::with_capacity(4),
            next_tear: 3.0,
            zs: Vec::with_capacity(4),
            next_z: 0.0,
            frame: CatFrame {
                open: 1.0,
                wide: 1.0,
                sx: 1.0,
                sy: 1.0,
                glow: 1.0,
                rim: 1.0,
                smile: 0.25,
                ..Default::default()
            },
            anchor: Cell::new((0.0, 0.0, 1.0)),
        }
    }

    /// Khusus render verifikasi: bikin si kucing hampir selalu milih satu gaya joget
    /// ("bob", "sway", "dance", "drums", "headbang")
    pub fn prefer_groove(&mut self, name: &str) {
        let Some(i) = ["bob", "sway", "dance", "drums", "headbang"].iter().position(|n| *n == name) else {
            return;
        };
        self.groove_taste = [0.001; 5];
        self.groove_taste[i] = 1000.0;
    }

    /// Kecerahan garis tepi bawah notch, ikut suasana hati si kucing
    pub fn rim_intensity(&self) -> f32 {
        self.frame.rim
    }

    /// Paksa satu emosi sebentar (tombol "Coba ekspresi" di Settings)
    pub fn poke(&mut self, e: Emotion) {
        let i = e.idx();
        if self.asleep && e != Emotion::Sleepy {
            self.asleep = false;
        }
        for (j, imp) in self.impulse.iter_mut().enumerate() {
            if j != i {
                *imp *= 0.2;
            }
            self.hold[j] = 0.0;
        }
        self.impulse[i] = 1.0;
        self.hold[i] = 2.6;
        let act = match e {
            Emotion::Happy => Act::Hop,
            Emotion::Curious => Act::HeadTilt,
            Emotion::Sad => Act::Sigh,
            Emotion::Sleepy => Act::Yawn,
            Emotion::Surprised => Act::Startle,
        };
        self.start_act(act, 1.0);
    }

    fn start_act(&mut self, act: Act, amp: f32) {
        self.act = act;
        self.act_t = 0.0;
        self.act_amp = amp;
        self.act_sign = if self.rng.bool() { 1.0 } else { -1.0 };
        if act == Act::HeadTilt {
            self.tilt_sign = self.act_sign;
        }
        if act != Act::None {
            self.last_act = act;
            self.recent_acts.rotate_right(1);
            self.recent_acts[0] = act;
        }
    }

    fn start_blink(&mut self, slow: bool, double: bool) {
        if self.blink_t >= 0.0 {
            return;
        }
        let sleepy = self.level[Emotion::Sleepy.idx()];
        self.blink_t = 0.0;
        self.blink_dur = if slow { 0.95 } else { 0.22 * (1.0 + sleepy * 1.2) + self.rng.f32() * 0.05 };
        self.blink_again = double;
    }

    fn rand_range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.rng.f32()
    }

    // -----------------------------------------------------------------------
    // Langkah utama
    // -----------------------------------------------------------------------

    pub fn step(&mut self, inp: &CatInputs) -> CatActivity {
        if !inp.dt.is_finite() || inp.dt <= 0.0 {
            return CatActivity::Calm;
        }
        let dt = inp.dt.clamp(0.0, 0.05);
        self.t += dt;
        let t = self.t;

        // --- Telinga musik -------------------------------------------------
        let beat = self.ear.update(dt, inp.playing, inp.audio_peak, inp.title, inp.artist);
        // Semua reaksi musik pakai `hearing` (ada suara beneran), bukan cuma status play
        let hearing = self.ear.hearing;
        let m = if hearing { self.ear.moods() } else { [0.0; 4] };
        let groove = self.ear.groove;
        let listening_new = hearing && self.ear.listening < 3.0;

        // --- Sensor mouse --------------------------------------------------
        let (cx, cy) = inp.cursor;
        let (ax, ay, _) = self.anchor.get();
        let dxm = cx - self.prev_cursor.0;
        let dym = cy - self.prev_cursor.1;
        self.prev_cursor = (cx, cy);
        let inst_speed = (dxm * dxm + dym * dym).sqrt() / dt;
        self.cursor_speed += (inst_speed.min(9000.0) - self.cursor_speed) * (1.0 - (-dt * 18.0).exp());
        let speed = self.cursor_speed;
        let moving = inp.cursor_idle < 0.15;
        let dist = ((cx - ax).powi(2) + (cy - ay).powi(2)).sqrt();

        if speed < 120.0 {
            self.quiet_for += dt;
            self.burst_for = 0.0;
        } else {
            self.burst_for += dt;
            if self.burst_for > 0.35 {
                self.quiet_for = 0.0;
            }
        }
        self.surprise_cd = (self.surprise_cd - dt).max(0.0);

        // Kaget: mouse tiba-tiba melesat di dekatnya setelah lama diam
        if inp.cursor_near && speed > 2400.0 && self.quiet_for > 0.6 && self.surprise_cd <= 0.0 && !self.asleep {
            self.impulse[Emotion::Surprised.idx()] = 0.9;
            self.start_act(Act::Startle, 1.0);
            self.surprise_cd = 5.0;
            self.quiet_for = 0.0;
        }

        // --- Kejadian ------------------------------------------------------
        if inp.celebration > 0.9 && self.prev_celebration < 0.5 {
            // Ada notifikasi / aksi berhasil: kaget sebentar lalu senang
            self.impulse[Emotion::Surprised.idx()] = 0.35;
            self.impulse[Emotion::Happy.idx()] = 1.0;
            self.queued = Some((t + 0.18, Act::Hop));
            self.asleep = false;
        }
        self.prev_celebration = inp.celebration;

        if !inp.collapsed {
            self.open_for += dt;
        }
        if inp.collapsed && !self.prev_collapsed && self.open_for > 1.0 {
            // Balik lagi ke notch: sapa pengguna
            self.impulse[Emotion::Happy.idx()] = self.impulse[Emotion::Happy.idx()].max(0.45);
            let r = self.rng.f32();
            if r < 0.35 && self.act == Act::None {
                self.start_act(Act::Meow, 0.8);
            } else if r < 0.7 {
                self.start_blink(true, false);
            } else if self.act == Act::None {
                self.start_act(Act::HeadTilt, 0.7);
            }
        }
        if inp.collapsed {
            self.open_for = 0.0;
        }
        self.prev_collapsed = inp.collapsed;

        // Pengguna balik setelah lama pergi (tapi kucingnya belum tidur)
        if self.prev_idle > 30.0 && inp.idle_secs < 0.5 && !self.asleep {
            self.impulse[Emotion::Happy.idx()] = self.impulse[Emotion::Happy.idx()].max(0.4);
            self.impulse[Emotion::Curious.idx()] = self.impulse[Emotion::Curious.idx()].max(0.3);
            self.attention = 1.0;
            // "Eh, kamu balik!"
            if self.act == Act::None && self.queued.is_none() {
                self.queued = Some((t + 0.35, Act::Meow));
            }
        }

        // --- Tidur ---------------------------------------------------------
        let sleep_after = 90.0 * self.sleepyhead;
        // AFK = notch tertutup, nggak ada lagu, pengguna lagi nggak nyentuh apa-apa
        let afk_ok = inp.collapsed && !hearing;
        if self.asleep && afk_ok && inp.idle_secs >= 1.0 && t >= self.nap_until {
            // Tidur siangnya cukup: bangun sendiri pelan-pelan, lanjut rutinitas
            self.asleep = false;
            self.impulse[Emotion::Sleepy.idx()] = 0.8;
            let next = if self.rng.f32() < 0.55 { Act::Stretch } else { Act::Yawn };
            self.queued = Some((t + self.rand_range(0.6, 1.4), next));
            self.next_idle_act = t + self.rand_range(5.0, 9.0);
            self.doze_after = t + self.rand_range(25.0, 60.0);
        } else if self.asleep && !afk_ok && inp.idle_secs >= 1.0 {
            // Kedengeran lagu / notch dibuka: melek pelan, nggak kaget
            self.asleep = false;
            self.impulse[Emotion::Sleepy.idx()] = 0.6;
            self.impulse[Emotion::Curious.idx()] = 0.4;
            self.doze_after = t + 30.0;
        } else if self.asleep && inp.idle_secs < 1.0 {
            // Bangun: kaget dikit, lalu meregang / menguap / geleng
            self.asleep = false;
            self.impulse[Emotion::Surprised.idx()] = 0.6;
            self.impulse[Emotion::Sleepy.idx()] = 0.7;
            self.start_act(Act::Startle, 0.7);
            let r = self.rng.f32();
            let next = if r < 0.4 {
                Act::Stretch
            } else if r < 0.7 {
                Act::Yawn
            } else {
                Act::Shake
            };
            self.queued = Some((t + 1.1, next));
            if t - self.fell_asleep_at < 25.0 {
                // Baru merem udah kebangun: masih ngantuk berat
                self.impulse[Emotion::Sleepy.idx()] = 0.9;
            }
        }
        self.prev_idle = inp.idle_secs;
        // Seberapa dalam AFK-nya: makin lama ditinggal, makin banyak tingkah iseng
        let afk = if afk_ok { smoothstep(20.0, 60.0, inp.idle_secs) } else { 0.0 };
        let sleep_hz = if self.asleep { 0.35 } else { 1.8 };
        self.sleep_amt.step(if self.asleep { 1.0 } else { 0.0 }, sleep_hz, 1.0, dt);
        let sleep = self.sleep_amt.x.clamp(0.0, 1.0);

        // --- Dorongan dasar dari lingkungan -------------------------------
        let mut base = [0.0f32; 5];
        let dp = self.drift_phase;
        let drift_a = 0.5 + 0.5 * (t * 0.031 + dp[0]).sin() * (t * 0.017 + dp[1]).cos();
        let drift_b = 0.5 + 0.5 * (t * 0.023 + dp[2]).sin();
        base[Emotion::Happy.idx()] = 0.04 + 0.12 * drift_a * self.playful;
        base[Emotion::Curious.idx()] = 0.03 + 0.1 * drift_b;

        base[Emotion::Sleepy.idx()] = smoothstep(25.0, sleep_after, inp.idle_secs) * 0.85;

        if inp.ai_thinking {
            base[Emotion::Curious.idx()] += 0.6;
        }

        if inp.cursor_near && moving {
            let prox = 1.0 - (dist / 220.0).clamp(0.0, 1.0);
            base[Emotion::Curious.idx()] += 0.55 * prox;
        }

        // Musik
        base[Emotion::Happy.idx()] += 0.85 * m[M_PARTY] + 0.7 * m[M_UPBEAT] + 0.3 * m[M_CHILL];
        base[Emotion::Sad.idx()] += 0.85 * m[M_SAD];
        base[Emotion::Sleepy.idx()] += 0.3 * m[M_CHILL];
        if listening_new {
            base[Emotion::Curious.idx()] += 0.5 * (1.0 - self.ear.confidence());
        }

        if self.asleep {
            for (i, b) in base.iter_mut().enumerate() {
                *b = if i == Emotion::Sleepy.idx() { 1.0 } else { *b * 0.2 };
            }
        }

        // --- Dorongan sesaat meluruh --------------------------------------
        let mut drive = [0.0f32; 5];
        for i in 0..5 {
            if self.hold[i] > 0.0 {
                self.hold[i] -= dt;
            } else {
                self.impulse[i] *= (-dt * std::f32::consts::LN_2 / IMPULSE_HALF_LIFE[i]).exp();
            }
            drive[i] = (base[i] + self.impulse[i]).clamp(0.0, 1.0);
        }
        // Kaget menekan emosi lain sesaat
        let s = drive[Emotion::Surprised.idx()];
        for (i, d) in drive.iter_mut().enumerate() {
            if i != Emotion::Surprised.idx() {
                *d *= 1.0 - 0.75 * s;
            }
        }
        // Emosi yang dipaksa dari Settings menang mutlak selama ditahan
        if let Some(h) = (0..5).find(|&i| self.hold[i] > 0.0) {
            for (i, d) in drive.iter_mut().enumerate() {
                if i != h {
                    *d *= 0.15;
                }
            }
        }
        let total: f32 = drive.iter().sum();
        if total > 1.0 {
            for d in drive.iter_mut() {
                *d /= total;
            }
        }
        for i in 0..5 {
            let rate = if drive[i] > self.level[i] { ATTACK[i] } else { RELEASE[i] };
            self.level[i] += (drive[i] - self.level[i]) * (1.0 - (-rate * dt).exp());
        }
        let lv = self.level;
        let happy = lv[Emotion::Happy.idx()];
        let curious = lv[Emotion::Curious.idx()];
        let sad = lv[Emotion::Sad.idx()];
        let sleepy = lv[Emotion::Sleepy.idx()];
        let surprised = lv[Emotion::Surprised.idx()];

        // --- Postur: geser badan pelan-pelan sesekali ----------------------
        if t >= self.posture_at {
            self.posture_at = t + self.rand_range(7.0, 18.0);
            let px = self.rand_range(-0.8, 0.8);
            let pt = self.rand_range(-0.05, 0.05);
            self.posture = (px, pt);
        }

        // --- Pose target ---------------------------------------------------
        let mut target = NEUTRAL;
        for e in 0..5 {
            for i in 0..N {
                target[i] += lv[e] * EMOTION_POSE[e][i];
            }
        }
        target[TILT] += curious * 0.1 * self.tilt_sign + self.posture.1;
        target[ASYM] *= self.asym_sign;
        target[HEAD_X] += self.posture.0;

        // Rebahan santai kalau lagunya kalem
        let lie = m[M_CHILL] * self.ear.confidence();
        target[SY] -= 0.05 * lie;
        target[SX] += 0.05 * lie;
        target[HEAD_Y] += 1.2 * lie;
        target[HAPPY] += 0.25 * lie;

        // Tidur: kepala rebah, senyum tipis, cahaya redup
        target[HEAD_Y] += 2.0 * sleep;
        target[SMILE] += (0.1 - target[SMILE]) * sleep;
        target[GLOW] -= 0.45 * sleep;
        target[SY] -= 0.03 * sleep;
        target[SX] += 0.03 * sleep;
        target[TILT] += 0.05 * self.tilt_sign * sleep;
        target[HAPPY] *= 1.0 - sleep;

        let urgency = 1.0 + 1.2 * surprised;
        for i in 0..N {
            let (hz, z) = POSE_SPRING[i];
            self.pose[i].step(target[i], hz * urgency, z, dt);
        }

        // --- Aksi ----------------------------------------------------------
        if self.act != Act::None {
            self.act_t += dt;
            if self.act_t >= self.act.duration() * if self.act == Act::Hop { self.act_amp.max(0.6) } else { 1.0 } {
                self.act = Act::None;
            }
        }
        if self.act == Act::None {
            if let Some((when, a)) = self.queued {
                if t >= when {
                    self.queued = None;
                    self.start_act(a, 1.0);
                }
            }
        }

        // Aksi santai waktu nganggur, dipilih sesuai suasana hati
        let busy_cursor = inp.cursor_near && moving;
        if self.act == Act::None && self.queued.is_none() && t >= self.next_idle_act && !busy_cursor {
            // Kesempatan tidur siang: makin lama AFK, makin gampang ketiduran
            let doze_chance = if afk_ok && !self.asleep && inp.idle_secs > sleep_after && t >= self.doze_after {
                0.2 + 0.3 * smoothstep(sleep_after, sleep_after * 4.0, inp.idle_secs)
            } else {
                0.0
            };
            let a = if self.asleep {
                Act::Dream
            } else if self.rng.f32() < doze_chance {
                self.asleep = true;
                self.fell_asleep_at = t;
                let nap = self.rand_range(45.0, 160.0);
                self.nap_until = t + nap;
                self.next_z = t + 2.5;
                Act::Yawn
            } else {
                self.pick_idle_act(&lv, &m, hearing, afk)
            };
            if a == Act::FishSnack {
                self.last_snack = t;
            }
            self.start_act(a, 1.0);
            // Jeda antar tingkah diacak; waktu AFK lebih santai biar hemat baterai
            let gap = if self.asleep {
                self.rand_range(6.0, 14.0)
            } else {
                self.rand_range(5.5, 14.0) * (1.0 + 0.5 * afk) / self.playful
            };
            self.next_idle_act = t + gap;
        }

        // Musik: lompat kecil di ketukan pertama tiap birama, atau saat beat "drop"
        if beat && self.act == Act::None && !self.asleep {
            let downbeat = self.ear.beats.is_multiple_of(4);
            if downbeat && m[M_UPBEAT] > 0.45 && self.rng.f32() < 0.5 {
                self.start_act(Act::Hop, 0.55);
            } else if m[M_PARTY] > 0.45 && self.ear.surge > 0.5 && self.rng.f32() < 0.6 {
                self.start_act(Act::Hop, 0.8);
                self.impulse[Emotion::Happy.idx()] = 1.0;
            }
        }
        self.update_groove(dt, beat, &m);

        let p = if self.act == Act::None {
            0.0
        } else {
            (self.act_t / (self.act.duration() * if self.act == Act::Hop { self.act_amp.max(0.6) } else { 1.0 }))
                .clamp(0.0, 1.0)
        };
        let fx = self.act_fx(p);

        // Emosi ikut aksinya: habis makan ikan senang, bersin bikin kaget dikit
        let prev_p = if self.act == Act::None { 0.0 } else { ((self.act_t - dt) / self.act.duration()).clamp(0.0, 1.0) };
        let crossed = |at: f32| prev_p < at && p >= at;
        match self.act {
            Act::FishSnack if crossed(0.58) => {
                self.impulse[Emotion::Happy.idx()] = 0.9;
            }
            Act::Play if crossed(0.72) => {
                self.impulse[Emotion::Happy.idx()] = self.impulse[Emotion::Happy.idx()].max(0.5);
            }
            Act::Sneeze if crossed(0.5) => {
                self.impulse[Emotion::Surprised.idx()] = 0.3;
            }
            Act::Groom if crossed(0.2) => {
                self.impulse[Emotion::Happy.idx()] = self.impulse[Emotion::Happy.idx()].max(0.35);
            }
            _ => {}
        }

        // Kedip ekstra saat celingukan pindah arah
        if self.act == Act::LookAround {
            let prev_p = ((self.act_t - dt) / self.act.duration()).clamp(0.0, 1.0);
            if prev_p < 0.45 && p >= 0.45 && self.rng.f32() < 0.6 {
                self.start_blink(false, false);
            }
        }

        // --- Tatapan -------------------------------------------------------
        if moving && dist < 700.0 {
            self.attention = (self.attention + dt * 3.0).min(1.0);
        } else {
            let fade = if inp.cursor_idle > 1.5 { 0.45 } else { 0.0 };
            self.attention = (self.attention - dt * fade).max(0.0);
        }
        if t >= self.wander_at {
            self.wander_at = t + self.rand_range(1.5, 5.0);
            let wx = self.rand_range(-0.6, 0.6);
            let wy = self.rand_range(-0.35, 0.35);
            self.wander = (wx, wy);
        }
        if t >= self.micro_at {
            self.micro_at = t + self.rand_range(0.4, 1.6);
            let mx = self.rand_range(-0.05, 0.05);
            let my = self.rand_range(-0.04, 0.04);
            self.micro = (mx, my);
        }
        let dx = cx - ax;
        let dy = cy - ay;
        let look = (dx / (dx.abs() + 120.0) * 1.15, dy / (dy.abs() + 70.0));
        let mut gx = self.wander.0 + (look.0 - self.wander.0) * self.attention;
        let mut gy = self.wander.1 + (look.1 - self.wander.1) * self.attention;
        if inp.ai_thinking {
            gx += (-0.5 - gx) * curious * 0.6;
            gy += (-0.6 - gy) * curious * 0.6;
        }
        gy += 0.5 * sad + 0.2 * sleepy;
        gx *= 1.0 - 0.5 * sleepy;
        // Joget: lirikan ikut ayunan setengah tempo
        let half_beat = ((self.ear.beats % 2) as f32 + self.ear.phase) * PI;
        gx += 0.3 * m[M_PARTY] * groove * half_beat.sin();
        if let Some(g) = fx.gaze {
            gx = g.0;
            gy = g.1;
        }
        gx += self.micro.0;
        gy += self.micro.1;
        gx = gx.clamp(-1.0, 1.0);
        gy = gy.clamp(-1.0, 1.0);

        // Lompatan pandangan besar kadang dibarengi kedip (kayak kucing beneran)
        let jump = (gx - self.last_gaze_target.0).abs() + (gy - self.last_gaze_target.1).abs();
        if jump > 0.6 && self.rng.f32() < 0.3 {
            self.start_blink(false, false);
        }
        self.last_gaze_target = (gx, gy);
        self.gaze_x.step(gx, 7.0 * (1.0 - 0.5 * sleepy), 0.78, dt);
        self.gaze_y.step(gy, 7.0 * (1.0 - 0.5 * sleepy), 0.78, dt);

        // --- Kedip ---------------------------------------------------------
        let blocking_act = matches!(self.act, Act::Yawn | Act::Stretch | Act::NodOff | Act::Groom | Act::Sneeze);
        if !self.asleep && !blocking_act && self.blink_t < 0.0 && t >= self.next_blink {
            let slow_chance = 0.08 + 0.25 * happy;
            let slow = self.rng.f32() < slow_chance;
            let double = !slow && self.rng.f32() < 0.18;
            self.start_blink(slow, double);
        }
        let mut blink = 0.0;
        if self.blink_t >= 0.0 {
            self.blink_t += dt;
            let u = self.blink_t / self.blink_dur;
            blink = if u < 0.35 {
                let k = u / 0.35;
                k * k
            } else if u < 0.45 {
                1.0
            } else if u < 1.0 {
                let k = (u - 0.45) / 0.55;
                1.0 - (1.0 - (1.0 - k).powi(3))
            } else {
                0.0
            };
            if u >= 1.0 {
                self.blink_t = -1.0;
                if self.blink_again {
                    self.blink_again = false;
                    self.next_blink = t + 0.1;
                } else {
                    let stare = 1.0 + 0.8 * (curious + surprised);
                    let base_gap = 3.8 * (0.45 + self.rng.f32() * 1.3);
                    self.next_blink = t + base_gap * stare * (1.0 - 0.4 * sleepy);
                }
            }
        }

        // --- Napas ---------------------------------------------------------
        let excited = (surprised + happy * 0.5 + m[M_PARTY]).min(1.0);
        let rate = if self.asleep { 0.21 } else { 0.3 + 0.25 * excited };
        self.breath_phase = (self.breath_phase + TAU * rate * dt) % TAU;
        let b = self.breath_phase.sin();
        let breath_amp = 0.35 + 0.4 * sleep;

        // --- Partikel ------------------------------------------------------
        self.tears.iter_mut().for_each(|tr| tr.age += dt);
        self.tears.retain(|tr| tr.age < TEAR_LIFE);
        self.zs.iter_mut().for_each(|z| z.age += dt);
        self.zs.retain(|z| z.age < Z_LIFE);

        if hearing && m[M_SAD] > 0.5 {
            self.sad_music_for += dt;
        } else {
            self.sad_music_for = 0.0;
        }
        if self.sad_music_for > 6.0 && t >= self.next_tear && self.tears.len() < 2 {
            let side = if self.rng.bool() { 1.0 } else { -1.0 };
            self.tears.push(Tear { side, age: 0.0 });
            self.next_tear = t + self.rand_range(4.0, 9.0);
            if self.act == Act::None && self.rng.f32() < 0.35 {
                self.start_act(Act::Sigh, 1.0);
            }
        }
        if sleep > 0.85 && t >= self.next_z && self.zs.len() < 3 {
            let drift = self.rand_range(-0.5, 0.5);
            let size = self.rand_range(0.8, 1.15);
            self.zs.push(Zz { age: 0.0, drift, size });
            self.next_z = t + self.rand_range(1.6, 2.6);
        }

        // --- Gabungkan jadi frame akhir -----------------------------------
        let pv = |i: usize| self.pose[i].x + fx.d[i];
        let mut f = CatFrame {
            open: pv(OPEN).max(0.2),
            wide: pv(WIDE).max(0.5),
            happy: pv(HAPPY).clamp(0.0, 1.0),
            slant: pv(SLANT).clamp(-1.0, 1.0),
            lid_heavy: pv(LID).clamp(0.0, 1.0),
            closure: 0.0,
            mouth: pv(MOUTH).clamp(0.0, 1.3),
            round: pv(ROUND).clamp(-1.0, 1.0),
            smile: pv(SMILE).clamp(-1.3, 1.3),
            head_x: pv(HEAD_X) + self.gaze_x.x * 1.6,
            head_y: pv(HEAD_Y) + b * breath_amp,
            tilt: pv(TILT),
            sx: pv(SX) - b * 0.006,
            sy: pv(SY) + b * (0.012 + 0.014 * sleep),
            glow: (pv(GLOW) + 0.04 * b).max(0.0),
            asym: pv(ASYM),
            gaze_x: self.gaze_x.x,
            gaze_y: self.gaze_y.x,
            yaw: 0.0,
            nose: fx.nose,
            rim: 1.0,
            wink: [0.0; 2],
            props: fx.props,
        };

        // Joget mengikuti ketukan. Gayanya gantian tiap beberapa birama dan dicampur mulus waktu ganti.
        let mut groove_lid = 0.0;
        if groove > 0.01 {
            // Besar gerakan ikut intensitas lagu saat ini (nggak kepengaruh volume master)
            let intensity = self.groove_intensity;
            let e = smoothstep(0.0, 1.0, self.groove_blend);
            let mut g = GrooveFx::default();
            g.add(&self.groove_fx(self.groove_style, &m), e);
            if self.groove_prev != self.groove_style && e < 1.0 {
                g.add(&self.groove_fx(self.groove_prev, &m), 1.0 - e);
            }
            let amp = groove * intensity;
            f.head_x += g.head_x * amp;
            f.head_y += g.head_y * amp;
            f.tilt += g.tilt * amp;
            f.sx += g.sx * amp;
            f.sy += g.sy * amp;
            // Ekspresi wajah ikut `groove` aja biar tetap kelihatan walau lagunya pelan
            f.mouth = f.mouth.max(g.mouth * groove).min(1.3);
            f.happy = f.happy.max(g.happy * groove).min(1.0);
            f.slant = (f.slant + g.slant * groove).clamp(-1.0, 1.0);
            f.smile = (f.smile + g.smile * groove).clamp(-1.3, 1.3);
            f.gaze_x = (f.gaze_x + g.gaze_x * groove).clamp(-1.0, 1.0);
            f.gaze_y = (f.gaze_y + g.gaze_y * groove).clamp(-1.0, 1.0);
            f.glow += (g.glow + 0.2 * self.ear.beat_pulse + 0.3 * self.ear.hit) * groove * intensity;
            f.props.drum = g.drum;
            f.props.drum_a = (g.drum_a * groove).min(1.0);
            groove_lid = (g.lid * groove).clamp(0.0, 0.9);
            if m[M_PARTY] > 0.3 {
                f.mouth = f.mouth.max(0.35 * self.ear.surge * m[M_PARTY]);
            }
        }
        // Kedip sebelah (iseng waktu joget)
        if self.wink_t >= 0.0 {
            let w = env(self.wink_t / 0.5, 0.0, 0.35, 1.0);
            f.wink[if self.wink_side < 0.0 { 0 } else { 1 }] = w;
        }

        f.closure = 1.0 - (1.0 - blink) * (1.0 - fx.lid.clamp(0.0, 1.0)) * (1.0 - sleep) * (1.0 - groove_lid);
        f.yaw = (f.head_x / 3.0).clamp(-1.0, 1.0);
        f.rim = (0.85 + 0.25 * happy + 0.3 * surprised - 0.2 * sad - 0.35 * sleep
            + 0.3 * self.ear.beat_pulse * groove
            + 0.03 * b)
            .clamp(0.3, 1.4);
        self.frame = f;

        // --- Butuh frame cepat atau cukup santai? -------------------------
        // Cuma minta frame cepat kalau ada gerakan yang benar-benar kelihatan.
        // Perubahan emosi pelan-pelan cukup digambar di mode santai (24 fps).
        let springs_moving = self.pose.iter().any(|s| s.v.abs() > 0.12)
            || self.gaze_x.v.abs() > 0.15
            || self.gaze_y.v.abs() > 0.15
            || self.sleep_amt.v.abs() > 0.03;
        if self.act != Act::None
            || self.blink_t >= 0.0
            || springs_moving
            || groove > 0.02
            || !self.tears.is_empty()
            || !self.notes.is_empty()
            || self.wink_t >= 0.0
        {
            CatActivity::Lively
        } else {
            CatActivity::Calm
        }
    }

    // -----------------------------------------------------------------------
    // Gaya joget
    // -----------------------------------------------------------------------

    /// Atur gaya joget, not balok, dan reaksi spontan. Dipanggil tiap frame.
    fn update_groove(&mut self, dt: f32, beat: bool, m: &[f32; 4]) {
        self.groove_blend = (self.groove_blend + dt / 0.9).min(1.0);
        self.note_cd -= dt;
        self.notes.iter_mut().for_each(|n| n.age += dt);
        self.notes.retain(|n| n.age < NOTE_LIFE);
        if self.wink_t >= 0.0 {
            self.wink_t += dt;
            if self.wink_t > 0.5 {
                self.wink_t = -1.0;
            }
        }

        // "Drop": musik tiba-tiba nendang, boleh langsung ganti gaya yang lebih heboh
        let surge = self.ear.surge;
        if surge > 0.9 && self.prev_surge <= 0.9 && m[M_PARTY] + m[M_UPBEAT] > 0.5 {
            self.groove_drop = true;
        }
        self.prev_surge = surge;

        self.hit_follow.step(self.ear.hit, 14.0, 0.9, dt);
        let intensity = 0.3 + 0.7 * smoothstep(0.02, 0.55, self.ear.level);
        self.groove_intensity += (intensity - self.groove_intensity) * (1.0 - (-dt * 2.5).exp());

        if !self.ear.hearing {
            // Lagu berikutnya langsung boleh milih gaya baru di birama pertamanya
            self.groove_switch_beat = 0;
            self.groove_drop = false;
            return;
        }

        let style = self.groove_style;
        if !beat {
            return;
        }

        let downbeat = self.ear.beats.is_multiple_of(4);
        let due = downbeat && self.ear.beats >= self.groove_switch_beat;
        if self.ear.confidence() > 0.3 && (due || self.groove_drop) && self.groove_blend >= 1.0 {
            let drop = std::mem::take(&mut self.groove_drop);
            let next = self.pick_groove(m, drop);
            if next != self.groove_style {
                self.groove_recent = [self.groove_style, self.groove_recent[0]];
                self.groove_prev = self.groove_style;
                self.groove_style = next;
                self.groove_blend = 0.0;
            }
            // Tahan 2-5 birama; lagu cepat birama-nya pendek, jadi ditahan sedikit lebih lama
            let bars = 2 + self.rng.u32(..4);
            let tempo_k = (self.ear.bpm / 110.0).clamp(0.75, 1.5);
            let bars = ((bars as f32 * tempo_k).round() as u32).max(2);
            self.groove_switch_beat = self.ear.beats.wrapping_add(bars * 4);
        }

        // Reaksi spontan kecil di awal birama
        if downbeat && self.act == Act::None {
            let r = self.rng.f32();
            match style {
                Groove::Bob | Groove::Dance if r < 0.08 && self.wink_t < 0.0 && self.blink_t < 0.0 => {
                    self.wink_t = 0.0;
                    self.wink_side = if self.rng.bool() { 1.0 } else { -1.0 };
                }
                Groove::Sway if r < 0.25 && m[M_CHILL] + m[M_SAD] > 0.35 => {
                    // Kedip pelan ala kucing yang lagi menikmati
                    self.start_blink(true, false);
                }
                Groove::Dance if r < 0.2 => self.spawn_note(),
                Groove::Drums if r < 0.12 => {
                    self.impulse[Emotion::Happy.idx()] = self.impulse[Emotion::Happy.idx()].max(0.5);
                }
                _ => {}
            }
        }
    }

    /// Pilih gaya joget berikutnya sesuai suasana lagu, selera sesi ini, dan yang barusan dipakai
    fn pick_groove(&mut self, m: &[f32; 4], drop: bool) -> Groove {
        let (sad, party, upbeat, chill) = (m[M_SAD], m[M_PARTY], m[M_UPBEAT], m[M_CHILL]);
        let loud = smoothstep(0.2, 0.55, self.ear.energy);
        // Beat-nya jelas? Joget heboh & drum cuma kalau ketukannya kebaca
        let steady = smoothstep(0.15, 0.4, self.ear.clarity);
        let not_sad = 1.0 - sad;
        let mut w = [0.0f32; 5];
        w[Groove::Bob.idx()] = 1.0 + upbeat + 0.5 * party;
        w[Groove::Sway.idx()] = 0.15 + 1.6 * chill + 1.5 * sad;
        w[Groove::Dance.idx()] = (0.2 + 1.8 * party + 1.2 * upbeat) * steady * not_sad;
        w[Groove::Drums.idx()] = (0.1 + 1.1 * party + 0.7 * upbeat) * steady * not_sad;
        w[Groove::Headbang.idx()] = 1.6 * party * loud * steady * not_sad;
        if drop {
            w[Groove::Dance.idx()] *= 2.5;
            w[Groove::Headbang.idx()] = w[Groove::Headbang.idx()].max(0.5 * steady) * 3.0;
            w[Groove::Sway.idx()] *= 0.2;
        }
        for g in GROOVES {
            let i = g.idx();
            w[i] *= self.groove_taste[i];
            if g == self.groove_style {
                w[i] *= 0.2;
            } else if self.groove_recent.contains(&g) {
                w[i] *= 0.55;
            }
        }
        let total: f32 = w.iter().sum();
        if total <= 1e-6 {
            return Groove::Bob;
        }
        let mut r = self.rng.f32() * total;
        for g in GROOVES {
            if r < w[g.idx()] {
                return g;
            }
            r -= w[g.idx()];
        }
        Groove::Bob
    }

    fn spawn_note(&mut self) {
        if self.notes.len() >= 3 || self.note_cd > 0.0 {
            return;
        }
        let side = if self.notes.last().is_some_and(|n| n.age < 0.8) {
            -self.notes.last().map(|n| n.side).unwrap_or(1.0)
        } else if self.rng.bool() {
            1.0
        } else {
            -1.0
        };
        let drift = self.rand_range(-0.5, 0.5);
        let double = self.rng.f32() < 0.35;
        self.notes.push(Note { age: 0.0, side, drift, double });
        self.note_cd = 0.45;
    }

    /// Gerakan satu gaya joget di posisi ketukan sekarang. Semua kurvanya nyambung di batas ketukan.
    fn groove_fx(&self, style: Groove, m: &[f32; 4]) -> GrooveFx {
        let ear = &self.ear;
        let ph = ear.phase;
        let beats = ear.beats;
        // Posisi dalam satu birama (0..1) dan ayunan dua ketukan
        let bar = ((beats % 4) as f32 + ph) / 4.0;
        let half = ((beats % 2) as f32 + ph) * PI;
        let (sad, party, upbeat, chill) = (m[M_SAD], m[M_PARTY], m[M_UPBEAT], m[M_CHILL]);
        let mut g = GrooveFx::default();
        match style {
            Groove::Bob => {
                let nod = (0.5 + 0.5 * (TAU * (ph - 0.06)).cos()).powf(2.4);
                let a = (0.9 + 1.2 * party + 0.9 * upbeat - 0.4 * chill - 0.6 * sad).max(0.3);
                g.head_y = a * 1.6 * nod + 1.1 * self.hit_follow.x;
                g.sy = -0.035 * a * nod;
                g.sx = 0.025 * a * nod;
                g.tilt = (0.11 * party + 0.05 * upbeat) * half.sin() + 0.05 * chill * (bar * TAU).sin();
                g.head_x = 1.8 * party * half.sin();
                g.smile = 0.2;
            }
            Groove::Sway => {
                let sw = (bar * TAU).sin();
                g.tilt = 0.13 * sw;
                g.head_x = 1.5 * sw;
                // Kepala agak turun waktu di ujung ayunan, kayak bandul
                g.head_y = 0.6 * sw * sw;
                g.lid = 0.45 + 0.2 * sad;
                g.happy = 0.45 * chill;
                g.slant = 0.4 * sad;
                g.gaze_x = 0.25 * sw;
                g.smile = 0.15;
            }
            Groove::Dance => {
                // Mantul kecil tiap ketukan sambil geser kiri-kanan tiap dua ketukan
                let up = 4.0 * ph * (1.0 - ph);
                let land = beat_hit(ph, 0.1, 0.2);
                let a = 0.7 + 0.6 * party + 0.4 * upbeat;
                let sw = half.sin();
                g.head_y = (-1.5 * up + 0.6 * land) * a;
                g.sy = (-0.06 * land + 0.03 * up) * a;
                g.sx = (0.05 * land - 0.02 * up) * a;
                g.head_x = 2.2 * sw * a;
                g.tilt = 0.14 * sw * a;
                g.happy = 0.85;
                g.smile = 0.5;
                g.mouth = 0.18 * land * (party + upbeat).min(1.0);
                g.gaze_x = 0.35 * sw;
            }
            Groove::Drums => {
                // Stik kiri mukul di ketukan genap, kanan di ganjil, dua-duanya di awal birama.
                // Stik mulai ngayun turun di akhir ketukan sebelumnya, jadi pukulannya pas di ketukan.
                let down = smoothstep(0.8, 1.0, ph);
                let up = 1.0 - smoothstep(0.0, 0.3, ph);
                let even = beats.is_multiple_of(2);
                let (mut l, mut r) = if even { (up, down) } else { (down, up) };
                if beats.is_multiple_of(4) {
                    l = l.max(up);
                    r = r.max(up);
                }
                if beats % 4 == 3 {
                    l = l.max(down);
                    r = r.max(down);
                }
                let hit = beat_hit(ph, 0.12, 0.3);
                g.drum = [l, r];
                g.drum_a = 1.0;
                g.head_y = 0.9 * hit;
                g.tilt = 0.07 * (r - l);
                g.head_x = 0.9 * (r - l);
                g.lid = 0.25;
                g.gaze_y = 0.35;
                g.smile = 0.35;
                g.mouth = 0.12 * hit * party;
            }
            Groove::Headbang => {
                let k = beat_hit(ph, 0.22, 0.45);
                let a = 0.8 + 0.5 * party;
                // Miringnya pindah pelan tiap dua birama, nggak loncat
                let lean = (((beats % 8) as f32 + ph) / 8.0 * TAU).sin();
                g.head_y = (2.6 * k - 0.9) * a;
                g.sy = -0.05 * k * a;
                g.sx = 0.03 * k * a;
                g.tilt = 0.07 * lean;
                g.head_x = 0.8 * lean;
                g.lid = 0.8;
                g.mouth = 0.25 + 0.35 * self.hit_follow.x.clamp(0.0, 1.0);
                g.smile = 0.3;
                g.glow = 0.2 * k;
            }
        }
        g
    }

    fn pick_idle_act(&mut self, lv: &[f32; 5], m: &[f32; 4], playing: bool, afk: f32) -> Act {
        let happy = lv[Emotion::Happy.idx()];
        let curious = lv[Emotion::Curious.idx()];
        let sad = lv[Emotion::Sad.idx()];
        let sleepy = lv[Emotion::Sleepy.idx()];
        let mut pool: Vec<(Act, f32)> = if playing {
            vec![
                (Act::HeadTilt, 1.0 + m[M_CHILL]),
                (Act::Hop, 2.0 * (m[M_PARTY] + m[M_UPBEAT])),
                (Act::Sigh, 3.0 * m[M_SAD]),
                (Act::Yawn, 1.2 * m[M_CHILL]),
                (Act::Stretch, 1.0 * m[M_CHILL]),
                (Act::LookAround, 0.5),
                (Act::Groom, 0.4 * m[M_CHILL]),
            ]
        } else {
            vec![
                (Act::LookAround, 2.6 + 1.5 * curious),
                (Act::HeadTilt, 1.8 + 2.5 * curious),
                (Act::Sniff, 1.6 + 1.5 * curious),
                (Act::Stretch, 0.8 + 1.0 * sleepy),
                (Act::Yawn, 0.5 + 3.0 * sleepy),
                (Act::NodOff, 3.5 * smoothstep(0.45, 0.8, sleepy)),
                (Act::Hop, 1.4 * smoothstep(0.5, 0.8, happy)),
                (Act::Sigh, 3.0 * sad),
                (Act::Groom, 1.0 + 0.8 * happy + 1.0 * afk),
                (Act::Play, (0.5 + 1.5 * curious + 1.0 * happy + 0.6 * afk) * (1.0 - sleepy) * (1.0 - sad)),
                (Act::Bored, 1.6 * afk * (1.0 - happy)),
                (Act::Blep, 0.35 + 0.4 * afk),
                (Act::Sneeze, 0.3),
                (Act::Meow, 0.5 + 1.2 * happy + 0.6 * curious),
                // Ikan cuma kalau lagi ditinggal, dan nggak tiap saat (minimal 2,5 menit sekali)
                (Act::FishSnack, if self.t - self.last_snack > 150.0 { 2.2 * afk } else { 0.0 }),
            ]
        };
        // Jangan ngulang aksi yang barusan, kebiasaan favorit sedikit lebih sering
        for (a, w) in pool.iter_mut() {
            if *a == self.last_act {
                *w *= 0.1;
            } else if self.recent_acts.contains(a) {
                *w *= 0.45;
            }
            if *a == self.habit {
                *w *= 1.5;
            }
        }
        let total: f32 = pool.iter().map(|(_, w)| *w).sum();
        let mut r = self.rng.f32() * total;
        for (a, w) in pool.iter() {
            if r < *w {
                return *a;
            }
            r -= *w;
        }
        Act::LookAround
    }

    /// Kurva tiap aksi. Semua mulai dan berakhir di nol, jadi nggak ada lonjakan pose.
    fn act_fx(&self, p: f32) -> ActFx {
        let mut fx = ActFx {
            d: [0.0; N],
            lid: 0.0,
            gaze: None,
            nose: 0.0,
            props: Props::default(),
        };
        let sgn = self.act_sign;
        let amp = self.act_amp;
        match self.act {
            Act::None => {}
            Act::Yawn => {
                // Kayak kucing beneran: tarik napas dengan mulut kebuka dikit, lalu nganga
                // selebar-lebarnya (taring & lidah keliatan, rahang gemetar dikit), terus
                // mingkem cepat dan jilat bibir.
                let pre = env(p, 0.04, 0.16, 0.3);
                let o = smoothstep(0.18, 0.46, p) * (1.0 - smoothstep(0.74, 0.86, p));
                let quiver = 0.04 * (p * TAU * 9.0).sin() * window(p, 0.42, 0.48, 0.66, 0.74);
                fx.lid = (0.3 * pre + 0.95 * o).min(1.0);
                fx.d[MOUTH] = 0.22 * pre * (1.0 - o) + 1.25 * o + quiver;
                // Awalnya melebar, makin nganga makin tinggi
                fx.d[ROUND] = -0.4 * pre * (1.0 - o) + 0.35 * o;
                fx.d[HEAD_Y] = -1.6 * o;
                fx.d[TILT] = 0.08 * sgn * o;
                fx.d[SY] = 0.08 * o;
                fx.d[SX] = -0.03 * o;
                fx.d[HAPPY] = 0.5 * o;
                fx.d[SMILE] = -0.3 * o;
                fx.props.tongue = 0.32 * bump(p, 0.92, 0.035);
            }
            Act::Stretch => {
                let w1 = env(p, 0.08, 0.3, 0.45);
                let w2 = env(p, 0.45, 0.6, 0.85);
                fx.d[SX] = 0.14 * w1 - 0.04 * w2;
                fx.d[SY] = -0.10 * w1 + 0.10 * w2;
                fx.d[HEAD_Y] = 1.5 * w1 - 1.2 * w2;
                fx.lid = 0.9 * (w1 + w2).min(1.0);
                fx.d[HAPPY] = 0.6 * (w1 + w2).min(1.0);
                fx.d[MOUTH] = 0.25 * w2;
                fx.d[TILT] = 0.06 * sgn * w1;
            }
            Act::LookAround => {
                let (gx, gy) = if p < 0.42 {
                    (sgn * 0.9, -0.1)
                } else if p < 0.82 {
                    (-sgn * 0.85, 0.05)
                } else {
                    (0.0, 0.0)
                };
                fx.gaze = Some((gx, gy));
                let h = hold(p, 0.1, 0.85);
                fx.d[OPEN] = 0.08 * h;
            }
            Act::HeadTilt => {
                let h = hold(p, 0.18, 0.75) * amp;
                fx.d[TILT] = 0.16 * sgn * h;
                fx.d[ASYM] = 0.08 * sgn * h;
                fx.d[OPEN] = 0.12 * h;
                fx.d[HEAD_X] = 1.0 * sgn * h;
            }
            Act::Shake => {
                let osc = (p * TAU * 4.5).sin() * (1.0 - p).powf(1.5);
                fx.d[HEAD_X] = 2.2 * osc;
                fx.d[TILT] = 0.1 * osc;
                fx.lid = 0.7 * env(p, 0.0, 0.1, 0.9);
                fx.d[SMILE] = -0.3 * hold(p, 0.1, 0.8);
            }
            Act::Hop => {
                let squash_in = env(p, 0.0, 0.08, 0.18);
                let squash_out = env(p, 0.8, 0.9, 1.0);
                let air = if (0.15..0.85).contains(&p) {
                    let q = (p - 0.15) / 0.7;
                    4.0 * q * (1.0 - q)
                } else {
                    0.0
                };
                let sq = squash_in + squash_out;
                fx.d[SY] = (-0.09 * sq + 0.05 * air) * amp;
                fx.d[SX] = (0.07 * sq - 0.03 * air) * amp;
                fx.d[HEAD_Y] = -3.2 * air * amp;
                let h = hold(p, 0.1, 0.85);
                fx.d[HAPPY] = 0.8 * h;
                fx.d[SMILE] = 0.5 * h;
                fx.d[GLOW] = 0.3 * h;
            }
            Act::Sigh => {
                fx.d[HEAD_Y] = 1.6 * env(p, 0.05, 0.45, 1.0);
                fx.lid = 0.75 * env(p, 0.15, 0.4, 0.8);
                let ex = env(p, 0.3, 0.55, 0.95);
                fx.d[SY] = -0.05 * ex;
                fx.d[SX] = 0.03 * ex;
                fx.d[SMILE] = -0.3 * hold(p, 0.2, 0.8);
            }
            Act::NodOff => {
                let d = if p < 0.72 {
                    smoothstep(0.0, 0.72, p)
                } else {
                    1.0 - smoothstep(0.72, 0.8, p)
                };
                fx.d[HEAD_Y] = 2.6 * d - 0.8 * env(p, 0.72, 0.77, 0.95);
                fx.d[TILT] = 0.1 * sgn * d;
                fx.lid = 0.92 * d;
                fx.d[OPEN] = 0.35 * env(p, 0.72, 0.78, 1.0);
            }
            Act::Sniff => {
                let h = hold(p, 0.15, 0.85);
                fx.nose = (p * TAU * 6.0).sin() * h;
                fx.d[HEAD_Y] = -0.5 * h;
                fx.d[SX] = 0.03 * h;
                fx.d[SY] = 0.03 * h;
                fx.d[MOUTH] = 0.05 * h;
                fx.gaze = Some((0.0, 0.3));
            }
            Act::Startle => {
                let e = env(p, 0.0, 0.08, 0.6) * amp;
                fx.d[HEAD_Y] = -1.8 * e;
                fx.d[OPEN] = 0.2 * env(p, 0.0, 0.06, 0.8) * amp;
                fx.d[WIDE] = 0.18 * e;
                fx.d[MOUTH] = 0.35 * e;
                fx.d[SY] = 0.08 * e;
            }
            Act::Dream => {
                let e = env(p, 0.0, 0.4, 1.0);
                fx.d[SMILE] = 0.35 * e;
                fx.d[TILT] = 0.03 * sgn * e;
                fx.nose = (p * TAU * 3.0).sin() * e * 0.6;
            }
            Act::FishSnack => {
                let pr = &mut fx.props;
                // 1) ikan turun pelan dari atas, goyang-goyang di talinya
                let down = smoothstep(0.03, 0.34, p);
                let dangle = hold(p, 0.05, 0.5);
                pr.fish_x = 0.6 * sgn + 1.2 * (p * TAU * 2.2).sin() * dangle;
                let snap = smoothstep(0.5, 0.56, p);
                pr.fish_y = lerp(lerp(-26.0, -4.5, down) + 0.6 * (p * TAU * 3.1).sin() * dangle, 4.0, snap);
                pr.fish_wiggle = 0.22 * (p * TAU * 5.0).sin() * dangle;
                pr.fish_bite = smoothstep(0.54, 0.61, p);
                pr.fish_a = smoothstep(0.0, 0.04, p) * (1.0 - smoothstep(0.58, 0.62, p));
                // tali ditarik balik ke atas setelah ikannya dicaplok
                let top = pr.fish_y - 9.0;
                pr.line_y = lerp(top, -30.0, smoothstep(0.57, 0.7, p));
                pr.line_a = smoothstep(0.0, 0.04, p) * (1.0 - smoothstep(0.64, 0.72, p));
                // 2) si kucing ngeliatin, ngendus, matanya membesar
                let watch = hold(p, 0.06, 0.52);
                fx.gaze = if p < 0.56 { Some((pr.fish_x * 0.06, (pr.fish_y / 9.0).clamp(-1.0, 0.4))) } else { None };
                fx.d[OPEN] = 0.16 * watch;
                fx.d[WIDE] = 0.08 * watch;
                fx.nose = (p * TAU * 7.0).sin() * window(p, 0.15, 0.22, 0.38, 0.44);
                fx.d[HEAD_X] = 0.5 * (p * TAU * 9.0).sin() * env(p, 0.4, 0.46, 0.5);
                // 3) hap! nyaplok
                let lunge = env(p, 0.48, 0.54, 0.64);
                fx.d[HEAD_Y] = -1.6 * lunge - 0.5 * watch;
                fx.d[SY] = 0.05 * lunge;
                let gulp = env(p, 0.47, 0.53, 0.58);
                // 4) ngunyah sambil merem senang, lalu jilat bibir
                let chew_on = window(p, 0.58, 0.62, 0.84, 0.88);
                let chew = (p * TAU * 11.0).sin().abs();
                fx.d[MOUTH] = 0.9 * gulp + (0.12 + 0.22 * chew) * chew_on;
                fx.d[HEAD_Y] += 0.35 * chew * chew_on;
                fx.d[SX] = 0.03 * chew * chew_on;
                fx.d[HAPPY] = 0.9 * window(p, 0.56, 0.64, 0.94, 1.0);
                fx.lid = 0.6 * chew_on;
                fx.d[SMILE] = 0.4 * window(p, 0.6, 0.66, 0.94, 1.0);
                pr.tongue = 0.55 * bump(p, 0.9, 0.04);
            }
            Act::Groom => {
                // Nunduk ke samping, merem, jilat 3x
                let h = hold(p, 0.12, 0.88);
                fx.d[TILT] = 0.13 * sgn * h;
                fx.d[HEAD_X] = 1.3 * sgn * h;
                fx.d[HEAD_Y] = 1.1 * h;
                fx.lid = 0.85 * h;
                fx.d[HAPPY] = 0.8 * h;
                let lick = ((p - 0.15) / 0.7 * 3.0 * PI).sin().max(0.0).powf(1.5) * h;
                fx.props.tongue = 0.9 * lick;
                fx.d[HEAD_Y] += 0.5 * lick;
                fx.d[SMILE] = 0.15 * h;
            }
            Act::Play => {
                let pr = &mut fx.props;
                // Kunang-kunang terbang masuk dari samping, berkelok-kelok
                let fly = 1.0 - smoothstep(0.0, 0.7, p);
                let escape = smoothstep(0.74, 0.95, p);
                pr.mote_x = sgn * (6.0 + 26.0 * fly) + 3.0 * (p * TAU * 2.3).sin() * (1.0 - escape);
                pr.mote_y = -5.0 + 3.5 * (p * TAU * 3.7).sin() * (1.0 - escape) - 24.0 * escape;
                pr.mote_a = smoothstep(0.0, 0.08, p) * (1.0 - smoothstep(0.85, 0.97, p));
                // Mata ngikutin, badan siap-siap (goyang pantat), lalu nerkam
                let focus = hold(p, 0.04, 0.8);
                fx.gaze = Some(((pr.mote_x / (pr.mote_x.abs() + 14.0)).clamp(-1.0, 1.0), (pr.mote_y / 8.0).clamp(-1.0, 1.0)));
                fx.d[OPEN] = 0.2 * focus;
                fx.d[WIDE] = 0.12 * focus;
                fx.d[HEAD_Y] = 0.6 * window(p, 0.25, 0.35, 0.62, 0.7);
                fx.d[HEAD_X] = 0.6 * (p * TAU * 14.0).sin() * env(p, 0.52, 0.6, 0.68) + 1.6 * sgn * env(p, 0.68, 0.74, 0.9);
                let pounce = env(p, 0.68, 0.74, 0.88);
                fx.d[HEAD_Y] += -2.4 * pounce;
                fx.d[SY] = 0.08 * pounce;
                fx.d[SX] = -0.04 * pounce;
                fx.d[MOUTH] = 0.3 * pounce;
                // Gagal nangkep: miring bingung, tapi tetep senang
                let after = env(p, 0.82, 0.9, 1.0);
                fx.d[TILT] = 0.12 * sgn * after;
                fx.d[SMILE] = 0.3 * after;
            }
            Act::Bored => {
                // Kelopak berat, lirik ke atas, muter mata pelan, "..." muncul
                let h = hold(p, 0.08, 0.9);
                fx.d[LID] = 0.55 * h;
                let roll = smoothstep(0.35, 0.65, p);
                fx.gaze = Some((lerp(-0.7 * sgn, 0.7 * sgn, roll) * h, -0.7 * h + 0.3 * bump(p, 0.5, 0.15)));
                fx.d[HEAD_Y] = 1.0 * h;
                fx.d[TILT] = 0.07 * sgn * h;
                fx.d[SX] = 0.03 * h;
                fx.d[SMILE] = -0.2 * h;
                fx.props.dots = smoothstep(0.2, 0.75, p) * (1.0 - smoothstep(0.88, 0.98, p));
                let sigh = env(p, 0.78, 0.86, 0.98);
                fx.d[SY] = -0.04 * sigh;
            }
            Act::Blep => {
                let h = hold(p, 0.12, 0.85);
                fx.props.tongue = 0.42 * h;
                fx.d[OPEN] = 0.06 * h;
                fx.d[TILT] = 0.05 * sgn * h;
                fx.gaze = Some((0.0, 0.05));
            }
            Act::Meow => {
                // "Mi-a-ow": buka lebar dulu, nganga di tengah, lalu membulat sambil nutup
                let open = env(p, 0.05, 0.38, 0.95) * amp;
                let ow = smoothstep(0.4, 0.75, p);
                fx.d[MOUTH] = 0.8 * open;
                fx.d[ROUND] = lerp(-0.8, 1.1, ow) * smoothstep(0.0, 0.15, p) * (1.0 - smoothstep(0.85, 1.0, p));
                fx.d[HEAD_Y] = -1.3 * open;
                fx.d[TILT] = 0.05 * sgn * open;
                fx.d[SY] = 0.04 * open;
                fx.d[HAPPY] = 0.35 * open;
                fx.d[OPEN] = 0.06 * open;
                fx.lid = 0.15 * open;
            }
            Act::Sneeze => {
                // Hidung gatal makin cepat, kepala mendongak, lalu hachi!
                let build = smoothstep(0.0, 0.45, p) * (1.0 - smoothstep(0.45, 0.5, p));
                fx.nose = (p * TAU * 10.0).sin() * build;
                fx.lid = 0.5 * build + env(p, 0.44, 0.5, 0.62);
                fx.d[HEAD_Y] = -1.2 * build + 2.0 * env(p, 0.45, 0.5, 0.7);
                fx.d[MOUTH] = 0.3 * build + 0.4 * env(p, 0.46, 0.5, 0.6);
                fx.d[SY] = -0.06 * env(p, 0.46, 0.5, 0.66);
                fx.d[SX] = 0.05 * env(p, 0.46, 0.5, 0.66);
                fx.d[HEAD_X] = 1.0 * (p * TAU * 6.0).sin() * env(p, 0.6, 0.7, 1.0);
            }
        }
        fx
    }
}

// ---------------------------------------------------------------------------
// Gambar
// ---------------------------------------------------------------------------

/// Gambar wajah kucing di `(cx, cy)` (titik tengah kedua mata) dengan skala `s`
#[allow(clippy::too_many_arguments)]
pub fn draw_cat(
    canvas: &mut Canvas,
    brain: &CatBrain,
    cx: f32,
    cy: f32,
    s: f32,
    color: [u8; 3],
    accent: [u8; 3],
    theme: &Theme,
) {
    brain.anchor.set((cx, cy, s));
    let f = brain.frame;

    // Warna: di tema terang, warna yang terlalu terang digelapkan biar tetap kelihatan
    let lum = 0.299 * color[0] as f32 + 0.587 * color[1] as f32 + 0.114 * color[2] as f32;
    let ink_rgb = if theme.is_dark || lum < 150.0 {
        color
    } else {
        mix_rgb(color, [34, 36, 58], 0.72)
    };
    let ink = rgba(ink_rgb[0], ink_rgb[1], ink_rgb[2], 255);
    let halo_rgb = mix_rgb(color, accent, 0.5);

    // Transformasi kepala: skala & miring berporos di dagu, lalu geser
    let pivot = 5.0 * s;
    let (st, ct) = f.tilt.sin_cos();
    let ox = cx + f.head_x * s;
    let oy = cy + f.head_y * s;
    let tf = move |lx: f32, ly: f32| -> (f32, f32) {
        let x = lx * f.sx;
        let y = (ly - pivot) * f.sy;
        (ox + x * ct - y * st, oy + pivot + x * st + y * ct)
    };

    let pr = f.props;
    // --- Kunang-kunang (mainan) ---
    if pr.mote_a > 0.01 {
        let (mx, my) = (cx + pr.mote_x * s, cy + pr.mote_y * s);
        let flick = 0.8 + 0.2 * (brain.t * 13.0).sin();
        let a = pr.mote_a * flick;
        canvas.fill_radial_glow(mx, my, 6.0 * s, rgba(255, 214, 110, (a * if theme.is_dark { 150.0 } else { 90.0 }) as u8));
        canvas.fill_circle(mx, my, 1.1 * s, rgba(255, 196, 60, (a * 255.0) as u8));
    }

    // --- Mata ---
    let openness = 1.0 - f.closure;
    let glow_a = quantize((0.42 * f.glow * (0.3 + 0.7 * openness)).clamp(0.0, 0.75), 16.0);
    let glow_alpha = if theme.is_dark { glow_a } else { glow_a * 0.45 };
    let glow_col = rgba(halo_rgb[0], halo_rgb[1], halo_rgb[2], (glow_alpha * 255.0) as u8);
    let sep = 16.5 * s;
    for side in [-1.0f32, 1.0] {
        let persp = 1.0 - 0.07 * f.yaw * side;
        let ex = side * sep * (1.0 - 0.06 * f.yaw * side) + f.yaw * 1.2 * s + f.gaze_x * 2.3 * s;
        let ey = f.gaze_y * 1.6 * s;
        let asym = 1.0 + f.asym * side;
        let rx = 3.9 * s * f.wide * persp;
        let ry = 5.4 * s * f.open * asym * persp;
        let (gx, gy) = tf(ex, ey);
        if glow_alpha > 0.01 {
            canvas.fill_radial_glow(gx, gy, 12.5 * s, glow_col);
        }
        let wink = f.wink[if side < 0.0 { 0 } else { 1 }];
        let mut pb = PathBuilder::new();
        eye_path(
            &mut pb,
            &tf,
            ex,
            ey,
            rx,
            ry,
            EyeShape {
                closure: 1.0 - (1.0 - f.closure) * (1.0 - wink),
                happy: f.happy.max(wink),
                slant: f.slant,
                heavy: f.lid_heavy,
                side,
                hw: 0.8 * s,
            },
        );
        if let Some(path) = pb.finish() {
            canvas.fill_path(&path, ink);
        }
    }

    // --- Air mata ---
    for tear in brain.tears.iter() {
        let k = tear.age / TEAR_LIFE;
        let a = (1.0 - smoothstep(0.6, 1.0, k)) * smoothstep(0.0, 0.08, k);
        let ex = tear.side * sep + f.gaze_x * 2.3 * s + tear.side * 1.6 * s;
        let ey = 4.6 * s + k * k * 9.0 * s;
        let (tx, ty) = tf(ex, ey);
        let col = rgba(150, 205, 255, (a * 230.0) as u8);
        if theme.is_dark {
            canvas.fill_radial_glow(tx, ty, 4.5 * s, rgba(120, 190, 255, (a * 90.0) as u8));
        }
        let r = 1.15 * s;
        let mut pb = PathBuilder::new();
        pb.move_to(tx, ty - r * 2.2);
        pb.quad_to(tx + r * 1.1, ty - r * 0.4, tx + r, ty + r * 0.2);
        pb.quad_to(tx, ty + r * 1.6, tx - r, ty + r * 0.2);
        pb.quad_to(tx - r * 1.1, ty - r * 0.4, tx, ty - r * 2.2);
        pb.close();
        if let Some(path) = pb.finish() {
            canvas.fill_path(&path, col);
        }
    }

    // --- Ikan pancingan dari atas notch ---
    if pr.line_a > 0.01 {
        let lx = cx + pr.fish_x * s;
        let col = rgba(ink_rgb[0], ink_rgb[1], ink_rgb[2], (pr.line_a * 140.0) as u8);
        canvas.draw_line(lx, cy - 40.0 * s, lx, cy + pr.line_y * s, 0.5 * s, col);
    }
    if pr.fish_a > 0.01 {
        let k = (1.0 - pr.fish_bite).max(0.0) * s * 1.45;
        let (ax, ay) = (cx + pr.fish_x * s, cy + (pr.fish_y - 9.0) * s);
        let (sw, cw) = pr.fish_wiggle.sin_cos();
        // Ikannya digantung di ekor, kepala menghadap ke bawah
        let fp = |x: f32, y: f32| (ax + (x * cw - y * sw) * k, ay + (x * sw + y * cw) * k);
        let a = (pr.fish_a * 255.0) as u8;
        let body = mix_rgb(accent, [255, 255, 255], if theme.is_dark { 0.35 } else { 0.0 });
        let mut pb = PathBuilder::new();
        let (x0, y0) = fp(0.0, 1.6);
        pb.move_to(x0, y0);
        let (c1x, c1y) = fp(2.9, 4.0);
        let (e1x, e1y) = fp(0.0, 9.6);
        pb.quad_to(c1x, c1y, e1x, e1y);
        let (c2x, c2y) = fp(-2.9, 4.0);
        pb.quad_to(c2x, c2y, x0, y0);
        pb.close();
        // ekor
        let (t0x, t0y) = fp(0.0, 2.2);
        pb.move_to(t0x, t0y);
        let (t1x, t1y) = fp(-2.0, 0.0);
        pb.line_to(t1x, t1y);
        let (t2x, t2y) = fp(2.0, 0.0);
        pb.line_to(t2x, t2y);
        pb.close();
        if let Some(path) = pb.finish() {
            canvas.fill_path(&path, rgba(body[0], body[1], body[2], a));
        }
        let (ex, ey) = fp(0.0, 7.4);
        canvas.fill_circle(ex - 0.7 * k, ey, 0.55 * k, rgba(20, 22, 34, a));
    }

    // --- Hidung & mulut ---
    let mx = f.gaze_x * 0.9 * s + f.yaw * 1.6 * s;
    let ny = 4.3 * s + f.gaze_y * 0.5 * s + f.nose * 0.45 * s;
    let nw = 1.8 * s * (1.0 + f.nose * 0.08);
    let j = ny + 1.35 * s;

    let mut nose = PathBuilder::new();
    {
        let mv = |pb: &mut PathBuilder, x: f32, y: f32| {
            let (a, b) = tf(x, y);
            pb.move_to(a, b);
        };
        mv(&mut nose, mx - nw * 0.85, ny - 1.2 * s);
    }
    quad_tf(&mut nose, &tf, (mx, ny - 1.55 * s), (mx + nw * 0.85, ny - 1.2 * s));
    quad_tf(&mut nose, &tf, (mx + nw * 1.15, ny - 1.0 * s), (mx + 0.35 * s, ny + 1.1 * s));
    quad_tf(&mut nose, &tf, (mx, ny + 1.45 * s), (mx - 0.35 * s, ny + 1.1 * s));
    quad_tf(&mut nose, &tf, (mx - nw * 1.15, ny - 1.0 * s), (mx - nw * 0.85, ny - 1.2 * s));
    nose.close();
    if let Some(path) = nose.finish() {
        canvas.fill_path(&path, ink);
    }

    // Lidah (jilat / melet), digambar sebelum garis mulut biar keselip di bawahnya
    if pr.tongue > 0.02 {
        let tg = pr.tongue;
        let (tx, ty) = tf(mx, j + (0.9 + 1.5 * tg) * s);
        canvas.fill_ellipse(tx, ty, 1.9 * s * f.sx, (0.8 + 1.5 * tg) * s * f.sy, rgba(255, 128, 160, 255));
        canvas.stroke_ellipse(tx, ty, 1.9 * s * f.sx, (0.8 + 1.5 * tg) * s * f.sy, 0.7 * s, ink);
    }

    // Mulut kucing: bibir atas "ω" nyambung ke hidung. Waktu kebuka, bibir atas tetap jadi
    // tepi atas, rahang bawah yang turun (bukan balon yang nempel di bawah).
    // `round` > 0 bikin mulut menyempit & meninggi ("o"), < 0 melebar & pendek (meringis / "i").
    let mo = f.mouth;
    let rd = f.round;
    let o = smoothstep(0.03, 0.55, mo);
    let rnd = rd.max(0.0) * o;
    let wid = (-rd).max(0.0) * o;
    let mw = 5.6 * s * (1.0 + 0.15 * f.smile.max(0.0)) * (1.0 - 0.5 * rnd + 0.15 * wid);
    let depth = (s * (2.0 + 1.5 * f.smile)).max(0.35 * s) * (1.0 - 0.35 * o - 0.3 * rnd);
    // Sudut mulut ikut turun dikit waktu rahang kebuka, apalagi kalau bentuknya "o"
    let corner = s * (0.5 - 1.1 * f.smile) + s * o * (0.4 + 0.8 * rnd);
    // Titik-titik bibir atas (kiri: side = -1): sudut, titik kendali lengkungan, tengah
    let lip = |side: f32| {
        (
            (mx + side * mw, j + corner),
            (mx + side * mw * 0.5, j + 2.0 * depth - corner * 0.5),
        )
    };
    // Titik pada lengkungan bibir dari sudut (t = 0) ke tengah (t = 1)
    let lip_at = |side: f32, t: f32| {
        let ((x0, y0), (x1, y1)) = lip(side);
        let u = 1.0 - t;
        (u * u * x0 + 2.0 * u * t * x1 + t * t * mx, u * u * y0 + 2.0 * u * t * y1 + t * t * j)
    };

    if mo > 0.03 {
        // Tinggi rahang: "o" lebih tinggi, meringis lebih pendek
        let jaw = (0.25 + 4.9 * mo) * s * (1.0 + 0.25 * rd.max(0.0) - 0.1 * wid);
        let (cl, _) = lip(-1.0);
        let yb = j + depth + jaw;
        // Rahang bawah: dari sudut kanan melengkung ke dagu lalu ke sudut kiri.
        // Bentuk "o" lebih menggembung di samping, meringis lebih datar kayak huruf D terbalik.
        let bulge = 1.0 + 0.12 * rnd - 0.05 * wid;
        let drop = 0.5 - 0.15 * wid;
        let chin = 0.55 + 0.1 * rnd + 0.2 * wid;
        let jaw_half = |side: f32| -> [(f32, f32); 4] {
            let (c, _) = lip(side);
            [c, (mx + side * mw * bulge, c.1 + (yb - c.1) * drop), (mx + side * mw * chin, yb), (mx, yb)]
        };
        let r = jaw_half(1.0);
        let l = jaw_half(-1.0);
        let cubic_tf = |pb: &mut PathBuilder, c1: (f32, f32), c2: (f32, f32), e: (f32, f32)| {
            let (a, b) = tf(c1.0, c1.1);
            let (c, d) = tf(c2.0, c2.1);
            let (x, y) = tf(e.0, e.1);
            pb.cubic_to(a, b, c, d, x, y);
        };

        // Rongga mulut: bibir atas kiri → tengah → kanan, lalu rahang balik ke kiri
        let mut cave = PathBuilder::new();
        {
            let (a, b) = tf(cl.0, cl.1);
            cave.move_to(a, b);
        }
        quad_tf(&mut cave, &tf, lip(-1.0).1, (mx, j));
        quad_tf(&mut cave, &tf, lip(1.0).1, lip(1.0).0);
        cubic_tf(&mut cave, r[1], r[2], r[3]);
        cubic_tf(&mut cave, l[2], l[1], l[0]);
        cave.close();
        if let Some(path) = cave.finish() {
            canvas.fill_path(&path, rgba(ink_rgb[0], ink_rgb[1], ink_rgb[2], (40.0 + 30.0 * o) as u8));
        }

        // Lidah: nempel di dasar mulut, tepinya ngikut lengkung rahang biar nggak keluar garis
        if mo > 0.22 {
            let ta = smoothstep(0.22, 0.6, mo) * (1.0 - 0.6 * wid);
            // Potong separuh bawah rahang (t = 0.45..1) pakai de Casteljau
            let split = |q: [(f32, f32); 4], t: f32| -> [(f32, f32); 4] {
                let m = |a: (f32, f32), b: (f32, f32)| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
                let (p01, p12, p23) = (m(q[0], q[1]), m(q[1], q[2]), m(q[2], q[3]));
                let (p012, p123) = (m(p01, p12), m(p12, p23));
                [m(p012, p123), p123, p23, q[3]]
            };
            let rs = split(r, 0.45);
            let ls = split(l, 0.45);
            let top = rs[0].1.min(ls[0].1) - jaw * 0.12;
            let mut tongue = PathBuilder::new();
            {
                let (a, b) = tf(ls[0].0, ls[0].1);
                tongue.move_to(a, b);
            }
            // Atas lidah: dua gundukan kecil dengan lekukan di tengah
            quad_tf(&mut tongue, &tf, (lerp(ls[0].0, mx, 0.45), top), (mx, top + jaw * 0.1));
            quad_tf(&mut tongue, &tf, (lerp(rs[0].0, mx, 0.45), top), rs[0]);
            cubic_tf(&mut tongue, rs[1], rs[2], rs[3]);
            cubic_tf(&mut tongue, ls[2], ls[1], ls[0]);
            tongue.close();
            if let Some(path) = tongue.finish() {
                canvas.fill_path(&path, rgba(255, 130, 162, (ta * 230.0) as u8));
            }
        }

        // Taring kecil di bibir atas dekat sudut, keliatan kalau nganga atau meringis
        let fang = smoothstep(0.45, 0.85, mo) * (1.0 - smoothstep(0.2, 0.7, rd));
        if fang > 0.02 {
            let len = (1.3 + 1.4 * mo) * s * fang;
            let fang_col = mix_rgb(ink_rgb, [255, 255, 255], 0.75);
            for side in [-1.0f32, 1.0] {
                let a = lip_at(side, 0.18);
                let b = lip_at(side, 0.42);
                let tip = (lerp(a.0, b.0, 0.4), lerp(a.1, b.1, 0.4) + len);
                let mut pb = PathBuilder::new();
                let (x, y) = tf(a.0, a.1);
                pb.move_to(x, y);
                let (x, y) = tf(tip.0, tip.1);
                pb.line_to(x, y);
                let (x, y) = tf(b.0, b.1);
                pb.line_to(x, y);
                pb.close();
                if let Some(path) = pb.finish() {
                    canvas.fill_path(&path, rgba(fang_col[0], fang_col[1], fang_col[2], (fang * 255.0) as u8));
                    canvas.stroke_path(&path, 0.45 * s, rgba(ink_rgb[0], ink_rgb[1], ink_rgb[2], (fang * 200.0) as u8));
                }
            }
        }

        // Garis rahang bawah
        let mut chin_line = PathBuilder::new();
        {
            let (a, b) = tf(r[0].0, r[0].1);
            chin_line.move_to(a, b);
        }
        cubic_tf(&mut chin_line, r[1], r[2], r[3]);
        cubic_tf(&mut chin_line, l[2], l[1], l[0]);
        if let Some(path) = chin_line.finish() {
            // Mulut yang baru kebuka dikit garis rahangnya tipis, biar nggak kelihatan nganga
            let k = smoothstep(0.03, 0.3, mo);
            canvas.stroke_path(&path, (0.6 + 0.55 * k) * s, rgba(ink_rgb[0], ink_rgb[1], ink_rgb[2], (120.0 + 135.0 * k) as u8));
        }
    }

    // Bibir atas "ω"
    let mut mouth = PathBuilder::new();
    for side in [-1.0f32, 1.0] {
        let (a, b) = tf(mx, j);
        mouth.move_to(a, b);
        let (end, ctrl) = lip(side);
        quad_tf(&mut mouth, &tf, ctrl, end);
    }
    if let Some(path) = mouth.finish() {
        canvas.stroke_path(&path, 1.25 * s, ink);
    }

    // --- "..." waktu bosan ---
    if pr.dots > 0.01 {
        for k in 0..3 {
            let a = smoothstep(k as f32 * 0.25, k as f32 * 0.25 + 0.3, pr.dots);
            if a > 0.01 {
                let dx = cx + (sep + 5.0 * s) + k as f32 * 2.6 * s;
                let dy = cy - 7.0 * s;
                canvas.fill_circle(dx, dy, 0.85 * s, rgba(ink_rgb[0], ink_rgb[1], ink_rgb[2], (a * 210.0) as u8));
            }
        }
    }

    // --- Zzz waktu tidur ---
    for z in brain.zs.iter() {
        let k = z.age / Z_LIFE;
        let a = smoothstep(0.0, 0.15, k) * (1.0 - smoothstep(0.6, 1.0, k));
        let zs = (2.2 + 1.6 * k) * s * z.size;
        let zx = cx + (sep + 4.0 * s) + (k * 6.0 + (k * 7.0 + z.drift * 3.0).sin() * 1.5) * s;
        let zy = cy - 3.0 * s - k * 9.0 * s;
        let col = rgba(ink_rgb[0], ink_rgb[1], ink_rgb[2], (a * 200.0) as u8);
        let mut pb = PathBuilder::new();
        pb.move_to(zx - zs * 0.5, zy - zs * 0.5);
        pb.line_to(zx + zs * 0.5, zy - zs * 0.5);
        pb.line_to(zx - zs * 0.5, zy + zs * 0.5);
        pb.line_to(zx + zs * 0.5, zy + zs * 0.5);
        if let Some(path) = pb.finish() {
            canvas.stroke_path(&path, 0.9 * s, col);
        }
    }

    // --- Stik drum bayangan ---
    if pr.drum_a > 0.02 {
        for (i, side) in [-1.0f32, 1.0].into_iter().enumerate() {
            let hit = pr.drum[i].clamp(0.0, 1.0);
            // Pangkal stik di luar mata (kayak dipegang kaki depan yang nggak kelihatan)
            let (px, py) = (cx + side * (sep + 9.0 * s), cy + 6.0 * s + f.head_y * 0.4 * s);
            // Terangkat: tegak di luar mata. Mukul: ujungnya turun ke bawah mata, nggak nutupin mata
            let raised = (side * 0.1, -0.99);
            let struck = (-side * 0.75, 0.66);
            let (dx, dy) = (lerp(raised.0, struck.0, hit), lerp(raised.1, struck.1, hit));
            let len = (dx * dx + dy * dy).sqrt().max(1e-3);
            let l = 7.0 * s;
            let (tx, ty) = (px + dx / len * l, py + dy / len * l);
            let a = pr.drum_a;
            let col = rgba(ink_rgb[0], ink_rgb[1], ink_rgb[2], (a * 215.0) as u8);
            canvas.draw_line(px, py, tx, ty, 1.1 * s, col);
            // Ujung stik pakai warna aksen biar kebaca sebagai stik, bukan kumis
            canvas.fill_circle(tx, ty, 1.25 * s, rgba(halo_rgb[0], halo_rgb[1], halo_rgb[2], (a * 255.0) as u8));
            // Percikan kecil tepat waktu mukul
            let spark = smoothstep(0.85, 1.0, hit) * a;
            if spark > 0.02 {
                let al = if theme.is_dark { 150.0 } else { 90.0 };
                canvas.fill_radial_glow(tx, ty, 4.5 * s, rgba(halo_rgb[0], halo_rgb[1], halo_rgb[2], (spark * al) as u8));
            }
        }
    }

    // --- Not balok melayang waktu joget ---
    for n in brain.notes.iter() {
        let k = n.age / NOTE_LIFE;
        let a = smoothstep(0.0, 0.12, k) * (1.0 - smoothstep(0.6, 1.0, k));
        if a < 0.01 {
            continue;
        }
        // Muncul di samping kepala, naik sambil melambai dan sedikit menjauh
        let nx = cx + n.side * (sep + 6.5 * s + k * 3.0 * s) + (k * 9.0 + n.drift * 4.0).sin() * 1.1 * s;
        let ny = cy + 2.0 * s - k * 12.0 * s;
        let sz = s * (0.85 + 0.25 * smoothstep(0.0, 0.3, k));
        let col = rgba(ink_rgb[0], ink_rgb[1], ink_rgb[2], (a * 225.0) as u8);
        if theme.is_dark {
            canvas.fill_radial_glow(nx, ny - 1.5 * sz, 5.0 * sz, rgba(halo_rgb[0], halo_rgb[1], halo_rgb[2], (a * 70.0) as u8));
        }
        let stem_h = 3.8 * sz;
        let heads: &[(f32, f32)] = if n.double { &[(0.0, 0.0), (2.7, -0.7)] } else { &[(0.0, 0.0)] };
        for &(hx, hy) in heads {
            let (x, y) = (nx + hx * sz, ny + hy * sz);
            canvas.fill_ellipse(x, y, 1.15 * sz, 0.85 * sz, col);
            canvas.draw_line(x + 1.0 * sz, y, x + 1.0 * sz, y - stem_h, 0.6 * sz, col);
        }
        let top = ny - stem_h;
        if n.double {
            // Dua not disambung balok
            canvas.draw_line(nx + 1.0 * sz, top, nx + 3.7 * sz, top - 0.7 * sz, 0.9 * sz, col);
        } else {
            let mut pb = PathBuilder::new();
            pb.move_to(nx + 1.0 * sz, top);
            pb.quad_to(nx + 2.6 * sz, top + 0.9 * sz, nx + 2.2 * sz, top + 2.4 * sz);
            if let Some(path) = pb.finish() {
                canvas.stroke_path(&path, 0.6 * sz, col);
            }
        }
    }
}

struct EyeShape {
    closure: f32,
    happy: f32,
    slant: f32,
    heavy: f32,
    side: f32,
    /// Setengah tebal garis mata waktu merem
    hw: f32,
}

/// Bentuk mata: campuran oval terbuka, lengkung ^ (senang), dan garis merem.
/// Semuanya kurva Bezier dengan titik yang bergeser mulus, jadi transisinya nggak pernah patah.
fn eye_path(
    pb: &mut PathBuilder,
    tf: &dyn Fn(f32, f32) -> (f32, f32),
    ex: f32,
    ey: f32,
    rx: f32,
    ry: f32,
    sh: EyeShape,
) {
    let h = sh.happy;
    let c = sh.closure.clamp(0.0, 1.0);
    let heavy = sh.heavy * (1.0 - h);

    // Bentuk terbuka (dicampur dengan bentuk ^)
    let top_o = lerp(-ry, -ry * 0.92, h) + ry * 0.55 * heavy;
    let bot_o = lerp(ry, -ry * 0.28, h);
    let cor_o = lerp(0.0, ry * 0.42, h);
    // Bentuk merem: garis melengkung ke bawah (‿), atau ^ kalau lagi senang
    let mid_c = lerp(ry * 0.42, -ry * 0.28, h);
    let cor_c = lerp(ry * 0.1, ry * 0.42, h);

    let mut top = lerp(top_o, mid_c - sh.hw, c);
    let mut bot = lerp(bot_o, mid_c + sh.hw, c);
    let cor = lerp(cor_o, cor_c, c);
    if bot < top + sh.hw * 1.5 && h < 0.5 {
        let mid = (top + bot) * 0.5;
        top = mid - sh.hw * 0.75;
        bot = mid + sh.hw * 0.75;
    }

    // Kemiringan kelopak: sedih = ujung luar turun, kesal = ujung dalam turun
    let span = (bot - top).abs();
    let shear = sh.slant * 0.6 * span;
    let side = sh.side;
    let off = |u: f32| shear * 0.5 * u * side;
    let kt = 0.552 + 0.3 * heavy;
    let kb = 0.552;

    let p = |x: f32, y: f32| tf(ex + x, ey + y);
    let (lx, ly) = p(-rx, cor);
    pb.move_to(lx, ly);
    cubic(pb, p(-rx, cor + (top - cor) * kt + off(-1.0)), p(-rx * kt, top + off(-0.55)), p(0.0, top + off(0.0)));
    cubic(pb, p(rx * kt, top + off(0.55)), p(rx, cor + (top - cor) * kt + off(1.0)), p(rx, cor));
    cubic(pb, p(rx, cor + (bot - cor) * kb), p(rx * kb, bot), p(0.0, bot));
    cubic(pb, p(-rx * kb, bot), p(-rx, cor + (bot - cor) * kb), (lx, ly));
    pb.close();
}

fn cubic(pb: &mut PathBuilder, c1: (f32, f32), c2: (f32, f32), e: (f32, f32)) {
    pb.cubic_to(c1.0, c1.1, c2.0, c2.1, e.0, e.1);
}

fn quad_tf(pb: &mut PathBuilder, tf: &dyn Fn(f32, f32) -> (f32, f32), c: (f32, f32), e: (f32, f32)) {
    let (cx, cy) = tf(c.0, c.1);
    let (ex, ey) = tf(e.0, e.1);
    pb.quad_to(cx, cy, ex, ey);
}

// ---------------------------------------------------------------------------
// Utilitas kecil
// ---------------------------------------------------------------------------

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    if (b - a).abs() < 1e-6 {
        return if x >= b { 1.0 } else { 0.0 };
    }
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Naik halus dari a ke b, lalu turun halus dari b ke c
fn env(p: f32, a: f32, b: f32, c: f32) -> f32 {
    smoothstep(a, b, p) * (1.0 - smoothstep(b, c, p))
}

/// Naik di awal (sampai `a`), tahan, lalu turun mulai `b` sampai selesai
fn hold(p: f32, a: f32, b: f32) -> f32 {
    smoothstep(0.0, a, p) * (1.0 - smoothstep(b, 1.0, p))
}

/// Jendela di tengah aksi: naik dari `a0` ke `a1`, turun dari `b0` ke `b1`
fn window(p: f32, a0: f32, a1: f32, b0: f32, b1: f32) -> f32 {
    smoothstep(a0, a1, p) * (1.0 - smoothstep(b0, b1, p))
}

fn bump(p: f32, center: f32, width: f32) -> f32 {
    let d = (p - center) / width;
    (-d * d).exp()
}

fn quantize(v: f32, steps: f32) -> f32 {
    (v * steps).round() / steps
}

fn mix_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8;
    [m(a[0], b[0]), m(a[1], b[1]), m(a[2], b[2])]
}

/// Pilihan warna di Settings (urutannya sama dengan `Strings::cat_color_names`)
pub const CAT_COLORS: [[u8; 3]; 8] = [
    [255, 255, 255],
    [206, 190, 255],
    [255, 182, 214],
    [255, 196, 160],
    [255, 222, 120],
    [150, 240, 200],
    [140, 210, 255],
    [255, 120, 140],
];


#[cfg(test)]
mod ear_tests {
    use super::*;

    fn run(ear: &mut MusicEar, secs: f32, playing: bool, loud: f32) {
        let dt = 1.0 / 60.0;
        for n in 0..(secs / dt) as usize {
            // Kick 120 BPM
            let ph = (n as f32 * dt * 2.0).fract();
            let lvl = loud * (0.3 + 0.7 * (-ph * 8.0).exp());
            ear.update(dt, playing, lvl, "Lagu", "Artis");
        }
    }

    #[test]
    fn ada_suara_kucing_joget_lalu_idle_saat_sunyi() {
        let mut ear = MusicEar::new();
        run(&mut ear, 12.0, true, 0.8);
        assert!(ear.hearing && ear.groove > 0.3, "groove {}", ear.groove);
        // Status masih "play" tapi suaranya hilang (volume 0 / mute)
        run(&mut ear, 2.0, true, 0.0);
        assert!(!ear.hearing && ear.groove < 0.01, "groove {}", ear.groove);
    }

    #[test]
    fn volume_kecil_intensitas_kecil() {
        let mut keras = MusicEar::new();
        run(&mut keras, 6.0, true, 0.8);
        let mut pelan = MusicEar::new();
        run(&mut pelan, 6.0, true, 0.2);
        assert!(pelan.energy < keras.energy * 0.5, "{} {}", pelan.energy, keras.energy);
    }
}

#[cfg(test)]
mod habit_tests {
    use super::*;

    fn inputs(collapsed: bool) -> CatInputs<'static> {
        CatInputs {
            dt: 1.0 / 60.0,
            cursor: (0.0, 0.0),
            cursor_idle: 10.0,
            cursor_near: false,
            idle_secs: 0.2,
            collapsed,
            playing: false,
            audio_peak: 0.0,
            title: "",
            artist: "",
            ai_thinking: false,
            celebration: 0.0,
        }
    }

    #[test]
    fn afk_nggak_cuma_tidur() {
        // 20 menit ditinggal: harus ada tidur siang, tapi juga tingkah lain (termasuk makan ikan)
        let mut cat = CatBrain::with_seed(11);
        let mut inp = inputs(true);
        inp.dt = 1.0 / 20.0;
        let mut awake_secs = 0.0;
        let mut slept = false;
        let mut seen = Vec::new();
        for i in 0..(20 * 60 * 20) {
            inp.idle_secs = i as f32 / 20.0;
            cat.step(&inp);
            if cat.asleep {
                slept = true;
            } else if inp.idle_secs > 120.0 {
                awake_secs += inp.dt;
            }
            if cat.act != Act::None && !seen.contains(&cat.act) {
                seen.push(cat.act);
            }
        }
        assert!(slept, "nggak pernah tidur");
        assert!(awake_secs > 60.0, "kebanyakan tidur, melek cuma {awake_secs}s");
        assert!(seen.contains(&Act::FishSnack), "nggak pernah makan ikan: {seen:?}");
        assert!(seen.len() >= 8, "variasinya kurang: {seen:?}");
    }
}


#[cfg(test)]
mod music_tests {
    use super::*;

    /// Simulasi satu lagu: kick drum di `bpm`, kenceng `loud`, selama `secs` detik.
    /// `each` dipanggil tiap frame buat ngecek keadaan si kucing.
    fn play(cat: &mut CatBrain, secs: f32, bpm: f32, loud: f32, title: &str, mut each: impl FnMut(&CatBrain, f32)) {
        let dt = 1.0 / 60.0;
        for n in 0..(secs / dt) as usize {
            let ph = (n as f32 * dt * bpm / 60.0).fract();
            let peak = loud * (0.3 + 0.7 * (-ph * 8.0).exp());
            let inp = CatInputs {
                dt,
                cursor: (0.0, 0.0),
                cursor_idle: 10.0,
                cursor_near: false,
                idle_secs: 5.0,
                collapsed: true,
                playing: true,
                audio_peak: peak,
                title,
                artist: "",
                ai_thinking: false,
                celebration: 0.0,
            };
            cat.step(&inp);
            each(cat, ph);
        }
    }

    #[test]
    fn lagu_rame_gayanya_gantian_dan_nggak_monoton() {
        let mut cat = CatBrain::with_seed(21);
        let mut seen: Vec<Groove> = Vec::new();
        let mut switches = 0;
        let mut last = cat.groove_style;
        let mut same_for = 0.0f32;
        let mut longest = 0.0f32;
        play(&mut cat, 240.0, 124.0, 0.8, "Party Remix", |c, _| {
            if c.groove_style != last {
                switches += 1;
                last = c.groove_style;
                same_for = 0.0;
            }
            same_for += 1.0 / 60.0;
            longest = longest.max(same_for);
            if !seen.contains(&c.groove_style) {
                seen.push(c.groove_style);
            }
        });
        assert!(seen.len() >= 4, "variasinya kurang: {seen:?}");
        assert!(switches >= 10, "jarang ganti gaya: {switches}");
        assert!(longest < 30.0, "kelamaan di satu gaya: {longest}s");
    }

    #[test]
    fn pukulan_drum_pas_di_ketukan() {
        let mut cat = CatBrain::with_seed(5);
        cat.groove_taste = [0.01, 0.01, 0.01, 5.0, 0.01];
        let (mut checked, mut on_beat) = (0, 0);
        play(&mut cat, 90.0, 120.0, 0.8, "Dance", |c, kick_ph| {
            let f = c.frame;
            // Dicek tepat di frame kick asli di audio (bukan ketukan versi si kucing)
            // dan setelah temponya terkunci: detik-detik pertama fasenya masih menyesuaikan
            let on_kick = kick_ph < 1.0 / 30.0 && c.t > 8.0;
            if c.groove_style == Groove::Drums && c.groove_blend >= 1.0 && c.ear.groove > 0.5 && on_kick {
                checked += 1;
                if f.props.drum[0].max(f.props.drum[1]) > 0.85 {
                    on_beat += 1;
                }
            }
        });
        assert!(checked > 20, "drumnya nggak pernah main ({checked})");
        assert_eq!(on_beat, checked, "ada pukulan yang meleset dari ketukan");
    }

    #[test]
    fn gerakannya_mulus_dan_tetap_di_dalam_notch() {
        let mut cat = CatBrain::with_seed(33);
        let mut prev: Option<CatFrame> = None;
        // Loncatan terbesar per frame tiap sumbu: (naik-turun, kiri-kanan, miring)
        let mut max_jump = (0.0f32, 0.0f32, 0.0f32);
        let mut max_y = 0.0f32;
        let mut max_tilt = 0.0f32;
        play(&mut cat, 180.0, 128.0, 0.9, "Club Mix", |c, _| {
            let f = c.frame;
            if let Some(p) = prev {
                max_jump.0 = max_jump.0.max((f.head_y - p.head_y).abs());
                max_jump.1 = max_jump.1.max((f.head_x - p.head_x).abs());
                max_jump.2 = max_jump.2.max((f.tilt - p.tilt).abs());
            }
            max_y = max_y.max(f.head_y.abs());
            max_tilt = max_tilt.max(f.tilt.abs());
            prev = Some(f);
        });
        // Sebelum dihaluskan, anggukan bisa loncat 2+ unit dalam satu frame tiap kick
        assert!(max_jump.0 < 1.3 && max_jump.1 < 1.5 && max_jump.2 < 0.05, "ada gerakan loncat: {max_jump:?}");
        assert!(max_y < 7.5, "kepala kejauhan: {max_y}");
        assert!(max_tilt < 0.45, "miringnya kebangetan: {max_tilt}");
    }

    #[test]
    fn lagu_galau_nggak_headbang() {
        let mut cat = CatBrain::with_seed(4);
        let mut seen: Vec<Groove> = Vec::new();
        play(&mut cat, 180.0, 72.0, 0.35, "Galau Patah Hati", |c, _| {
            if c.groove_blend > 0.5 && !seen.contains(&c.groove_style) {
                seen.push(c.groove_style);
            }
        });
        assert!(!seen.contains(&Groove::Headbang), "lagu sedih kok headbang: {seen:?}");
        assert!(seen.contains(&Groove::Sway), "{seen:?}");
    }

    #[test]
    fn musik_berhenti_stik_dan_not_hilang() {
        let mut cat = CatBrain::with_seed(8);
        cat.groove_taste = [0.01, 0.01, 0.01, 5.0, 0.01];
        play(&mut cat, 40.0, 120.0, 0.8, "Dance", |_, _| {});
        play(&mut cat, 4.0, 120.0, 0.0, "Dance", |_, _| {});
        assert!(cat.frame.props.drum_a < 0.02, "stik masih kelihatan {}", cat.frame.props.drum_a);
        assert!(cat.notes.is_empty());
    }
}

#[cfg(test)]
mod mouth_tests {
    use super::*;

    fn idle_inputs() -> CatInputs<'static> {
        CatInputs {
            dt: 1.0 / 60.0,
            cursor: (0.0, 0.0),
            cursor_idle: 10.0,
            cursor_near: false,
            idle_secs: 5.0,
            collapsed: true,
            playing: false,
            audio_peak: 0.0,
            title: "Lagu Santai",
            artist: "",
            ai_thinking: false,
            celebration: 0.0,
        }
    }

    /// Jalanin satu aksi sampai habis; balikin (mulut max, bulat waktu mulut paling lebar)
    fn run_act(act: Act) -> (f32, f32) {
        let mut cat = CatBrain::with_seed(2);
        for _ in 0..120 {
            cat.step(&idle_inputs());
        }
        cat.start_act(act, 1.0);
        let (mut best, mut round) = (0.0f32, 0.0f32);
        for _ in 0..(act.duration() * 60.0) as usize {
            cat.step(&idle_inputs());
            if cat.frame.mouth > best {
                best = cat.frame.mouth;
                round = cat.frame.round;
            }
        }
        (best, round)
    }

    #[test]
    fn tiap_aksi_punya_bentuk_mulut_sendiri() {
        let (yawn, yawn_r) = run_act(Act::Yawn);
        assert!(yawn > 1.0 && yawn_r > 0.0, "menguap harusnya nganga tinggi: {yawn} {yawn_r}");
        let (meow, _) = run_act(Act::Meow);
        assert!(meow > 0.5, "ngeong kurang kebuka: {meow}");
    }
}

