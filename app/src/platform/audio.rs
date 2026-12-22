//! The spectrum in the notch: what goes out to the speakers, captured through
//! WASAPI loopback and split into a few frequency bands with an FFT. Ported
//! from whisker-old's audio worker (only the spectrum and the master volume
//! that scales it). It listens only while the UI says music is on screen.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED};

use crate::core::events::{self, AppEvent};

/// Bars in the notch: bass, low-mid, high-mid, treble.
pub const SPECTRUM_BANDS: usize = 4;
/// FFT window (1024 samples ≈ 21 ms at 48 kHz).
const FFT_N: usize = 1024;
/// Each bar's frequency range (Hz).
const BAND_EDGES: [f32; SPECTRUM_BANDS + 1] = [35.0, 180.0, 800.0, 3200.0, 12000.0];
/// Treble is quieter in real music: a small boost keeps every bar alive.
const BAND_TILT_DB: [f32; SPECTRUM_BANDS] = [0.0, 2.0, 5.0, 9.0];

static LISTEN: AtomicBool = AtomicBool::new(false);
/// The capture thread: parked while there is nothing to listen to.
static WORKER: OnceLock<Thread> = OnceLock::new();

/// Capture only while music shows in the notch (set by the UI thread).
pub fn set_listening(on: bool) {
    if LISTEN.swap(on, Ordering::Relaxed) != on && on {
        if let Some(worker) = WORKER.get() {
            worker.unpark();
        }
    }
}

/// What one measurement found.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Levels {
    /// Each bar's height, 0..1, scaled by the master volume.
    pub bands: [f32; SPECTRUM_BANDS],
    /// The speakers' peak meter, 0..1.
    pub peak: f32,
    /// False when muted or at volume 0 (the cat stops dancing).
    pub audible: bool,
}

/// The loopback connection: listening to what goes out to the speakers.
struct Loopback {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    channels: usize,
    float: bool,
    pcm32: bool,
}

