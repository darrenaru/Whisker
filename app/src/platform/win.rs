//! The Win32 calls the agent features need: who we are, who is on the other
//! end of the relay pipe, which window a session runs in, and bringing it
//! forward. Ported from Coucou's platform/windows.rs (MIT, see THIRD-PARTY-LICENSES.md).

use std::collections::HashMap;
use std::os::windows::io::RawHandle;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

use windows::core::{BOOL, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, HWND, LPARAM, LocalFree, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Pipes::GetNamedPipeClientProcessId;
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcess, GetCurrentThreadId, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GetClassNameW, GetCursorPos, GetForegroundWindow, GetWindow, GetWindowLongW,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, SetForegroundWindow,
    ShowWindow, GWL_EXSTYLE, GW_OWNER, SW_RESTORE, SW_SHOW, SW_SHOWNORMAL, WS_EX_TRANSPARENT,
};

use crate::core::session_window::{self, Proc};

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Whether the active window reaches into `band` (screen pixels): a maximized
/// browser whose tabs sit right under the island. Ported from whisker-old.
/// Never true for the desktop, the taskbar, a click-through overlay, a window
/// that is not really shown (cloaked), or one of Whisker's own windows.
pub fn foreground_overlaps(band: RECT) -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_invalid() || !IsWindowVisible(fg).as_bool() || IsIconic(fg).as_bool() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        if pid == std::process::id() {
            return false;
        }
        let mut class = [0u16; 64];
        let len = GetClassNameW(fg, &mut class).max(0) as usize;
        if matches!(String::from_utf16_lossy(&class[..len]).as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
            return false;
        }
        if (GetWindowLongW(fg, GWL_EXSTYLE) as u32) & WS_EX_TRANSPARENT.0 != 0 {
            return false;
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(fg, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut _, 4).is_ok() && cloaked != 0 {
            return false;
        }
        // The visible frame, without the invisible resize border GetWindowRect includes.
        let mut r = RECT::default();
        if DwmGetWindowAttribute(fg, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut RECT as *mut _, std::mem::size_of::<RECT>() as u32).is_err()
            && GetWindowRect(fg, &mut r).is_err()
        {
            return false;
        }
        r.left < band.right && r.right > band.left && r.top < band.bottom && r.bottom > band.top
    }
}

/// `%APPDATA%\Whisker`: settings and the hook relay's copy.
pub fn config_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(home_dir);
    base.join("Whisker")
}

/// `%LOCALAPPDATA%\Whisker`: the log and the recap history.
pub fn local_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(home_dir);
    base.join("Whisker")
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

pub fn no_console(cmd: &mut Command) -> &mut Command {
    cmd.creation_flags(CREATE_NO_WINDOW)
}

/// Opens a URL or a file with its default program.
pub fn open(target: &str) {
    let target = HSTRING::from(target);
    unsafe {
        ShellExecuteW(None, &HSTRING::from("open"), &target, None, None, SW_SHOWNORMAL);
    }
}

/// The cursor in physical screen pixels.
pub fn cursor_physical() -> (i32, i32) {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

/// The SID of the account this process runs as, as `S-1-5-21-…`.
pub fn current_user_sid() -> Option<String> {
    unsafe { process_user_sid(GetCurrentProcess()) }
}

/// The user SID behind a process handle. `process` is borrowed, never closed.
unsafe fn process_user_sid(process: HANDLE) -> Option<String> {
    let mut token = HANDLE::default();
    OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
    let mut needed = 0u32;
    let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
    if needed == 0 {
        let _ = CloseHandle(token);
        return None;
    }
    // u64 storage keeps TOKEN_USER aligned.
    let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
    let ok = GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr().cast()), needed, &mut needed).is_ok();
    let _ = CloseHandle(token);
    if !ok {
        return None;
    }
    let user = &*(buf.as_ptr() as *const TOKEN_USER);
    let mut text = PWSTR::null();
    ConvertSidToStringSidW(user.User.Sid, &mut text).ok()?;
    let sid = text.to_string().ok();
    let _ = LocalFree(Some(HLOCAL(text.0 as *mut _)));
    sid
}

/// The process on the other end of a relay connection.
pub fn pipe_client_pid(handle: RawHandle) -> Option<u32> {
    let mut pid = 0u32;
    unsafe { GetNamedPipeClientProcessId(HANDLE(handle), &mut pid).ok()? };
    (pid != 0).then_some(pid)
}

/// True when the named pipe client runs under our own user SID.
pub fn pipe_client_is_same_user(handle: RawHandle) -> bool {
    let Some(mine) = current_user_sid() else { return false };
    let Some(pid) = pipe_client_pid(handle) else { return false };
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let theirs = process_user_sid(process);
        let _ = CloseHandle(process);
        theirs.as_deref() == Some(mine.as_str())
    }
}

/// A named pipe instance with an owner-restricted DACL (SYSTEM,
/// Administrators and the current user; no Everyone).
pub fn create_private_pipe(
    name: &str,
    first_instance: bool,
) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeServer> {
    let Some(sid) = current_user_sid() else {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "cannot resolve current user SID"));
    };
    let sddl = HSTRING::from(format!("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;{sid})"));
    let mut sd = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(sddl.as_ptr()), SDDL_REVISION_1, &mut sd, None)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::PermissionDenied, e.to_string()))?;
    }
    let mut sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: BOOL(0),
    };
    let mut opts = tokio::net::windows::named_pipe::ServerOptions::new();
    opts.first_pipe_instance(first_instance);
    let res = unsafe { opts.create_with_security_attributes_raw(name, (&raw mut sa).cast()) };
    unsafe {
        let _ = LocalFree(Some(HLOCAL(sd.0)));
    }
    res
}

