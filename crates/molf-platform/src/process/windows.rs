use std::{
    io,
    os::windows::io::{AsRawHandle, IntoRawHandle},
    path::Path,
    process::{Child, Command, ExitStatus},
};

use windows_sys::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, GetLastError, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    System::Threading::{
        CreateEventW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, SetEvent, TerminateProcess, WaitForMultipleObjects,
        WaitForSingleObject,
    },
};

use crate::windows::{Handle, command_line, wide};

pub fn alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: a plain call; the handle is owned right after.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, pid) };
    if raw.is_null() {
        // A process of another user that we may not open exists too.
        // SAFETY: reads the calling thread's last error.
        return unsafe { GetLastError() } == ERROR_ACCESS_DENIED;
    }
    let process = Handle(raw);
    // An exited process stays openable while anybody holds a handle to it;
    // signalled is gone.
    // SAFETY: a handle we own, a zero timeout.
    unsafe { WaitForSingleObject(process.raw(), 0) == WAIT_TIMEOUT }
}

pub fn kill(pid: u32) -> io::Result<()> {
    // SAFETY: a plain call; the handle is owned right after.
    let process = Handle::checked(unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) })?;
    // SAFETY: a process handle we own.
    if unsafe { TerminateProcess(process.raw(), 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The leave event of process `pid` in `role`:
/// `Global\molf-<SID>-<role>-<pid>-leave`. `Global\`, so that a process of
/// another Terminal Services session of the same user — an ssh session
/// asking the desktop's daemon — reaches it; the user's SID in the name and
/// an owner-only DACL on it, so that another user can neither take the name
/// first nor set it (D312).
fn event_name(role: &str, pid: u32, what: &str) -> io::Result<Vec<u16>> {
    Ok(wide(format!("Global\\molf-{}-{role}-{pid}-{what}", crate::windows::user_sid()?)))
}

/// Makes this process's event `what` of `role`: auto-reset, so that each
/// `SetEvent` wakes one wait once. A name that exists already is somebody
/// else's — another process got there first, or a pid reused while its
/// owner's handle lives — and is refused rather than shared.
fn own_event(role: &str, what: &str) -> io::Result<Handle> {
    let name = event_name(role, std::process::id(), what)?;
    let only_me = crate::windows::OnlyMe::new()?;
    let attributes = only_me.attributes();
    // SAFETY: a NUL-terminated name and attributes that outlive the call.
    let event = Handle::checked(unsafe { CreateEventW(&attributes, 0, 0, name.as_ptr()) })?;
    // SAFETY: reads the calling thread's last error, set by the call above.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("the {role} {what} event exists already")));
    }
    Ok(event)
}

/// Sets event `what` of process `pid` in `role`.
fn set_event(role: &str, pid: u32, what: &str) -> io::Result<()> {
    let name = event_name(role, pid, what)?;
    // SAFETY: a NUL-terminated name; the handle is owned right after.
    let event = Handle::checked(unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) })?;
    // SAFETY: an event handle we own.
    if unsafe { SetEvent(event.raw()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn restart(role: &str, pid: u32) -> io::Result<()> {
    set_event(role, pid, "restart")
}

pub fn leave(role: &str, pid: u32) -> io::Result<()> {
    match set_event(role, pid, "leave") {
        Err(error) if error.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) => {
            tracing::warn!(role, pid, "no leave event; terminating it");
            kill(pid)
        }
        other => other,
    }
}

pub fn on_leave(role: &str, asked: impl FnOnce() + Send + 'static) -> io::Result<()> {
    let event = own_event(role, "leave")?;
    std::thread::Builder::new().name("leave".into()).spawn(move || {
        // SAFETY: an event handle we own.
        unsafe { WaitForSingleObject(event.raw(), INFINITE) };
        asked();
    })?;
    Ok(())
}

/// The leave and restart events, waited for with the child's handle.
pub struct Asks {
    leave: Handle,
    restart: Handle,
}

impl Asks {
    pub fn install(role: &str) -> io::Result<Self> {
        Ok(Self { leave: own_event(role, "leave")?, restart: own_event(role, "restart")? })
    }

    pub fn wait(&self, child: Option<&Child>, timeout: Option<std::time::Duration>) -> super::Asked {
        let mut handles = vec![self.leave.raw(), self.restart.raw()];
        if let Some(child) = child {
            handles.push(child.as_raw_handle());
        }
        let millis = timeout.map_or(INFINITE, |left| left.as_millis().min(u128::from(INFINITE - 1)) as u32);
        // SAFETY: handles that live across the call; any one wakes it.
        let woke = unsafe { WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, millis) };
        // Only the lowest signalled one is reset by the wait: an event set
        // beside it is found by the next.
        super::Asked { leave: woke == WAIT_OBJECT_0, restart: woke == WAIT_OBJECT_0 + 1 }
    }
}

