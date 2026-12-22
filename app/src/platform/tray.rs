//! The tray icon (Whisker's face, drawn at start) and its menu.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS};
use windows::Win32::UI::Shell::{Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos, SetForegroundWindow, TrackPopupMenu,
    HICON, HMENU, ICONINFO, MF_CHECKED, MF_POPUP, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, TPM_BOTTOMALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON,
};

use crate::platform::window::WM_TRAY;

pub const ID_SHOW: u32 = 1;
pub const ID_PAUSE: u32 = 2;
pub const ID_MUTE: u32 = 3;
pub const ID_HOOKS: u32 = 4;
pub const ID_OPEN_ON_HOVER: u32 = 5;
pub const ID_CLOCK: u32 = 6;
pub const ID_LANGUAGE: u32 = 7;
pub const ID_SETTINGS_FILE: u32 = 8;
pub const ID_LOG: u32 = 9;
pub const ID_QUIT: u32 = 10;
pub const ID_STATUS_LINE: u32 = 11;
pub const ID_SETTINGS: u32 = 12;
/// One id per agent from here (agents::Agent::ALL order).
pub const ID_AGENT_BASE: u32 = 100;
/// Opens a submenu titled by the item's label; `SUBMENU_END` closes it.
pub const SUBMENU: u32 = u32::MAX - 1;
pub const SUBMENU_END: u32 = u32::MAX;

pub struct Tray {
    hwnd: HWND,
    icon: HICON,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Whisker's face on a dark round tile, `size` pixels square.
pub fn face_icon(size: i32) -> Option<HICON> {
    use crate::ui::{canvas::Canvas, cat, theme};
    let mut c = Canvas::new(size as u32, size as u32, 1.0);
    let s = size as f32;
    c.fill_circle(s / 2.0, s / 2.0, s / 2.0, theme::rgb(16, 16, 20));
    let brain = cat::CatBrain::new();
    cat::draw_cat(&mut c, &brain, s / 2.0, s / 2.0, s / 48.0, [255, 255, 255], theme::ACCENT_RGB, &theme::DARK);
    let rgba = c.pixmap();
    unsafe {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let color = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (size * size * 4) as usize);
        for (s, d) in rgba.data().as_chunks::<4>().0.iter().zip(dst.as_chunks_mut::<4>().0) {
            d.copy_from_slice(&[s[2], s[1], s[0], s[3]]);
        }
        let mask = CreateBitmap(size, size, 1, 1, None);
        let info = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

fn notify_data(hwnd: HWND, icon: HICON) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: icon,
        ..Default::default()
    };
    let tip = wide("Whisker");
    nid.szTip[..tip.len()].copy_from_slice(&tip);
    nid
}

impl Tray {
    pub fn add(hwnd: HWND) -> Option<Self> {
        let icon = face_icon(32)?;
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &notify_data(hwnd, icon));
        }
        Some(Self { hwnd, icon })
    }

    /// Shows the menu at the cursor; returns the chosen item (0: none).
    pub fn menu(&self, items: &[(u32, String, Option<bool>)]) -> u32 {
        unsafe {
            let Ok(root) = CreatePopupMenu() else { return 0 };
            // (submenu, its title) while one is open.
            let mut sub: Option<(HMENU, Vec<u16>)> = None;
            for (id, label, check) in items {
                let menu = sub.as_ref().map_or(root, |(m, _)| *m);
                match *id {
                    0 => {
                        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                        continue;
                    }
                    SUBMENU => {
                        if let Ok(m) = CreatePopupMenu() {
                            sub = Some((m, wide(label)));
                        }
                        continue;
                    }
                    SUBMENU_END => {
                        if let Some((m, title)) = sub.take() {
                            let _ = AppendMenuW(root, MF_POPUP, m.0 as usize, PCWSTR(title.as_ptr()));
                        }
                        continue;
                    }
                    _ => {}
                }
                let text = wide(label);
                let flags = MF_STRING
                    | match check {
                        Some(true) => MF_CHECKED,
                        Some(false) => MF_UNCHECKED,
                        None => MF_UNCHECKED,
                    };
                let _ = AppendMenuW(menu, flags, *id as usize, PCWSTR(text.as_ptr()));
            }
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            // Without it the menu never closes when clicking elsewhere.
            let _ = SetForegroundWindow(self.hwnd);
            let chosen = TrackPopupMenu(root, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, pt.x, pt.y, None, self.hwnd, None);
            // Destroying the root destroys the submenus attached to it.
            let _ = DestroyMenu(root);
            chosen.0 as u32
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &notify_data(self.hwnd, self.icon));
            let _ = DestroyIcon(self.icon);
        }
    }
}