/// Every process, by ID: its parent and its executable's name.
fn process_table() -> HashMap<u32, Proc> {
    let mut out = HashMap::new();
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
            out.insert(
                entry.th32ProcessID,
                Proc { parent: entry.th32ParentProcessID, exe: String::from_utf16_lossy(&entry.szExeFile[..len]) },
            );
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    out
}

/// The ancestors of a process, nearest first, below the desktop shell.
pub fn process_ancestors(pid: u32) -> Vec<u32> {
    session_window::ancestors(&process_table(), pid)
}

/// Visible top-level windows that are nobody's dialog and have a title.
fn top_windows() -> Vec<(isize, u32, String)> {
    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let list = &mut *(lparam.0 as *mut Vec<(isize, u32, String)>);
        if !IsWindowVisible(hwnd).as_bool() || GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.is_invalid()) {
            return true.into();
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let mut text = [0u16; 512];
        let len = GetWindowTextW(hwnd, &mut text);
        if len > 0 {
            list.push((hwnd.0 as isize, pid, String::from_utf16_lossy(&text[..len as usize])));
        }
        true.into()
    }
    let mut list: Vec<(isize, u32, String)> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut list as *mut _ as isize));
    }
    list
}

/// What a session remembers: the nearest ancestor that owns a window.
pub fn window_owners(ancestors: &[u32]) -> Vec<u32> {
    let windows = top_windows();
    ancestors.iter().copied().find(|pid| windows.iter().any(|(_, owner, _)| owner == pid)).into_iter().collect()
}

/// Brings a window to the front. Whisker's island never activates, so the
/// foreground lock is lifted by attaching to the foreground thread first.
fn bring_forward(raw: isize) -> bool {
    let hwnd = HWND(raw as *mut _);
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return false;
        }
        let _ = ShowWindow(hwnd, if IsIconic(hwnd).as_bool() { SW_RESTORE } else { SW_SHOW });
        let fg = GetForegroundWindow();
        if fg == hwnd {
            return true;
        }
        let me = GetCurrentThreadId();
        let fg_thread = if fg.0.is_null() { 0 } else { GetWindowThreadProcessId(fg, None) };
        let target_thread = GetWindowThreadProcessId(hwnd, None);
        let attached_fg = fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, true).as_bool();
        let attached_target = target_thread != 0
            && target_thread != me
            && target_thread != fg_thread
            && AttachThreadInput(me, target_thread, true).as_bool();
        let _ = BringWindowToTop(hwnd);
        let ok = SetForegroundWindow(hwnd).as_bool();
        if attached_target {
            let _ = AttachThreadInput(me, target_thread, false);
        }
        if attached_fg {
            let _ = AttachThreadInput(me, fg_thread, false);
        }
        ok || GetForegroundWindow() == hwnd
    }
}

/// The active window, as a raw handle (to give the keyboard back to it later).
pub fn foreground() -> isize {
    unsafe { GetForegroundWindow().0 as isize }
}

/// Makes a window seen by `foreground` active again (false if it is gone).
pub fn give_back(raw: isize) -> bool {
    raw != 0 && bring_forward(raw)
}

/// Brings `pid`'s window forward — the one titled after `folder` if there are several.
pub fn focus_process_window(pid: u32, folder: &str) -> bool {
    let candidates: Vec<(isize, String)> =
        top_windows().into_iter().filter(|(_, owner, _)| *owner == pid).map(|(h, _, t)| (h, t)).collect();
    session_window::pick_window(&candidates, folder).is_some_and(|hwnd| bring_forward(*hwnd))
}

/// Brings forward the window of a running app, by executable name.
pub fn focus_app(exe: &str) -> bool {
    let pids: Vec<u32> =
        process_table().into_iter().filter(|(_, p)| p.exe.eq_ignore_ascii_case(exe)).map(|(pid, _)| pid).collect();
    top_windows().into_iter().find(|(_, owner, _)| pids.contains(owner)).is_some_and(|(h, _, _)| bring_forward(h))
}

/// A program on %PATH% (`.exe`, `.cmd`, `.bat`, or a bare name).
pub fn find_on_path(stem: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for ext in ["exe", "cmd", "bat"] {
            let p = dir.join(format!("{stem}.{ext}"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Windows Terminal's `wt.exe`, on %PATH% or as the Store app alias.
pub fn windows_terminal() -> Option<PathBuf> {
    find_on_path("wt").or_else(|| {
        let alias =
            PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Microsoft").join("WindowsApps").join("wt.exe");
        std::fs::symlink_metadata(&alias).is_ok().then_some(alias)
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn our_own_sid_is_readable() {
        let sid = super::current_user_sid().expect("sid");
        assert!(sid.starts_with("S-1-"), "{sid}");
    }

    #[test]
    fn our_own_ancestors_are_found() {
        assert!(!super::process_ancestors(std::process::id()).is_empty());
    }
}