impl Drop for Loopback {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

/// Turns live audio into bar heights per frequency band.
struct SpectrumAnalyzer {
    lb: Option<Loopback>,
    device_id: String,
    rate: f32,
    ring: Vec<f32>,
    pos: usize,
    last_data: Instant,
    window: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
}

impl SpectrumAnalyzer {
    fn new() -> Self {
        // A Hann window keeps a tone from leaking into its neighbours.
        let window = (0..FFT_N).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (FFT_N - 1) as f32).cos()).collect();
        Self {
            lb: None,
            device_id: String::new(),
            rate: 48000.0,
            ring: vec![0.0; FFT_N],
            pos: 0,
            last_data: Instant::now(),
            window,
            re: vec![0.0; FFT_N],
            im: vec![0.0; FFT_N],
        }
    }

    fn close(&mut self) {
        self.lb = None;
        self.device_id.clear();
    }

    /// Opens the loopback again when there is none or the default speakers changed.
    unsafe fn ensure_open(&mut self, dev: &IMMDevice) {
        let id = device_id(dev);
        if self.lb.is_some() && id == self.device_id {
            return;
        }
        self.lb = None;
        self.ring.fill(0.0);
        self.device_id = id;
        let Ok(client) = dev.Activate::<IAudioClient>(CLSCTX_ALL, None) else { return };
        let Ok(fmt) = client.GetMixFormat() else { return };
        let f = std::ptr::read_unaligned(fmt);
        let is_float = if f.wFormatTag == 3 {
            true // WAVE_FORMAT_IEEE_FLOAT
        } else if f.wFormatTag == 0xFFFE && f.cbSize >= 22 {
            // WAVEFORMATEXTENSIBLE: the SubFormat GUID sits at offset 24.
            let sub = std::ptr::read_unaligned((fmt as *const u8).add(24) as *const windows::core::GUID);
            const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: windows::core::GUID = windows::core::GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
            sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
        } else {
            false
        };
        // A 0.5 s buffer (in 100 ns units), loose enough for reads every 35–250 ms.
        let init = client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, 5_000_000, 0, fmt, None);
        CoTaskMemFree(Some(fmt as _));
        if init.is_err() || f.nChannels == 0 || f.nSamplesPerSec == 0 || !(f.wBitsPerSample == 32 || f.wBitsPerSample == 16) {
            return;
        }
        let Ok(capture) = client.GetService::<IAudioCaptureClient>() else { return };
        if client.Start().is_err() {
            return;
        }
        self.rate = f.nSamplesPerSec as f32;
        self.lb = Some(Loopback {
            client,
            capture,
            channels: f.nChannels as usize,
            float: is_float && f.wBitsPerSample == 32,
            pcm32: !is_float && f.wBitsPerSample == 32,
        });
    }

    /// Moves every new sample from the loopback into the ring buffer, as mono.
    unsafe fn pump(&mut self) {
        let mut failed = false;
        let mut got = false;
        if let Some(lb) = self.lb.as_ref() {
            loop {
                let n = match lb.capture.GetNextPacketSize() {
                    Ok(n) => n,
                    Err(_) => {
                        failed = true;
                        break;
                    }
                };
                if n == 0 {
                    break;
                }
                let mut data: *mut u8 = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut flags = 0u32;
                if lb.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None).is_err() {
                    failed = true;
                    break;
                }
                let silent = data.is_null() || flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                let ch = lb.channels;
                for fr in 0..frames as usize {
                    let s = if silent {
                        0.0
                    } else if lb.float {
                        let p = (data as *const f32).add(fr * ch);
                        (0..ch).map(|c| *p.add(c)).sum::<f32>() / ch as f32
                    } else if lb.pcm32 {
                        let p = (data as *const i32).add(fr * ch);
                        (0..ch).map(|c| *p.add(c) as f32).sum::<f32>() / (ch as f32 * 2_147_483_648.0)
                    } else {
                        let p = (data as *const i16).add(fr * ch);
                        (0..ch).map(|c| *p.add(c) as f32).sum::<f32>() / (ch as f32 * 32768.0)
                    };
                    self.ring[self.pos] = if s.is_finite() { s } else { 0.0 };
                    self.pos = (self.pos + 1) % FFT_N;
                }
                let _ = lb.capture.ReleaseBuffer(frames);
                got |= frames > 0;
            }
        }
        if failed {
            // The device went away or changed: open it again on the next round.
            self.close();
        }
        if got {
            self.last_data = Instant::now();
        } else if self.last_data.elapsed() > Duration::from_millis(150) {
            // Loopback sends nothing in silence: don't let old samples linger.
            self.ring.fill(0.0);
        }
    }

    /// Bar heights 0..1; `gain` from `volume_gain`. None without a loopback.
    fn bands(&mut self, gain: f32) -> Option<[f32; SPECTRUM_BANDS]> {
        self.lb.as_ref()?;
        Some(self.bands_raw(gain))
    }

    fn bands_raw(&mut self, gain: f32) -> [f32; SPECTRUM_BANDS] {
        if gain <= 0.0 || self.rate <= 0.0 {
            return [0.0; SPECTRUM_BANDS];
        }
        for i in 0..FFT_N {
            self.re[i] = self.ring[(self.pos + i) % FFT_N] * self.window[i];
            self.im[i] = 0.0;
        }
        fft(&mut self.re, &mut self.im);
        let bin_hz = self.rate / FFT_N as f32;
        // Scaled so a full-scale sine comes out near 0 dB.
        let norm = (FFT_N as f32 / 4.0) * 1.5f32.sqrt();
        let mut out = [0.0f32; SPECTRUM_BANDS];
        for b in 0..SPECTRUM_BANDS {
            let lo = ((BAND_EDGES[b] / bin_hz).ceil() as usize).clamp(1, FFT_N / 2 - 1);
            let hi = ((BAND_EDGES[b + 1] / bin_hz) as usize).clamp(lo, FFT_N / 2 - 1);
            let energy: f32 = (lo..=hi).map(|k| self.re[k] * self.re[k] + self.im[k] * self.im[k]).sum();
            let amp = energy.sqrt() / norm;
            let db = 20.0 * amp.max(1e-6).log10() + BAND_TILT_DB[b];
            // −45 dB and below is empty, −5 dB and above is full.
            out[b] = ((db + 45.0) / 40.0).clamp(0.0, 1.0) * gain;
        }
        out
    }
}

/// How tall the bars may be at this master volume: lower volume, shorter
/// bars, but still visible when quiet. Muted or 0: nothing.
pub fn volume_gain(volume: f32, muted: bool) -> f32 {
    if muted || volume < 0.005 {
        0.0
    } else {
        // The square root keeps it flat at low volume: 10% ≈ 0.76, 50% ≈ 0.9, 100% = 1.
        0.65 + 0.35 * volume.clamp(0.0, 1.0).sqrt()
    }
}

/// In-place radix-2 FFT (the length must be a power of two).
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * std::f32::consts::PI / len as f32;
        let (wr, wi) = (ang.cos(), ang.sin());
        for start in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0f32, 0.0f32);
            for k in 0..len / 2 {
                let a = start + k;
                let b = a + len / 2;
                let tr = re[b] * cr - im[b] * ci;
                let ti = re[b] * ci + im[b] * cr;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
                let ncr = cr * wr - ci * wi;
                ci = cr * wi + ci * wr;
                cr = ncr;
            }
        }
        len <<= 1;
    }
}

