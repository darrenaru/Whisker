//! Windows' own Open dialog (IFileOpenDialog), several files at once. It is
//! modal, so it runs on its own thread and never blocks the island.

use std::path::PathBuf;

use windows::core::PCWSTR;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, SIGDN_FILESYSPATH};

/// Shows the dialog and blocks until it closes; empty when cancelled.
pub fn pick_files(title: &str) -> Vec<PathBuf> {
    let title: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
    let mut out = Vec::new();
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        if let Ok(dialog) = CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_ALL) {
            if let Ok(opts) = dialog.GetOptions() {
                let _ = dialog.SetOptions(opts | FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM);
            }
            let _ = dialog.SetTitle(PCWSTR(title.as_ptr()));
            if dialog.Show(None).is_ok() {
                if let Ok(items) = dialog.GetResults() {
                    for i in 0..items.GetCount().unwrap_or(0) {
                        let Ok(item) = items.GetItemAt(i) else { continue };
                        let Ok(name) = item.GetDisplayName(SIGDN_FILESYSPATH) else { continue };
                        if let Ok(s) = name.to_string() {
                            out.push(PathBuf::from(s));
                        }
                        CoTaskMemFree(Some(name.0 as _));
                    }
                }
            }
        }
        if init {
            CoUninitialize();
        }
    }
    out
}
