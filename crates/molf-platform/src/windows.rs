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

/// Starts `program` on its own, the way the daemon must start (A1, DM5):
/// no console, a process group of its own, out of the starter's job —
/// Windows Terminal and VS Code put what they start in one, and a job that
/// ends kills what is in it — and with no handle of the starter's: not its
/// standard ones (an ssh session's pipes, kept open, keep the session), not
/// any it made inheritable. A job that forbids leaving it is said in the
/// log, and the program is started inside it rather than not at all.
/// Returns the new pid.
pub fn spawn_detached(program: &std::path::Path, args: &[String]) -> io::Result<u32> {
    use windows_sys::Win32::{
        Foundation::ERROR_ACCESS_DENIED,
        System::Threading::{
            CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CreateProcessW, DETACHED_PROCESS, PROCESS_INFORMATION,
            STARTF_USESTDHANDLES, STARTUPINFOW,
        },
    };
    let application = wide(program);
    let mut flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB;
    loop {
        let mut line = command_line(program.as_os_str(), args);
        let mut info: STARTUPINFOW = unsafe { std::mem::zeroed() };
        info.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        info.dwFlags = STARTF_USESTDHANDLES;
        let mut started: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: NUL-terminated buffers that outlive the call; no handle is
        // inherited.
        let ok = unsafe {
            CreateProcessW(
                application.as_ptr(),
                line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                flags,
                std::ptr::null(),
                std::ptr::null(),
                &info,
                &mut started,
            )
        };
        if ok != 0 {
            // SAFETY: both handles are ours and not needed.
            unsafe {
                CloseHandle(started.hThread);
                CloseHandle(started.hProcess);
            }
            return Ok(started.dwProcessId);
        }
        // SAFETY: reads the calling thread's last error.
        let error = unsafe { GetLastError() };
        if error == ERROR_ACCESS_DENIED && flags & CREATE_BREAKAWAY_FROM_JOB != 0 {
            tracing::warn!(
                program = %program.display(),
                "the starter's job forbids leaving it; started inside it, and it ends with the job"
            );
            flags &= !CREATE_BREAKAWAY_FROM_JOB;
            continue;
        }
        return Err(io::Error::from_raw_os_error(error as i32));
    }
}

/// An event other processes can set by name to ask this one to leave — the
/// daemon's and the tray's SIGTERM on Windows (D242). `Global\`, so that a
/// process of another Terminal Services session of the same user — an ssh
/// session asking the desktop's daemon — reaches it; an event there needs no
/// privilege, and its default DACL lets in this user only.
pub struct LeaveEvent(Handle);

impl LeaveEvent {
    pub fn name(role: &str, pid: u32) -> String {
        format!("Global\\molf-{role}-{pid}-leave")
    }

    /// The event of this process in `role`.
    pub fn create(role: &str) -> io::Result<Self> {
        use windows_sys::Win32::System::Threading::CreateEventW;
        let name = wide(Self::name(role, std::process::id()));
        // SAFETY: a NUL-terminated name; manual reset, not set.
        Handle::checked(unsafe { CreateEventW(std::ptr::null(), 1, 0, name.as_ptr()) }).map(Self)
    }

    /// Blocks until somebody sets it.
    pub fn wait(&self) {
        use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};
        // SAFETY: an event handle we own.
        unsafe { WaitForSingleObject(self.0.raw(), INFINITE) };
    }

    /// Sets the event of process `pid` in `role`. `Ok(false)` when it has
    /// none.
    pub fn set(role: &str, pid: u32) -> io::Result<bool> {
        use windows_sys::Win32::System::Threading::{EVENT_MODIFY_STATE, OpenEventW, SetEvent};
        let name = wide(Self::name(role, pid));
        // SAFETY: a NUL-terminated name; the handle is owned right after.
        let raw = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) };
        if raw.is_null() {
            return Ok(false);
        }
        let event = Handle(raw);
        // SAFETY: an event handle we own.
        if unsafe { SetEvent(event.raw()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(true)
    }
}

