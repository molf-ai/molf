//! The small pieces of Win32 every Windows path of molf uses: wide strings,
//! an owned handle, the known folders, a command line, another process
//! looked into (`inspect`). Doing things to processes is `crate::process`.

use std::{
    ffi::{OsStr, OsString},
    io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};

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

/// The SID of the user this process runs as, as text (`S-1-5-21-…`): in
/// the names of what molf makes in `Global\`, so that another user's
/// process has no name of ours to take first. The same as `molf-hold`'s
/// (`pipe::user_sid`), which keeps to the system's own interface alone.
pub fn user_sid() -> io::Result<String> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{Authorization::ConvertSidToStringSidW, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    let mut token = std::ptr::null_mut();
    // SAFETY: our own process's token, owned right after.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = Handle(token);
    let mut needed = 0u32;
    // SAFETY: the first call only reports the size.
    unsafe { GetTokenInformation(token.raw(), TokenUser, std::ptr::null_mut(), 0, &mut needed) };
    // u64s, for the alignment TOKEN_USER needs.
    let mut buffer = vec![0u64; (needed as usize).div_ceil(8).max(1)];
    // SAFETY: a buffer of at least the size asked for.
    if unsafe { GetTokenInformation(token.raw(), TokenUser, buffer.as_mut_ptr().cast(), needed, &mut needed) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: filled by the call as a TOKEN_USER.
    let user = unsafe { &*(buffer.as_ptr() as *const TOKEN_USER) };
    let mut text: windows_sys::core::PWSTR = std::ptr::null_mut();
    // SAFETY: a SID inside the buffer; the string is ours to free.
    if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a NUL-terminated string the call allocated.
    let sid = unsafe {
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        sid
    };
    Ok(sid)
}

/// A security descriptor that allows this user everything and everyone
/// else nothing: `D:P(A;;GA;;;<SID>)`, protected from inheriting anything.
pub struct OnlyMe(windows_sys::Win32::Security::PSECURITY_DESCRIPTOR);

impl OnlyMe {
    pub fn new() -> io::Result<Self> {
        use windows_sys::Win32::Security::Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
        };
        let sddl = wide(format!("D:P(A;;GA;;;{})", user_sid()?));
        let mut descriptor = std::ptr::null_mut();
        // SAFETY: a NUL-terminated string; the descriptor is ours to free.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(descriptor))
    }

    /// For a `Create…W` call: lives as long as `self`.
    pub fn attributes(&self) -> windows_sys::Win32::Security::SECURITY_ATTRIBUTES {
        windows_sys::Win32::Security::SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<windows_sys::Win32::Security::SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        }
    }
}

impl Drop for OnlyMe {
    fn drop(&mut self) {
        // SAFETY: allocated by the conversion for us.
        unsafe { windows_sys::Win32::Foundation::LocalFree(self.0) };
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

/// One argument as the C runtime's command-line parser reads it back
/// (`CommandLineToArgvW`): quoted when it holds a space, a tab or a quote or
/// is empty; backslashes doubled only before a quote.
pub fn quote(arg: &OsStr) -> Vec<u16> {
    let units: Vec<u16> = arg.encode_wide().collect();
    let plain = !units.is_empty() && !units.iter().any(|&c| c == ' ' as u16 || c == '\t' as u16 || c == '"' as u16);
    if plain {
        return units;
    }
    let mut out = vec!['"' as u16];
    let mut backslashes = 0usize;
    for &c in &units {
        if c == '\\' as u16 {
            backslashes += 1;
            continue;
        }
        if c == '"' as u16 {
            out.extend(std::iter::repeat_n('\\' as u16, backslashes * 2 + 1));
        } else {
            out.extend(std::iter::repeat_n('\\' as u16, backslashes));
        }
        backslashes = 0;
        out.push(c);
    }
    out.extend(std::iter::repeat_n('\\' as u16, backslashes * 2));
    out.push('"' as u16);
    out
}

/// A whole command line, NUL-terminated, for CreateProcessW.
pub fn command_line<S: AsRef<OsStr>>(program: &OsStr, args: impl IntoIterator<Item = S>) -> Vec<u16> {
    let mut line = quote(program);
    for arg in args {
        line.push(' ' as u16);
        line.extend(quote(arg.as_ref()));
    }
    line.push(0);
    line
}

/// The 8.3 form of `path`, when the volume keeps one: a path with no space
/// in it, for a program that would split a long one.
pub fn short_path(path: &std::path::Path) -> Option<PathBuf> {
    let long = wide(path);
    let mut buffer = vec![0u16; 1024];
    // SAFETY: a NUL-terminated input and a buffer of the length given.
    let len = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetShortPathNameW(
            long.as_ptr(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
        )
    } as usize;
    (len > 0 && len < buffer.len()).then(|| OsString::from_wide(&buffer[..len]).into())
}

pub mod inspect;
