//! Whisker's own sounds, synthesised at start (no sound files): short soft
//! chirps, played with PlaySound from memory. Each is a list of notes — a
//! frequency glide with an envelope — so a "finish" sounds like a little
//! rising "mrrp" and an error like a low drop.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex};

use windows::core::PCWSTR;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

const RATE: u32 = 44_100;

static ENABLED: AtomicBool = AtomicBool::new(true);
static VOLUME: AtomicU32 = AtomicU32::new(0);
/// WAVs by sound name and volume.
type Wavs = HashMap<(&'static str, u32), &'static [u8]>;
/// The WAV being played must stay alive while PlaySound reads it.
static CACHE: LazyLock<Mutex<Wavs>> = LazyLock::new(|| Mutex::new(HashMap::new()));

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

pub fn set_volume(v: f32) {
    VOLUME.store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
}

/// (start Hz, end Hz, seconds, gain)
type Note = (f32, f32, f32, f32);

fn notes(name: &str) -> &'static [Note] {
    match name {
        "peek" => &[(880.0, 1180.0, 0.07, 0.5)],
        "open" => &[(660.0, 990.0, 0.09, 0.6)],
        "close" => &[(900.0, 600.0, 0.08, 0.5)],
        "blip" => &[(1200.0, 1200.0, 0.035, 0.45)],
        "work" => &[(740.0, 740.0, 0.05, 0.4), (988.0, 988.0, 0.06, 0.4)],
        "approval" => &[(880.0, 880.0, 0.08, 0.7), (0.0, 0.0, 0.05, 0.0), (880.0, 1320.0, 0.1, 0.7)],
        "question" => &[(700.0, 1050.0, 0.12, 0.6), (1050.0, 1250.0, 0.08, 0.5)],
        "approve" => &[(990.0, 1320.0, 0.09, 0.6)],
        "finish" => &[(520.0, 700.0, 0.09, 0.6), (700.0, 1040.0, 0.14, 0.7)],
        "error" => &[(440.0, 300.0, 0.16, 0.7), (300.0, 260.0, 0.12, 0.5)],
        "rate" => &[(500.0, 420.0, 0.12, 0.5)],
        "send" => &[(800.0, 1400.0, 0.1, 0.5)],
        "pop" => &[(600.0, 1500.0, 0.05, 0.5)],
        _ => &[],
    }
}

/// A 16-bit mono WAV of `name` at `volume`.
pub fn synth(name: &str, volume: f32) -> Vec<u8> {
    let mut samples: Vec<i16> = vec![];
    let mut phase = 0.0f32;
    for &(f0, f1, secs, gain) in notes(name) {
        let n = (secs * RATE as f32) as usize;
        for i in 0..n {
            let k = i as f32 / n.max(1) as f32;
            // Ease the glide, soft attack, round release.
            let f = f0 + (f1 - f0) * (k * k * (3.0 - 2.0 * k));
            phase += std::f32::consts::TAU * f / RATE as f32;
            let env = (k / 0.12).min(1.0) * (1.0 - k).powf(1.6);
            // A touch of the octave makes it rounder than a bare sine.
            let s = phase.sin() + 0.18 * (2.0 * phase).sin();
            samples.push((s * env * gain * volume * 0.8 * i16::MAX as f32) as i16);
        }
    }
    let data_len = samples.len() as u32 * 2;
    let mut wav = Vec::with_capacity(44 + data_len as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        wav.extend_from_slice(&s.to_le_bytes());
    }
    wav
}

pub fn play(name: &'static str) {
    if !ENABLED.load(Ordering::Relaxed) || notes(name).is_empty() {
        return;
    }
    let vol_bits = VOLUME.load(Ordering::Relaxed);
    let volume = f32::from_bits(vol_bits);
    // Sounds are quiet by default (0.12): scale so that is still audible.
    let gain = (volume * 4.0).min(1.0);
    let wav = {
        let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        *cache.entry((name, vol_bits)).or_insert_with(|| Box::leak(synth(name, gain).into_boxed_slice()))
    };
    unsafe {
        let _ = PlaySoundW(PCWSTR(wav.as_ptr() as *const u16), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sound_is_a_valid_wav() {
        for name in ["peek", "open", "close", "finish", "error", "approval", "question"] {
            let w = synth(name, 0.5);
            assert_eq!(&w[0..4], b"RIFF");
            assert!(w.len() > 44 + 1000, "{name}");
        }
        assert_eq!(synth("nope", 1.0).len(), 44);
    }
}