/// Ends process `pid` outright: the last resort, for one that has no
/// leave event.
pub fn terminate(pid: u32) -> io::Result<()> {
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
    // SAFETY: a plain call; the handle is owned right after.
    let process = Handle::checked(unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) })?;
    // SAFETY: a process handle we own.
    if unsafe { TerminateProcess(process.raw(), 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// `command` starts without a console window of its own. A console
/// program started by one that has no console — the window, the daemon —
/// gets a new one, which Windows Terminal shows and brings to the front:
/// an empty terminal per `ssh`, taking the keyboard from molf's window.
pub fn without_console(command: &mut std::process::Command) {
    use std::os::windows::process::CommandExt as _;
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
}

pub mod process;

#[cfg(test)]
mod tests {
    //! What a detached start does inside a job like the ones Windows
    //! Terminal and VS Code put what they start in: one that ends everything
    //! in it when its last handle goes. The start happens in a child of the
    //! test placed in such a job — the test itself would end with it.

    use std::{
        path::{Path, PathBuf},
        time::{Duration, Instant},
    };

    use windows_sys::Win32::System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectExtendedLimitInformation, SetInformationJobObject,
        },
        Threading::GetCurrentProcess,
    };

    use super::*;

    fn kill_on_close_job(breakaway: bool) -> Handle {
        // SAFETY: an anonymous job, owned right after.
        let job = Handle::checked(unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) }).unwrap();
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | if breakaway { JOB_OBJECT_LIMIT_BREAKAWAY_OK } else { 0 };
        // SAFETY: the job's limits, of the size given.
        let set = unsafe {
            SetInformationJobObject(
                job.raw(),
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        assert_ne!(set, 0, "{}", io::Error::last_os_error());
        job
    }

    /// `starter` below, run in `job`; the pid of the `ping` it started
    /// detached.
    fn detached_from(job: &Handle, report: &Path) -> u32 {
        use std::os::windows::io::AsRawHandle;
        let me = std::env::current_exe().unwrap();
        let mut child = std::process::Command::new(me)
            .args(["--ignored", "--exact", "windows::tests::starter"])
            .arg(report)
            .spawn()
            .unwrap();
        // SAFETY: the child's handle, open while `child` lives.
        assert_ne!(unsafe { AssignProcessToJobObject(job.raw(), child.as_raw_handle()) }, 0);
        assert!(child.wait().unwrap().success(), "the starter failed");
        std::fs::read_to_string(report).unwrap().trim().parse().unwrap()
    }

    fn gone_within(pid: u32, within: Duration) -> bool {
        let deadline = Instant::now() + within;
        while Instant::now() < deadline {
            if !process_alive(pid) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    fn report(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("molf-detached-{name}-{}.txt", std::process::id()))
    }

    #[test]
    fn a_detached_start_leaves_a_job_that_lets_it() {
        let job = kill_on_close_job(true);
        let report = report("leaves");
        let pid = detached_from(&job, &report);
        drop(job);
        assert!(!gone_within(pid, Duration::from_secs(1)), "the daemon ended with the starter's job");
        let _ = terminate(pid);
        let _ = std::fs::remove_file(report);
    }

    /// The fallback: started inside, said in the log, and gone with the job.
    #[test]
    fn a_job_that_forbids_leaving_takes_the_start_with_it() {
        let job = kill_on_close_job(false);
        let report = report("stays");
        let pid = detached_from(&job, &report);
        assert!(process_alive(pid), "started all the same");
        drop(job);
        assert!(gone_within(pid, Duration::from_secs(5)), "outlived a job it could not leave");
        let _ = std::fs::remove_file(report);
    }

    /// The other half of the two above: waits to be put in the job, starts
    /// `ping` detached and writes its pid where the last argument says.
    #[test]
    #[ignore = "run by the tests above, inside a job"]
    fn starter() {
        let report = std::env::args().next_back().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let mut inside = 0;
            // SAFETY: this process's own pseudo handle; any job.
            unsafe { IsProcessInJob(GetCurrentProcess(), std::ptr::null_mut(), &mut inside) };
            if inside != 0 {
                break;
            }
            assert!(Instant::now() < deadline, "never put in a job");
            std::thread::sleep(Duration::from_millis(10));
        }
        let windows = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        let ping = windows.join("System32").join("PING.EXE");
        let pid = spawn_detached(&ping, &["-n".into(), "30".into(), "127.0.0.1".into()]).unwrap();
        std::fs::write(report, pid.to_string()).unwrap();
    }
}
