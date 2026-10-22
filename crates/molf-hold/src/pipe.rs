//! The named pipe between a holder and its daemon on Windows
//! (spec/windows.md WIN9a): `\\.\pipe\molf-<user's SID>-<name>`,
//! whose DACL lets in this user and nobody else — whoever connects gets the
//! terminal — and no client from another machine.
//!
//! Both ends are opened for overlapped I/O. A pipe handle opened for
//! synchronous I/O lets one call at a time through it: a read that waits for
//! the holder's output would hold back every write of input behind it, and
//! the daemon reads and writes one pipe from two threads.

use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use windows_sys::Win32::{
    Foundation::{
        ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_OPERATION_ABORTED, ERROR_PIPE_BUSY,
        ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE,
        INVALID_HANDLE_VALUE, LocalFree, WAIT_TIMEOUT,
    },
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
        },
        GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile,
        SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
    },
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
            PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, PeekNamedPipe, WaitNamedPipeW,
        },
        Threading::{CreateEventW, GetCurrentProcess, INFINITE, OpenProcessToken, WaitForSingleObject},
    },
};

use crate::win::{Handle, wide};

/// What a pipe's buffers hold each way.
const BUFFER: u32 = 64 * 1024;

/// One end of a pipe. Reads and writes may come from different threads at
/// once; `cancel` ends both.
pub struct Pipe {
    handle: Handle,
    /// Ended on purpose: what is pending returns, and what comes reads as
    /// the end.
    cancelled: AtomicBool,
}

impl Pipe {
    /// Up to `buffer.len()` bytes: `Some(0)` is the other end gone, `None`
    /// nothing within `timeout`.
    pub fn read(&self, buffer: &mut [u8], timeout: Option<Duration>) -> io::Result<Option<usize>> {
        if self.cancelled.load(Ordering::SeqCst) {
            return Ok(Some(0));
        }
        let len = buffer.len().min(u32::MAX as usize) as u32;
        let result = self.overlapped(timeout, |overlapped| {
            // SAFETY: the buffer outlives the call: `overlapped` waits for
            // the operation's end, cancelled or not, before it returns.
            unsafe { ReadFile(self.handle.raw(), buffer.as_mut_ptr(), len, std::ptr::null_mut(), overlapped) }
        });
        match result {
            Ok(Some(count)) => Ok(Some(count as usize)),
            Ok(None) if self.cancelled.load(Ordering::SeqCst) => Ok(Some(0)),
            Ok(None) => Ok(None),
            Err(error) if is_end(&error) || self.cancelled.load(Ordering::SeqCst) => Ok(Some(0)),
            Err(error) => Err(error),
        }
    }

    pub fn write_all(&self, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            if self.cancelled.load(Ordering::SeqCst) {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            let len = bytes.len().min(u32::MAX as usize) as u32;
            let written = self.overlapped(None, |overlapped| {
                // SAFETY: as in `read`.
                unsafe { WriteFile(self.handle.raw(), bytes.as_ptr(), len, std::ptr::null_mut(), overlapped) }
            })?;
            match written {
                Some(0) | None => return Err(io::ErrorKind::BrokenPipe.into()),
                Some(count) => bytes = &bytes[count as usize..],
            }
        }
        Ok(())
    }

    /// Ends what this end has pending and everything after: the reader on
    /// another thread sees the end. The handle itself closes with the last
    /// owner, which may still be in a call on it.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        // SAFETY: a handle we own; NULL cancels every operation on it.
        unsafe { CancelIoEx(self.handle.raw(), std::ptr::null()) };
    }

    /// One overlapped call, waited for: `Some(bytes)`, or `None` when it
    /// did not end within `timeout` and was cancelled.
    fn overlapped(
        &self,
        timeout: Option<Duration>,
        call: impl FnOnce(*mut OVERLAPPED) -> windows_sys::core::BOOL,
    ) -> io::Result<Option<u32>> {
        // SAFETY: an unnamed manual-reset event, owned right after.
        let event = Handle::checked(unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) })?;
        // SAFETY: zeroed is the documented initial state.
        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        overlapped.hEvent = event.raw();
        let mut timed_out = false;
        if call(&mut overlapped) == 0 {
            // SAFETY: reads the calling thread's last error.
            let error = unsafe { GetLastError() };
            if error != ERROR_IO_PENDING {
                return Err(io::Error::from_raw_os_error(error as i32));
            }
            let wait = timeout.map_or(INFINITE, |t| t.as_millis().min(u128::from(INFINITE - 1)) as u32);
            // SAFETY: our event.
            if unsafe { WaitForSingleObject(event.raw(), wait) } == WAIT_TIMEOUT {
                // SAFETY: this very operation, whose end is waited for below.
                unsafe { CancelIoEx(self.handle.raw(), &overlapped) };
                timed_out = true;
            }
        }
        let mut count = 0u32;
        // SAFETY: the operation started above; waits for it to end.
        if unsafe { GetOverlappedResult(self.handle.raw(), &overlapped, &mut count, 1) } == 0 {
            // SAFETY: as above.
            let error = unsafe { GetLastError() };
            if error == ERROR_OPERATION_ABORTED && (timed_out || self.cancelled.load(Ordering::SeqCst)) {
                return Ok(None);
            }
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        Ok(Some(count))
    }
}

