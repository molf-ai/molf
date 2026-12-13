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

pub fn leave(pid: u32) -> io::Result<()> {
    signal(pid, libc::SIGTERM)
}

pub fn restart(pid: u32) -> io::Result<()> {
    signal(pid, libc::SIGUSR1)
}

/// Where `on_term` writes: the write end of the pipe its thread reads. -1
/// until `before_dying_of_sigterm`.
static TERM_PIPE: AtomicI32 = AtomicI32::new(-1);

extern "C" fn on_term(_: libc::c_int) {
    let fd = TERM_PIPE.load(Ordering::Relaxed);
    // SAFETY: as in `on_ask`: one write, errno kept.
    unsafe {
        let errno = errno();
        let saved = *errno;
        libc::write(fd, [LEAVE].as_ptr().cast(), 1);
        *errno = saved;
    }
}

pub fn before_dying_of_sigterm(last: impl FnOnce() + Send + 'static) -> io::Result<()> {
    use std::io::Read as _;
    use std::os::fd::FromRawFd as _;
    let mut ends = [0; 2];
    // SAFETY: plain syscalls; both ends are owned right after.
    if unsafe { libc::pipe(ends.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: on descriptors just made. The write end non-blocking: the
    // handler must never wait.
    unsafe {
        for end in ends {
            libc::fcntl(end, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        libc::fcntl(ends[1], libc::F_SETFL, libc::fcntl(ends[1], libc::F_GETFL) | libc::O_NONBLOCK);
    }
    if TERM_PIPE.compare_exchange(-1, ends[1], Ordering::SeqCst, Ordering::SeqCst).is_err() {
        // SAFETY: the two descriptors just made, closed once.
        unsafe {
            libc::close(ends[0]);
            libc::close(ends[1]);
        }
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, "SIGTERM is handled already"));
    }
    // SAFETY: the read end, owned from here on.
    let mut reader = unsafe { std::fs::File::from_raw_fd(ends[0]) };
    std::thread::Builder::new().name("sigterm".into()).spawn(move || {
        let mut byte = [0u8; 1];
        while let Err(error) = reader.read_exact(&mut byte) {
            if error.kind() != io::ErrorKind::Interrupted {
                return;
            }
        }
        last();
        // SAFETY: the default action back, and the signal again: the
        // process ends as one killed by it, which is what its parent
        // reads from its status.
        unsafe {
            libc::signal(libc::SIGTERM, libc::SIG_DFL);
            libc::raise(libc::SIGTERM);
        }
        std::process::exit(128 + libc::SIGTERM);
    })?;
    // SAFETY: the handler only writes to a pipe.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = on_term as extern "C" fn(libc::c_int) as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut action.sa_mask);
        if libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut()) != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Where the handler writes what it heard: the write end of the pipe
/// `Asks::wait` polls. -1 until `Asks::install`.
static ASKS_PIPE: AtomicI32 = AtomicI32::new(-1);

extern "C" fn on_ask(signal: libc::c_int) {
    // Only what is async-signal-safe: one `write`, and `errno` kept for
    // whatever call the signal interrupted.
    let byte = match signal {
        libc::SIGTERM => LEAVE,
        libc::SIGUSR1 => RESTART,
        _ => CHILD,
    };
    let fd = ASKS_PIPE.load(Ordering::Relaxed);
    // SAFETY: errno is this thread's; the write is a plain syscall on a
    // descriptor that lives as long as the process, non-blocking: a full
    // pipe already holds a wake-up.
    unsafe {
        let errno = errno();
        let saved = *errno;
        libc::write(fd, [byte].as_ptr().cast(), 1);
        *errno = saved;
    }
}

const LEAVE: u8 = b'L';
const RESTART: u8 = b'R';
const CHILD: u8 = b'C';

#[cfg(target_os = "linux")]
unsafe fn errno() -> *mut libc::c_int {
    unsafe { libc::__errno_location() }
}

// Bionic names it differently from glibc and musl.
#[cfg(target_os = "android")]
unsafe fn errno() -> *mut libc::c_int {
    unsafe { libc::__errno() }
}

#[cfg(target_vendor = "apple")]
unsafe fn errno() -> *mut libc::c_int {
    unsafe { libc::__error() }
}

/// `SIGTERM`, `SIGUSR1` and `SIGCHLD` into one pipe, read on the thread that
/// waits: the master's single loop. Handlers, not a mask and
/// `sigwait`: a blocked signal stays blocked across `exec`, in every
/// process this one starts; a handler is reset by it.
pub struct Asks {
    reader: std::fs::File,
}

impl Asks {
    pub fn install() -> io::Result<Self> {
        use std::os::fd::FromRawFd as _;
        let mut ends = [0; 2];
        // SAFETY: plain syscalls; both ends are owned right after.
        if unsafe { libc::pipe(ends.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        for end in ends {
            // SAFETY: as above, on descriptors just made. Non-blocking both:
            // the handler must never wait, and the reader empties it.
            unsafe {
                libc::fcntl(end, libc::F_SETFD, libc::FD_CLOEXEC);
                libc::fcntl(end, libc::F_SETFL, libc::fcntl(end, libc::F_GETFL) | libc::O_NONBLOCK);
            }
        }
        if ASKS_PIPE.compare_exchange(-1, ends[1], Ordering::SeqCst, Ordering::SeqCst).is_err() {
            // SAFETY: the two descriptors just made, closed once.
            unsafe {
                libc::close(ends[0]);
                libc::close(ends[1]);
            }
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, "asks are installed already"));
        }
        // SAFETY: the read end, owned from here on.
        let reader = unsafe { std::fs::File::from_raw_fd(ends[0]) };
        for signal in [libc::SIGTERM, libc::SIGUSR1, libc::SIGCHLD] {
            // SAFETY: the handler only writes to a pipe.
            unsafe {
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = on_ask as extern "C" fn(libc::c_int) as libc::sighandler_t;
                action.sa_flags = libc::SA_RESTART | if signal == libc::SIGCHLD { libc::SA_NOCLDSTOP } else { 0 };
                libc::sigemptyset(&mut action.sa_mask);
                if libc::sigaction(signal, &action, std::ptr::null_mut()) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
        }
        Ok(Self { reader })
    }

    pub fn wait(&self, _child: Option<&Child>, timeout: Option<std::time::Duration>) -> super::Asked {
        use std::io::Read as _;
        // Rounded up: a wait of 0.4 ms is not a busy loop of zero ones.
        let millis = timeout.map_or(-1, |left| left.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32);
        let mut fd = libc::pollfd { fd: self.reader.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one pollfd that lives across the call. Interrupted by the
        // very signal it waits for, it still finds the byte below.
        unsafe { libc::poll(&mut fd, 1, millis) };
        let mut asked = super::Asked::default();
        let mut bytes = [0u8; 64];
        while let Ok(read @ 1..) = (&self.reader).read(&mut bytes) {
            for byte in &bytes[..read] {
                match *byte {
                    LEAVE => asked.leave = true,
                    RESTART => asked.restart = true,
                    _ => {}
                }
            }
        }
        asked
    }
}

#[cfg(not(target_os = "macos"))]
pub fn on_input_closed(closed: impl FnOnce() + Send + 'static) {
    let watching = std::thread::Builder::new().name("input-closed".into()).spawn(move || {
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
    if let Err(error) = watching {
        tracing::warn!("the input is not watched: {error}");
    }
}

/// macOS: `poll` with no events asked reports no hang-up on a pipe at
/// all, and asking `POLLIN` wakes on every byte the proxy's own reader
/// wants (measured on macOS 26.3). A kqueue reports the writer's end as
/// `EV_EOF` without reading anything; `EV_CLEAR` wakes it once per arrival
/// rather than for as long as bytes wait.
#[cfg(target_os = "macos")]
pub fn on_input_closed(closed: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name("input-closed".into()).spawn(move || {
        // SAFETY: a new kqueue, owned by this thread until it returns.
        let queue = unsafe { libc::kqueue() };
        if queue < 0 {
            tracing::warn!("no kqueue for the input: {}", io::Error::last_os_error());
            return;
        }
        let mut change: libc::kevent = unsafe { std::mem::zeroed() };
        change.ident = libc::STDIN_FILENO as libc::uintptr_t;
        change.filter = libc::EVFILT_READ;
        change.flags = libc::EV_ADD | libc::EV_CLEAR;
        // SAFETY: one change, no events out.
        if unsafe { libc::kevent(queue, &change, 1, std::ptr::null_mut(), 0, std::ptr::null()) } < 0 {
            tracing::warn!("the input is not watched: {}", io::Error::last_os_error());
            unsafe { libc::close(queue) };
            return;
        }
        loop {
            let mut event: libc::kevent = unsafe { std::mem::zeroed() };
            // SAFETY: room for one event, which lives across the call.
            let ready = unsafe { libc::kevent(queue, std::ptr::null(), 0, &mut event, 1, std::ptr::null()) };
            if ready > 0 && event.flags & (libc::EV_EOF | libc::EV_ERROR) != 0 {
                unsafe { libc::close(queue) };
                closed();
                return;
            }
            if ready < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                unsafe { libc::close(queue) };
                return;
            }
        }
    });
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
    // outlive the window in the daemon and everything it starts.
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

pub fn raise_file_limit() {
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: plain syscalls on a struct of ours.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) != 0 || limit.rlim_cur >= limit.rlim_max {
            return;
        }
        let wanted = limit.rlim_max;
        limit.rlim_cur = wanted;
        if libc::setrlimit(libc::RLIMIT_NOFILE, &limit) != 0 {
            // Darwin refuses an unlimited soft limit; OPEN_MAX is its cap.
            limit.rlim_cur = wanted.min(10_240);
            libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
        }
        // Darwin may also take an unlimited one, which every shell and
        // child then inherits, and whoever closes descriptors by number
        // up to the limit — the next daemon, the tray, many a program —
        // walks two billion of them. `getdtablesize` is the kernel's real
        // ceiling, `kern.maxfilesperproc`.
        #[cfg(target_vendor = "apple")]
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 {
            let ceiling = libc::getdtablesize() as libc::rlim_t;
            if limit.rlim_cur > ceiling {
                limit.rlim_cur = ceiling;
                libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt as _;
    use std::time::{Duration, Instant};

    const REPORT: &str = "MOLF_TEST_SIGTERM_REPORT";

    /// Not a test of its own: the process the one below sends `SIGTERM` to.
    /// Without the variable it does nothing.
    #[test]
    #[ignore]
    fn dying_of_sigterm() {
        let Some(report) = std::env::var_os(REPORT) else { return };
        let last = report.clone();
        super::before_dying_of_sigterm(move || std::fs::write(&last, "last words").unwrap()).unwrap();
        std::fs::write(&report, "ready").unwrap();
        std::thread::sleep(Duration::from_secs(30));
    }

    /// A worker's `SIGTERM`: what it was to do runs first, and then it
    /// dies of the signal as it would have without the hook — its parent
    /// reads the same end.
    #[test]
    fn the_last_words_run_and_the_end_is_the_signals() {
        let report = std::env::temp_dir().join(format!("molf-sigterm-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&report);
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "process::unix::tests::dying_of_sigterm", "--nocapture"])
            .env(REPORT, &report)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while std::fs::read_to_string(&report).ok().as_deref() != Some("ready") {
            assert!(Instant::now() < deadline, "the child never got ready");
            std::thread::sleep(Duration::from_millis(20));
        }
        super::signal(child.id(), libc::SIGTERM).unwrap();
        let status = child.wait().unwrap();
        assert_eq!(status.signal(), Some(libc::SIGTERM), "{status:?}");
        assert_eq!(std::fs::read_to_string(&report).unwrap(), "last words");
        let _ = std::fs::remove_file(&report);
    }
}
