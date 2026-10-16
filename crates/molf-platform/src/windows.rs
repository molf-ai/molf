//! The small pieces of Win32 every Windows path of molf uses: wide strings,
//! an owned handle, the known folders, a process asked about by pid.

use std::{
    ffi::{OsStr, OsString},
    io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
};

use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ACCESS_DENIED, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_TIMEOUT},
    System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject},
};

/// `text` as a NUL-terminated UTF-16 string, for a `PCWSTR`.
pub fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

/// A UTF-16 buffer up to its first NUL, back into an `OsString`.
pub fn from_wide(buffer: &[u16]) -> OsString {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    OsString::from_wide(&buffer[..end])
}

/// A handle closed on drop.
#[derive(Debug)]
pub struct Handle(pub HANDLE);

// SAFETY: a kernel handle is a number any thread of the process may use.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Handle {
    /// `raw` from a call that returns null or `INVALID_HANDLE_VALUE` on
    /// failure, with the error it left.
    pub fn checked(raw: HANDLE) -> io::Result<Self> {
        if raw.is_null() || raw == INVALID_HANDLE_VALUE { Err(io::Error::last_os_error()) } else { Ok(Self(raw)) }
    }

    pub fn raw(&self) -> HANDLE {
        self.0
    }

    /// The handle, no longer closed on drop: for a `File` to own.
    pub fn into_raw(self) -> HANDLE {
        let raw = self.0;
        std::mem::forget(self);
        raw
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: the handle is ours and closed once.
            unsafe { CloseHandle(self.0) };
        }
    }
}

/// A known folder — `FOLDERID_RoamingAppData`, `FOLDERID_LocalAppData`,
/// `FOLDERID_Profile` — from the shell rather than from `%APPDATA%` and its
/// kin: the environment of a process says what its starter put there, and
/// the daemon, the window and an ssh session must agree (D207).
pub fn known_folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    use windows_sys::Win32::{System::Com::CoTaskMemFree, UI::Shell::SHGetKnownFolderPath};
    let mut path: windows_sys::core::PWSTR = std::ptr::null_mut();
    // SAFETY: the out pointer is ours; the shell allocates and we free.
    let rc = unsafe { SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut path) };
    if rc != 0 || path.is_null() {
        return None;
    }
    // SAFETY: a NUL-terminated string the call returned.
    let len = unsafe { (0..).take_while(|&i| *path.add(i) != 0).count() };
    let folder = OsString::from_wide(unsafe { std::slice::from_raw_parts(path, len) });
    // SAFETY: allocated by the shell for us.
    unsafe { CoTaskMemFree(path.cast()) };
    Some(PathBuf::from(folder))
}

/// Whether process `pid` exists. A process of another user that we may not
/// open exists too.
pub fn process_alive(pid: u32) -> bool {
    // SAFETY: a plain call; the handle is owned right after.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, pid) };
    if raw.is_null() {
        // SAFETY: reads the calling thread's last error.
        return unsafe { GetLastError() } == ERROR_ACCESS_DENIED;
    }
    let process = Handle(raw);
    // An exited process stays openable while anybody holds a handle to it;
    // signalled is gone.
    // SAFETY: a handle we own, a zero timeout.
    unsafe { WaitForSingleObject(process.raw(), 0) == WAIT_TIMEOUT }
}

pub mod process;
