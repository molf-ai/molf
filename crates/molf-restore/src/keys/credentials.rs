//! The key in the Windows Credential Manager, as a generic credential: the
//! system keeps it under DPAPI with the person's logon, so it is never
//! locked while they are signed in.
//!
//! Not verified on Windows: written against `windows-sys` 0.61 and the
//! documented `CredReadW`/`CredWriteW` contract (ERROR_NOT_FOUND when there
//! is no such credential).

use std::io;

use windows_sys::Win32::Foundation::ERROR_NOT_FOUND;
use windows_sys::Win32::Security::Credentials::{
    CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW, CredWriteW,
};

use super::{Key, KeyStore, Lookup};

const TARGET: &str = "molf/session-output";
const USER: &str = "molf";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

pub struct CredentialManager {
    label: String,
}

impl CredentialManager {
    pub fn new(label: String) -> Self {
        Self { label }
    }
}

impl KeyStore for CredentialManager {
    fn lookup(&self) -> Lookup {
        let target = wide(TARGET);
        let mut credential: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: `target` is NUL-terminated and outlives the call; on
        // success the credential is ours until `CredFree`.
        if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) } == 0 {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
                Lookup::NoItem
            } else {
                Lookup::Failed(format!("the Credential Manager failed: {error}"))
            };
        }
        // SAFETY: a successful read points at a credential whose blob is
        // `CredentialBlobSize` bytes (or null when empty).
        let found = unsafe {
            let blob = &*credential;
            let bytes = if blob.CredentialBlob.is_null() {
                &[][..]
            } else {
                std::slice::from_raw_parts(blob.CredentialBlob, blob.CredentialBlobSize as usize)
            };
            match Key::from_bytes(bytes) {
                Some(key) => Lookup::Found(key),
                None => Lookup::Failed(format!("the credential is not a key ({} bytes)", bytes.len())),
            }
        };
        unsafe { CredFree(credential as *const _) };
        found
    }

    fn create(&self, key: &Key) -> Result<(), String> {
        let mut target = wide(TARGET);
        let mut comment = wide(&self.label);
        let mut user = wide(USER);
        let mut blob = key.as_bytes().to_vec();
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            Comment: comment.as_mut_ptr(),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: user.as_mut_ptr(),
            ..Default::default()
        };
        // SAFETY: every pointer in `credential` points into a buffer that
        // lives until the end of this function.
        let written = unsafe { CredWriteW(&credential, 0) } != 0;
        blob.fill(0);
        if written { Ok(()) } else { Err(format!("the Credential Manager failed: {}", io::Error::last_os_error())) }
    }

    /// DPAPI does not lock.
    fn unlock(&self) -> Result<(), String> {
        Ok(())
    }
}