/// The errors that mean the other end went away.
fn is_end(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error().map(|code| code as u32),
        Some(ERROR_BROKEN_PIPE | ERROR_NO_DATA | ERROR_PIPE_NOT_CONNECTED)
    )
}

/// `\\.\pipe\molf-<SID>-<name>`: the user's SID, so that another user's
/// process has no name of ours to take first; the holder's random name
/// (`crate::new_name`), the same as its marker's in `runtime\h`.
pub fn name(name: &str) -> io::Result<String> {
    Ok(format!(r"\\.\pipe\molf-{}-{name}", user_sid()?))
}

/// The SID of the user this process runs as, as text (`S-1-5-21-…`).
pub fn user_sid() -> io::Result<String> {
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

/// A security descriptor that allows this user everything and everyone else
/// nothing: `D:P(A;;GA;;;<SID>)`, protected from inheriting anything.
struct OnlyMe(PSECURITY_DESCRIPTOR);

// SAFETY: a block of memory only read after it is made, by whichever thread
// makes the next instance.
unsafe impl Send for OnlyMe {}
unsafe impl Sync for OnlyMe {}

impl OnlyMe {
    fn new() -> io::Result<Self> {
        let sddl = wide(format!("D:P(A;;GA;;;{})", user_sid()?));
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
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
}

impl Drop for OnlyMe {
    fn drop(&mut self) {
        // SAFETY: allocated by the conversion for us.
        unsafe { LocalFree(self.0) };
    }
}

/// The holder's end: instances of one name, each waiting for a daemon.
pub struct Server {
    name: Vec<u16>,
    descriptor: OnlyMe,
}

impl Server {
    pub fn new(name: &str) -> io::Result<Self> {
        Ok(Self { name: wide(name), descriptor: OnlyMe::new()? })
    }

    /// A new instance. The first is made with `FIRST_PIPE_INSTANCE`: if the
    /// name exists already, somebody else made it, and the holder does not
    /// listen behind them.
    pub fn instance(&self, first: bool) -> io::Result<Pipe> {
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.descriptor.0,
            bInheritHandle: 0,
        };
        let mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
        // SAFETY: a NUL-terminated name and attributes that outlive the call.
        let raw = unsafe {
            CreateNamedPipeW(
                self.name.as_ptr(),
                mode,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                BUFFER,
                BUFFER,
                0,
                &attributes,
            )
        };
        Ok(Pipe { handle: Handle::checked(raw)?, cancelled: AtomicBool::new(false) })
    }
}

impl Pipe {
    /// Waits for a client on an instance of a server.
    pub fn accept(&self) -> io::Result<()> {
        // A client that came between the instance and this call is
        // connected already: ERROR_PIPE_CONNECTED, which is success.
        match self.overlapped(None, |overlapped| {
            // SAFETY: an instance we made, overlapped as `overlapped` waits.
            unsafe { ConnectNamedPipe(self.handle.raw(), overlapped) }
        }) {
            Ok(_) => Ok(()),
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_CONNECTED as i32) => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// The daemon's end. Who serves it is the caller's to check
    /// (`peer::is_own_user_server`): the name is random, the user is what
    /// says the holder is ours.
    pub fn open(name: &str, timeout: Duration) -> io::Result<Pipe> {
        if !name.starts_with(r"\\.\pipe\molf-") {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("not a holder's pipe: {name:?}")));
        }
        let wide_name = wide(name);
        let deadline = std::time::Instant::now() + timeout;
        let pipe = loop {
            // SAFETY: a NUL-terminated name; the handle is owned right after.
            // Identification only: the holder learns who connects, and may
            // not act as them.
            let raw = unsafe {
                CreateFileW(
                    wide_name.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    std::ptr::null_mut(),
                )
            };
            if raw != INVALID_HANDLE_VALUE {
                break Pipe { handle: Handle(raw), cancelled: AtomicBool::new(false) };
            }
            // SAFETY: reads the calling thread's last error.
            let error = unsafe { GetLastError() };
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            // Every instance taken: the holder makes the next one at once.
            if error != ERROR_PIPE_BUSY || left.is_zero() {
                return Err(io::Error::from_raw_os_error(error as i32));
            }
            // SAFETY: a NUL-terminated name.
            unsafe { WaitNamedPipeW(wide_name.as_ptr(), left.as_millis().clamp(1, 5000) as u32) };
        };
        Ok(pipe)
    }

    /// Bytes that have arrived and nobody has read yet: what a holder waits
    /// for to be read before it lets a connection go for the next one.
    pub fn unread(&self) -> io::Result<u32> {
        let mut available = 0u32;
        // SAFETY: a pipe we own; only the count is asked for.
        let ok = unsafe {
            PeekNamedPipe(
                self.handle.raw(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                &mut available,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(available)
    }

    /// The raw handle: for `peer`, and for a test that plays a holder.
    pub fn raw(&self) -> HANDLE {
        self.handle.raw()
    }
}
