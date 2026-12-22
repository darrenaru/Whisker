//! The Windows clipboard: text for Ctrl+V in Whisker's text fields and the
//! Shelf's invite, plus what the clipboard manager needs — a listener that
//! hears every copy, reading what was copied (text, a picture, files) and
//! putting an old item back. The DIB handling comes from whisker-old.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::Graphics::Gdi::{BITMAPINFOHEADER, BI_BITFIELDS, BI_RGB};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardOwner,
    GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
/// The window message the listener brings.
pub const WM_CLIPBOARDUPDATE: u32 = 0x031D;
/// Longest text kept, in UTF-16 units.
const MAX_TEXT: usize = 200_000;
/// Largest picture side kept, in pixels.
const MAX_SIDE: u32 = 8192;

/// What was copied.
#[derive(Debug, Clone, PartialEq)]
pub enum Content {
    Text(String),
    /// Straight (not premultiplied) RGBA, top row first.
    Image { w: u32, h: u32, rgba: Vec<u8> },
    Files(Vec<String>),
}

pub fn text() -> Option<String> {
    unsafe {
        OpenClipboard(None).ok()?;
        let out = read_text();
        let _ = CloseClipboard();
        out
    }
}

pub fn set_text(text: &str) -> bool {
    let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    let bytes: &[u8] = unsafe { std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2) };
    put(CF_UNICODETEXT, bytes)
}

/// Every change to the clipboard now reaches `hwnd` as WM_CLIPBOARDUPDATE.
pub fn listen(hwnd: HWND) -> bool {
    unsafe { AddClipboardFormatListener(hwnd).is_ok() }
}

/// Changes with each write to the clipboard (Whisker's own included).
pub fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

