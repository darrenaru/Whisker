# Whisker

Notch untuk Windows dengan seekor kucing yang menunjukkan apa yang sedang dikerjakan agen coding-mu. Dibuat oleh **Darren** dengan Rust, dan digambar langsung dengan Direct2D tanpa WebView.

![Whisker terbuka di Home](docs/whisker.png)

## Fitur

- **Aktivitas agen:** ikon bergerak dan teks singkat untuk membaca, mencari, mengedit, menjalankan perintah, dan lainnya. Perintah lengkap, kata sandi, dan alamat folder tidak ditampilkan di notch.
- **Izin dan pertanyaan:** setujui, tolak, atau jawab langsung dari notch.
- **Live diff:** lihat perubahan file saat agen mengedit.
- **Chat:** Claude, OpenAI, Google AI, OpenRouter, DeepSeek, Ollama, atau LM Studio.
- **Musik:** judul lagu, lirik, spektrum, dan pemutar.
- **Catatan, riwayat clipboard, dan cuaca** dari BMKG.
- **Shelf:** berbagi file antar-PC lewat server relay milikmu sendiri.

Agen yang didukung: Claude Code, Gemini CLI, Antigravity, Cursor Agent, Codex, GitHub Copilot CLI, Muse Code, OpenCode, Amp, dan Hermes Agent.

## Build

Butuh Windows dan [Rust](https://rustup.rs). Dikembangkan dengan toolchain `x86_64-pc-windows-gnu`.

```sh
cargo build --release
```

Hasilnya `whisker.exe` dan `whisker-hook.exe` di `target/release`. Simpan keduanya di folder yang sama, lalu jalankan `whisker.exe`.

Untuk menghubungkan agen, pasang hook-nya lewat menu Whisker di system tray. Perubahan pada file pengaturan agen ditunjukkan dulu sebelum disimpan.

## Pintasan

| Tombol | Fungsi |
|---|---|
| `Ctrl+Alt+N` | Tampilkan atau sembunyikan island |
| `Ctrl+Alt+A` | Buka kartu yang menunggu |
| `Ctrl+Alt+T` | Tampilkan terminal sesi |
| `Ctrl+Alt+←` / `→` | Pindah sesi |
| `Ctrl+Alt+C` | Buka chat |
| `Ctrl+Alt+V` | Cari riwayat clipboard |
| `Ctrl+Alt+S` | Matikan suara |
| `Y` / `N` | Izinkan atau tolak, saat kartu terbuka |
| `1`–`9`, `Enter` | Pilih jawaban, lalu kirim |
| `Esc` | Tutup island |

## Tes

```sh
cargo test --workspace
```

## Lisensi

[MIT](LICENSE) © 2026 Darren. Komponen pihak ketiga tercantum di [THIRD-PARTY-LICENSES.md](THIRD-PARTY-LICENSES.md).