unsafe fn device_id(dev: &IMMDevice) -> String {
    let Ok(p) = dev.GetId() else { return String::new() };
    let s = p.to_string().unwrap_or_default();
    CoTaskMemFree(Some(p.0 as _));
    s
}

/// The default speakers' handles, looked up again every few seconds.
#[derive(Default)]
struct Endpoint {
    device: Option<IMMDevice>,
    volume: Option<IAudioEndpointVolume>,
    meter: Option<IAudioMeterInformation>,
}

unsafe fn endpoint(enumerator: &IMMDeviceEnumerator) -> Endpoint {
    let Ok(dev) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole) else { return Endpoint::default() };
    Endpoint { volume: dev.Activate(CLSCTX_ALL, None).ok(), meter: dev.Activate(CLSCTX_ALL, None).ok(), device: Some(dev) }
}

pub fn start() {
    let worker = thread::spawn(|| unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: Option<IMMDeviceEnumerator> = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok();
        let mut spectrum = SpectrumAnalyzer::new();
        let mut ep = Endpoint::default();
        let mut ep_at: Option<Instant> = None;
        let mut last = Levels::default();
        loop {
            if !LISTEN.load(Ordering::Relaxed) {
                if spectrum.lb.is_some() || last != Levels::default() {
                    spectrum.close();
                    ep = Endpoint::default();
                    ep_at = None;
                    last = Levels::default();
                    events::send(AppEvent::Audio(last));
                }
                thread::park();
                continue;
            }
            if ep_at.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
                ep_at = Some(Instant::now());
                if let Some(e) = enumerator.as_ref() {
                    ep = endpoint(e);
                }
                if let Some(dev) = ep.device.as_ref() {
                    spectrum.ensure_open(dev);
                }
            }
            let volume = ep.volume.as_ref().and_then(|v| v.GetMasterVolumeLevelScalar().ok()).unwrap_or(1.0);
            let muted = ep.volume.as_ref().and_then(|v| v.GetMute().ok()).is_some_and(|m| m.as_bool());
            let peak = ep.meter.as_ref().and_then(|m| m.GetPeakValue().ok()).unwrap_or(0.0);
            spectrum.pump();
            let gain = volume_gain(volume, muted);
            // Without a loopback the peak meter stands in, so the bars still follow the sound.
            let bands = spectrum.bands(gain).unwrap_or([peak * gain; SPECTRUM_BANDS]);
            let now = Levels { bands, peak, audible: gain > 0.0 };
            let changed = now.audible != last.audible
                || (now.peak - last.peak).abs() >= 0.008
                || now.bands.iter().zip(last.bands.iter()).any(|(a, b)| (a - b).abs() >= 0.015);
            if changed {
                last = now;
                events::send(AppEvent::Audio(now));
            }
            thread::sleep(Duration::from_millis(if peak > 0.005 { 35 } else { 150 }));
        }
    });
    let _ = WORKER.set(worker.thread().clone());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn analyzer_with_tone(freq: f32, amp: f32) -> SpectrumAnalyzer {
        let mut a = SpectrumAnalyzer::new();
        for i in 0..FFT_N {
            a.ring[i] = amp * (2.0 * std::f32::consts::PI * freq * i as f32 / a.rate).sin();
        }
        a
    }

    #[test]
    fn a_bass_tone_lifts_only_the_bass_bar() {
        let b = analyzer_with_tone(90.0, 0.5).bands_raw(1.0);
        assert!(b[0] > 0.7, "{b:?}");
        assert!(b[2] < 0.2 && b[3] < 0.2, "{b:?}");
    }

    #[test]
    fn a_treble_tone_lifts_only_the_treble_bar() {
        let b = analyzer_with_tone(6000.0, 0.3).bands_raw(1.0);
        assert!(b[3] > 0.7, "{b:?}");
        assert!(b[0] < 0.2, "{b:?}");
    }

    #[test]
    fn volume_matters_but_stays_visible() {
        let mut a = analyzer_with_tone(90.0, 0.5);
        let full = a.bands_raw(volume_gain(1.0, false))[0];
        let mid = a.bands_raw(volume_gain(0.5, false))[0];
        let low = a.bands_raw(volume_gain(0.1, false))[0];
        assert!(full > mid && mid > low, "{full} {mid} {low}");
        assert!(low > full * 0.7, "{full} {low}");
        assert_eq!(a.bands_raw(volume_gain(0.0, false)), [0.0; SPECTRUM_BANDS]);
        assert_eq!(a.bands_raw(volume_gain(0.8, true)), [0.0; SPECTRUM_BANDS]);
    }

    #[test]
    fn silence_is_empty() {
        assert_eq!(SpectrumAnalyzer::new().bands_raw(1.0), [0.0; SPECTRUM_BANDS]);
    }
}