pub fn on_input_closed(closed: impl FnOnce() + Send + 'static) {
    use windows_sys::Win32::{
        Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType},
        System::{
            Console::{GetStdHandle, STD_INPUT_HANDLE},
            Pipes::PeekNamedPipe,
        },
    };
    let _ = std::thread::Builder::new().name("input-closed".into()).spawn(move || {
        // SAFETY: the process's own standard input, never closed here.
        let input = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        // Peeking anything but a pipe says nothing about a hang-up.
        if unsafe { GetFileType(input) } != FILE_TYPE_PIPE {
            return;
        }
        loop {
            let mut waiting = 0u32;
            // SAFETY: no buffer, only the count of what waits.
            let ok = unsafe {
                PeekNamedPipe(input, std::ptr::null_mut(), 0, std::ptr::null_mut(), &mut waiting, std::ptr::null_mut())
            };
            if ok == 0 {
                closed();
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    });
}

pub fn wait_without_reaping(child: &Child) {
    // SAFETY: the child's own handle, open while `child` lives.
    unsafe { WaitForSingleObject(child.as_raw_handle(), INFINITE) };
}

pub fn no_console(command: &mut Command) {
    use std::os::windows::process::CommandExt as _;
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
}

pub fn failure() -> ExitStatus {
    <ExitStatus as std::os::windows::process::ExitStatusExt>::from_raw(1)
}

/// A job that ends what is in it when its last handle goes; `None` when the
/// system gave none, and then the child alone is ended.
pub struct Group {
    job: Option<Handle>,
    child: Handle,
}

impl Group {
    pub fn prepare(_command: &mut Command) {}

    pub fn of(child: &Child) -> Self {
        use windows_sys::Win32::{
            Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE},
            System::{
                JobObjects::{
                    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
                },
                Threading::GetCurrentProcess,
            },
        };
        // Its own copy of the child's handle, for `kill` without a job.
        let mut copy: HANDLE = std::ptr::null_mut();
        // SAFETY: duplicating a handle of ours within this process.
        unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                child.as_raw_handle(),
                GetCurrentProcess(),
                &mut copy,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        };
        // SAFETY: plain calls on a handle we create and own.
        let job = unsafe {
            Handle::checked(CreateJobObjectW(std::ptr::null(), std::ptr::null())).ok().filter(|job| {
                let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                SetInformationJobObject(
                    job.raw(),
                    JobObjectExtendedLimitInformation,
                    (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                ) != 0
                    && AssignProcessToJobObject(job.raw(), child.as_raw_handle()) != 0
            })
        };
        Self { job, child: Handle(copy) }
    }

    pub fn kill(&self) {
        use windows_sys::Win32::System::JobObjects::TerminateJobObject;
        // SAFETY: handles we own.
        unsafe {
            match &self.job {
                Some(job) => TerminateJobObject(job.raw(), 1),
                None => TerminateProcess(self.child.raw(), 1),
            }
        };
    }
}

/// No console, a process group of its own, out of the starter's job —
/// Windows Terminal and VS Code put what they start in one, and a job that
/// ends kills what is in it — and with no handle of the starter's: not its
/// standard ones (an ssh session's pipes, kept open, keep the session), not
/// any it made inheritable. A job that forbids leaving it is said in the
/// log, and the program is started inside it rather than not at all.
pub fn spawn_daemon(program: &Path, args: &[String]) -> io::Result<()> {
    spawn_detached(program, args).map(drop)
}

/// `spawn_daemon`, with the new pid: for tests that ask after it.
pub fn spawn_detached(program: &Path, args: &[String]) -> io::Result<u32> {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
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

/// The starter has done the detaching already (`spawn_daemon`): what is left
/// is the log, which becomes the standard output and error. Rust's `stderr`
/// asks Windows for the handle on every write, so the subscriber installed
/// before writes into the log from here on.
pub fn daemonise(log: &Path) -> io::Result<()> {
    use windows_sys::Win32::System::Console::{STD_ERROR_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle};
    let log = std::fs::OpenOptions::new().create(true).append(true).open(log)?;
    let out = log.try_clone()?;
    // SAFETY: two handles of our own, given to the process for its life.
    unsafe {
        SetStdHandle(STD_ERROR_HANDLE, log.into_raw_handle().cast());
        SetStdHandle(STD_OUTPUT_HANDLE, out.into_raw_handle().cast());
    }
    Ok(())
}

pub fn exec(command: &mut Command) -> io::Error {
    match command.status() {
        Ok(status) => std::process::exit(status.code().unwrap_or(1)),
        Err(error) => error,
    }
}

pub fn sleeper(seconds: u32) -> Command {
    let mut command = Command::new("ping");
    // `ping -n N` waits a second between N echoes: N − 1 seconds in all.
    command.arg("-n").arg((seconds + 1).to_string()).arg("127.0.0.1").stdout(std::process::Stdio::null());
    command
}

pub fn raise_file_limit() {}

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
        let me = std::env::current_exe().unwrap();
        let mut child = std::process::Command::new(me)
            .args(["--ignored", "--exact", "process::windows::tests::starter"])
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
            if !alive(pid) {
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
        let _ = kill(pid);
        let _ = std::fs::remove_file(report);
    }

    /// The fallback: started inside, said in the log, and gone with the job.
    #[test]
    fn a_job_that_forbids_leaving_takes_the_start_with_it() {
        let job = kill_on_close_job(false);
        let report = report("stays");
        let pid = detached_from(&job, &report);
        assert!(alive(pid), "started all the same");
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
