//! API keys live in the Windows Credential Manager (per user, never on disk in
//! Whisker's own files, never in settings.json). Only known names are stored.

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Security::Credentials::{
    CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
};

pub const ANTHROPIC: &str = "anthropic-api-key";
pub const OPENAI: &str = "openai-api-key";
pub const GOOGLE: &str = "google-api-key";
pub const OPENROUTER: &str = "openrouter-api-key";
pub const DEEPSEEK: &str = "deepseek-api-key";
/// The Shelf relay's access key (comes with an invite).
pub const SHELF: &str = "shelf-access-key";

const KNOWN: &[&str] = &[ANTHROPIC, OPENAI, GOOGLE, OPENROUTER, DEEPSEEK, SHELF];

fn target(key: &str) -> Option<Vec<u16>> {
    KNOWN.contains(&key).then(|| format!("Whisker/{key}").encode_utf16().chain(Some(0)).collect())
}

pub fn get(key: &str) -> Option<String> {
    let name = target(key)?;
    unsafe {
        let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
        CredReadW(PCWSTR(name.as_ptr()), CRED_TYPE_GENERIC, None, &mut cred).ok()?;
        let c = &*cred;
        let bytes = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize).to_vec();
        CredFree(cred as *const _);
        String::from_utf8(bytes).ok().filter(|s| !s.is_empty())
    }
}

pub fn present(key: &str) -> bool {
    get(key).is_some()
}

/// Stores `value`; an empty value removes the key.
pub fn set(key: &str, value: &str) -> Result<(), String> {
    let mut name = target(key).ok_or_else(|| format!("unknown key {key}"))?;
    let value = value.trim();
    unsafe {
        if value.is_empty() {
            let _ = CredDeleteW(PCWSTR(name.as_ptr()), CRED_TYPE_GENERIC, None);
            return Ok(());
        }
        let mut blob = value.as_bytes().to_vec();
        let cred = CREDENTIALW {
            Flags: CRED_FLAGS(0),
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(name.as_mut_ptr()),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        CredWriteW(&cred, 0).map_err(|e| e.message().to_string())
    }
}