/// What is on the clipboard now — None when it is empty, unreadable, or the
/// app that copied it asked to stay out of clipboard history (password
/// managers set these flags, Windows' own history respects them too).
pub fn read() -> Option<Content> {
    unsafe {
        for name in ["Clipboard Viewer Ignore", "ExcludeClipboardContentFromMonitorProcessing"] {
            let f = format_id(name);
            if f != 0 && IsClipboardFormatAvailable(f).is_ok() {
                return None;
            }
        }
        // Another app may hold the clipboard for a moment.
        let mut opened = false;
        for _ in 0..5 {
            if OpenClipboard(None).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        if !opened {
            return None;
        }
        let out = (|| {
            for name in ["CanIncludeInClipboardHistory", "CanUploadToCloudClipboard"] {
                let f = format_id(name);
                if f != 0 && IsClipboardFormatAvailable(f).is_ok() && read_dword(f) == Some(0) {
                    return None;
                }
            }
            if IsClipboardFormatAvailable(CF_HDROP).is_ok() {
                let files = read_files();
                if !files.is_empty() {
                    return Some(Content::Files(files));
                }
            }
            if IsClipboardFormatAvailable(CF_UNICODETEXT).is_ok() {
                if let Some(t) = read_text().filter(|t| !t.trim().is_empty()) {
                    return Some(Content::Text(t));
                }
            }
            if IsClipboardFormatAvailable(CF_DIB).is_ok() {
                return read_dib().map(|(w, h, rgba)| Content::Image { w, h, rgba });
            }
            None
        })();
        let _ = CloseClipboard();
        out
    }
}

/// Puts a picture (straight RGBA, top row first) on the clipboard as a DIB.
pub fn set_image(w: u32, h: u32, rgba: &[u8]) -> bool {
    let px = (w as usize) * (h as usize) * 4;
    if w == 0 || h == 0 || rgba.len() < px {
        return false;
    }
    let hdr = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w as i32,
        biHeight: h as i32, // bottom-up, as most apps expect
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: px as u32,
        ..Default::default()
    };
    let mut buf = Vec::with_capacity(hdr.biSize as usize + px);
    buf.extend_from_slice(unsafe { std::slice::from_raw_parts(&hdr as *const _ as *const u8, hdr.biSize as usize) });
    let row = w as usize * 4;
    for y in (0..h as usize).rev() {
        for p in rgba[y * row..(y + 1) * row].as_chunks::<4>().0 {
            buf.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
    }
    put(CF_DIB, &buf)
}

/// Puts files on the clipboard as Explorer does (paste them in a folder).
pub fn set_files(paths: &[String]) -> bool {
    if paths.is_empty() {
        return false;
    }
    // DROPFILES: offset of the list, a point, fNC, fWide; then the paths,
    // each NUL-terminated, and one more NUL.
    let mut buf: Vec<u8> = Vec::new();
    buf.extend_from_slice(&20u32.to_le_bytes());
    buf.extend_from_slice(&[0u8; 12]);
    buf.extend_from_slice(&1u32.to_le_bytes());
    for p in paths {
        for u in p.encode_utf16().chain(Some(0)) {
            buf.extend_from_slice(&u.to_le_bytes());
        }
    }
    buf.extend_from_slice(&[0, 0]);
    put(CF_HDROP, &buf)
}

/// The app that put the content there ("chrome", "Code"…), if Windows says.
pub fn source_app() -> Option<String> {
    unsafe {
        let mut owner = GetClipboardOwner().unwrap_or_default();
        if owner.is_invalid() {
            owner = GetForegroundWindow();
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(owner, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        process_name(pid)
    }
}

/// A process's program, without ".exe".
pub fn process_name(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 520];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        if !ok {
            return None;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        std::path::Path::new(&path).file_stem().map(|s| s.to_string_lossy().into_owned())
    }
}

// ── Inside an open clipboard ────────────────────────────────────────────────

fn format_id(name: &str) -> u32 {
    let w: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    unsafe { RegisterClipboardFormatW(PCWSTR(w.as_ptr())) }
}

unsafe fn read_dword(format: u32) -> Option<u32> {
    let h = GetClipboardData(format).ok()?;
    let g = HGLOBAL(h.0);
    let p = GlobalLock(g) as *const u8;
    if p.is_null() {
        return None;
    }
    let v = (GlobalSize(g) >= 4).then(|| std::ptr::read_unaligned(p as *const u32));
    let _ = GlobalUnlock(g);
    v
}

unsafe fn read_text() -> Option<String> {
    let h = GetClipboardData(CF_UNICODETEXT).ok()?;
    let g = HGLOBAL(h.0);
    let max = (GlobalSize(g) / 2).min(MAX_TEXT);
    let p = GlobalLock(g) as *const u16;
    if p.is_null() {
        return None;
    }
    let mut n = 0;
    while n < max && *p.add(n) != 0 {
        n += 1;
    }
    let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
    let _ = GlobalUnlock(g);
    Some(s)
}

unsafe fn read_files() -> Vec<String> {
    let Ok(h) = GetClipboardData(CF_HDROP) else { return vec![] };
    let drop = HDROP(h.0);
    let n = DragQueryFileW(drop, u32::MAX, None);
    let mut out = Vec::new();
    for i in 0..n.min(500) {
        let len = DragQueryFileW(drop, i, None) as usize;
        let mut buf = vec![0u16; len + 1];
        DragQueryFileW(drop, i, Some(&mut buf));
        out.push(String::from_utf16_lossy(&buf[..len]));
    }
    out
}

unsafe fn read_dib() -> Option<(u32, u32, Vec<u8>)> {
    let h = GetClipboardData(CF_DIB).ok()?;
    let g = HGLOBAL(h.0);
    let size = GlobalSize(g);
    let p = GlobalLock(g) as *const u8;
    if p.is_null() {
        return None;
    }
    let out = decode_dib(std::slice::from_raw_parts(p, size));
    let _ = GlobalUnlock(g);
    out
}

/// A packed DIB (24 or 32 bits, uncompressed) → straight RGBA, top row first.
pub fn decode_dib(dib: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let min_hdr = std::mem::size_of::<BITMAPINFOHEADER>();
    if dib.len() < min_hdr {
        return None;
    }
    let hdr = unsafe { std::ptr::read_unaligned(dib.as_ptr() as *const BITMAPINFOHEADER) };
    let (w, h) = (hdr.biWidth.unsigned_abs(), hdr.biHeight.unsigned_abs());
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return None;
    }
    let bpp = hdr.biBitCount;
    if (bpp != 32 && bpp != 24) || (hdr.biCompression != BI_RGB.0 && hdr.biCompression != BI_BITFIELDS.0) {
        return None;
    }
    let header = hdr.biSize as usize;
    if header < min_hdr {
        return None;
    }
    let masks = if hdr.biCompression == BI_BITFIELDS.0 && header == min_hdr { 12 } else { 0 };
    let offset = header.checked_add(masks)?.checked_add((hdr.biClrUsed as usize).checked_mul(4)?)?;
    let stride = (w as usize * bpp as usize).div_ceil(32) * 4;
    if dib.len() < offset.checked_add(stride.checked_mul(h as usize)?)? {
        return None;
    }
    let pixels = &dib[offset..];
    let top_down = hdr.biHeight < 0;
    let bytes = (bpp / 8) as usize;
    // 32-bit DIBs from most apps leave alpha at 0: then the picture is opaque.
    let alpha_used = bpp == 32 && (0..h as usize).any(|y| pixels[y * stride..y * stride + w as usize * 4].as_chunks::<4>().0.iter().any(|p| p[3] != 0));
    let mut rgba = vec![255u8; w as usize * h as usize * 4];
    for y in 0..h as usize {
        let sy = if top_down { y } else { h as usize - 1 - y };
        let row = &pixels[sy * stride..];
        for x in 0..w as usize {
            let s = x * bytes;
            let d = (y * w as usize + x) * 4;
            rgba[d] = row[s + 2];
            rgba[d + 1] = row[s + 1];
            rgba[d + 2] = row[s];
            if alpha_used {
                rgba[d + 3] = row[s + 3];
            }
        }
    }
    Some((w, h, rgba))
}

/// Empties the clipboard and puts `bytes` there in `format`.
fn put(format: u32, bytes: &[u8]) -> bool {
    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let ok = (|| {
            EmptyClipboard().ok()?;
            let g = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).ok()?;
            let p = GlobalLock(g) as *mut u8;
            if p.is_null() {
                let _ = GlobalFree(Some(g));
                return None;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            let _ = GlobalUnlock(g);
            // The clipboard owns the memory once this succeeds.
            if SetClipboardData(format, Some(HANDLE(g.0))).is_err() {
                let _ = GlobalFree(Some(g));
                return None;
            }
            Some(())
        })()
        .is_some();
        let _ = CloseClipboard();
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bottom_up_dib_decodes_top_row_first() {
        // 2×2, 24-bit, bottom-up: bottom row red/green, top row blue/white.
        let hdr = BITMAPINFOHEADER {
            biSize: 40,
            biWidth: 2,
            biHeight: 2,
            biPlanes: 1,
            biBitCount: 24,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let mut dib = unsafe { std::slice::from_raw_parts(&hdr as *const _ as *const u8, 40) }.to_vec();
        dib.extend_from_slice(&[0, 0, 255, 0, 255, 0, 0, 0]); // BGR red, green, padding
        dib.extend_from_slice(&[255, 0, 0, 255, 255, 255, 0, 0]); // blue, white, padding
        let (w, h, rgba) = decode_dib(&dib).unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(&rgba[0..4], &[0, 0, 255, 255], "top-left is blue");
        assert_eq!(&rgba[8..12], &[255, 0, 0, 255], "bottom-left is red");
    }
}

#[cfg(test)]
mod live {
    use super::*;

    /// Writes the real clipboard: run by hand with `--ignored`.
    #[test]
    #[ignore]
    fn pictures_and_files_go_back_on_the_clipboard() {
        let rgba: Vec<u8> = (0..5 * 3).flat_map(|i| [i as u8 * 10, 200, 30, 255]).collect();
        assert!(set_image(5, 3, &rgba));
        assert_eq!(read(), Some(Content::Image { w: 5, h: 3, rgba }));
        let files = vec!["C:\\Whisker\\THIRD-PARTY-LICENSES.md".to_string(), "C:\\Whisker\\Cargo.toml".to_string()];
        assert!(set_files(&files));
        assert_eq!(read(), Some(Content::Files(files)));
        assert!(set_text("whisker"));
        assert_eq!(read(), Some(Content::Text("whisker".into())));
    }
}
