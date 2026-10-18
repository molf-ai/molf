use std::{
    io,
    os::{fd::AsRawFd, unix::process::CommandExt},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    sync::atomic::{AtomicI32, Ordering},
};

fn pid_t(pid: u32) -> Option<libc::pid_t> {
    libc::pid_t::try_from(pid).ok().filter(|pid| *pid > 0)
}

pub fn alive(pid: u32) -> bool {
    let Some(pid) = pid_t(pid) else { return false };
    // SAFETY: signal 0 only asks; nothing is sent.
    let asked = unsafe { libc::kill(pid, 0) };
    asked == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

pub fn gone(pid: u32) -> bool {
    let Some(pid) = pid_t(pid) else { return false };
    // SAFETY: as in `alive`.
    (unsafe { libc::kill(pid, 0) }) == -1 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

fn signal(pid: u32, signal: libc::c_int) -> io::Result<()> {
    let pid = pid_t(pid).ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: a plain syscall to one process, never a group.
    if unsafe { libc::kill(pid, signal) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn kill(pid: u32) -> io::Result<()> {
    signal(pid, libc::SIGKILL)
}

pub fn leave(_role: &str, pid: u32) -> io::Result<()> {
    signal(pid, libc::SIGTERM)
}

/// Where the SIGTERM handler writes its byte: the write end of a pipe a
/// thread reads.
static TERM_PIPE: AtomicI32 = AtomicI32::new(-1);

extern "C" fn on_sigterm(_: libc::c_int) {
    // Only what is async-signal-safe: one `write`.
    let fd = TERM_PIPE.load(Ordering::Relaxed);
    // SAFETY: a plain syscall on a descriptor that lives as long as the
    // process.
    unsafe { libc::write(fd, [1u8].as_ptr().cast(), 1) };
}

/// A handler, not a mask and `sigwait`: a blocked signal stays blocked
/// across `exec`, in every process this one starts.
pub fn on_leave(_role: &str, asked: impl FnOnce() + Send + 'static) -> io::Result<()> {
    use std::{io::Read as _, os::fd::FromRawFd as _};
    let mut ends = [0; 2];
    // SAFETY: plain syscalls; both ends are owned right after.
    if unsafe { libc::pipe(ends.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    for end in ends {
        // SAFETY: as above, on descriptors just made.
        unsafe { libc::fcntl(end, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    let mut reader = unsafe { std::fs::File::from_raw_fd(ends[0]) };
    TERM_PIPE.store(ends[1], Ordering::Relaxed);
    let handler = on_sigterm as extern "C" fn(libc::c_int);
    // SAFETY: the handler only writes to a pipe.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = handler as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut action.sa_mask);
        if libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut()) != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    std::thread::Builder::new().name("sigterm".into()).spawn(move || {
        if reader.read(&mut [0u8]).is_ok_and(|n| n > 0) {
            asked();
        }
    })?;
    Ok(())
}

pub fn on_input_closed(closed: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name("input-closed".into()).spawn(move || {
        loop {
            // No events asked for: `poll` reports a hang-up and an error
            // whatever is asked, and data waiting is not one of them.
            let mut fd = libc::pollfd { fd: libc::STDIN_FILENO, events: 0, revents: 0 };
            // SAFETY: one pollfd that lives across the call.
            let ready = unsafe { libc::poll(&mut fd, 1, -1) };
            if ready > 0 && fd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
                closed();
                return;
            }
            if ready < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return;
            }
        }
    });
}

pub fn wait_without_reaping(child: &Child) {
    let pid = child.id();
    loop {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: a plain syscall on our own child.
        let rc = unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT) };
        if rc == 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            break;
        }
    }
}

pub fn no_console(_command: &mut Command) {}

pub fn failure() -> ExitStatus {
    <ExitStatus as std::os::unix::process::ExitStatusExt>::from_raw(1 << 8)
}

pub struct Group(u32);

impl Group {
    pub fn prepare(command: &mut Command) {
        command.process_group(0);
    }

    pub fn prepare_session(command: &mut Command) {
        // SAFETY: only an async-signal-safe call between fork and exec.
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }

    pub fn of(child: &Child) -> Self {
        Self(child.id())
    }

    pub fn kill(&self) {
        if let Some(group) = pid_t(self.0) {
            // SAFETY: a negative pid signals that process group; the leader
            // is not reaped yet, so the group is still ours.
            unsafe { libc::kill(-group, libc::SIGKILL) };
        }
    }
}

pub fn spawn_daemon(program: &Path, args: &[String]) -> io::Result<()> {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        // The child forks and its parent half exits at once; waiting for it
        // leaves no zombie behind.
        .and_then(|mut child| child.wait())
        .map(drop)
}

pub fn daemonise(log: &Path) -> io::Result<()> {
    // Safe here and nowhere later: this runs before any thread exists.
    match unsafe { libc::fork() } {
        -1 => return Err(io::Error::last_os_error()),
        0 => {}
        _ => std::process::exit(0),
    }
    if unsafe { libc::setsid() } == -1 {
        return Err(io::Error::last_os_error());
    }
    let log = std::fs::OpenOptions::new().create(true).append(true).open(log)?;
    let null = std::fs::File::open("/dev/null")?;
    unsafe {
        libc::dup2(null.as_raw_fd(), 0);
        libc::dup2(log.as_raw_fd(), 1);
        libc::dup2(log.as_raw_fd(), 2);
    }
    drop((log, null));
    // Whatever the starter left without CLOEXEC — the window's GPU node, a
    // pipe from its launcher — is nothing the daemon needs, and it would
    // outlive the window in the daemon and everything it starts (D153).
    // Nothing of ours is open yet: the lock and the socket come after.
    crate::fds::close_above_stderr();
    Ok(())
}

pub fn exec(command: &mut Command) -> io::Error {
    command.exec()
}

pub fn sleeper(seconds: u32) -> Command {
    let mut command = Command::new("sleep");
    command.arg(seconds.to_string());
    command
}
