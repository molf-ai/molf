//! The holder process on Linux and macOS, the shell around the core
//! (`core.rs`, D314): it owns the pty and the program on it, the socket a
//! daemon connects to, and the signals — and moves bytes between them and
//! the core, which decides everything else (docs/spec/daemon.md DM16).
//!
//! It never parses a byte of the program's output and never answers the
//! terminal's queries: the screen is the daemon's. One thread, asleep in
//! `poll` whenever nothing moves.

use std::ffi::CString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

use crate::core::{Config, Core, Effect};
use crate::wire;

/// The longest socket path both systems take, the terminating zero aside:
/// `sun_path` is 108 bytes on Linux and 104 on macOS.
const SOCKET_PATH_MAX: usize = 103;

/// The write end of the self-pipe, for the signal handlers.
static WAKE: AtomicI32 = AtomicI32::new(-1);
const WOKEN_BY_CHILD: u8 = b'c';
const WOKEN_BY_TERM: u8 = b't';

struct Request {
    dir: PathBuf,
    /// `--name`: what the socket is called, drawn by the daemon (D311).
    name: String,
    id: u64,
    cols: u16,
    rows: u16,
    /// `--birth-ms`: the birth deadline, for tests that cannot wait a
    /// minute for it. No daemon passes it.
    birth: Option<Duration>,
    program: String,
    args: Vec<String>,
}

/// `DIR ID COLS ROWS --name NAME [--birth-ms MS] -- PROGRAM [ARGS…]`.
fn parse(args: &[String]) -> Option<Request> {
    let split = args.iter().position(|arg| arg == "--")?;
    let (head, tail) = (&args[..split], &args[split + 1..]);
    let (program, rest) = tail.split_first()?;
    let mut fixed = Vec::new();
    let mut birth = None;
    let mut name = None;
    let mut head = head.iter();
    while let Some(arg) = head.next() {
        match arg.as_str() {
            "--name" => name = Some(head.next()?.clone()).filter(|name| crate::is_name(name)),
            "--birth-ms" => birth = Some(Duration::from_millis(head.next()?.parse().ok()?)),
            _ => fixed.push(arg),
        }
    }
    let [dir, id, cols, rows] = fixed.as_slice() else { return None };
    Some(Request {
        dir: PathBuf::from(dir),
        name: name?,
        id: id.parse().ok()?,
        cols: cols.parse().ok()?,
        rows: rows.parse().ok()?,
        birth,
        program: program.clone(),
        args: rest.to_vec(),
    })
}

/// The holder's whole life. Standard output is the daemon's pipe: one line,
/// `ready` or `failed ERRNO`, and then it is closed — no pid: the daemon
/// knows the holder by the name it gave and by the connection, never by a
/// number the system hands to the next process. Standard error is the log.
pub fn run(args: &[String]) -> ! {
    // Before anything is opened: whatever the daemon's process had without
    // close-on-exec — another session's master on macOS, where `posix_spawn`
    // passes what `fork` would — must not live as long as this session.
    close_inherited();
    let Some(request) = parse(args) else {
        say(&format!("failed {}", libc::EINVAL));
        log(0, "usage: molf-hold DIR ID COLS ROWS --name NAME [--birth-ms MS] -- PROGRAM [ARGS…]");
        std::process::exit(2);
    };
    // Out of the daemon's process group and session: neither the daemon's
    // death nor a signal to its whole group reaches the holder. The parent
    // leaves at once, so the daemon has nobody to reap.
    match unsafe { libc::fork() } {
        -1 => {
            say(&format!("failed {}", io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO)));
            std::process::exit(1)
        }
        0 => {}
        _ => unsafe { libc::_exit(0) },
    }
    unsafe {
        libc::setsid();
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    let id = request.id;
    match Holder::start(request) {
        Ok(mut holder) => {
            log(id, &format!("started program {}", holder.child));
            say("ready");
            close_stdout();
            holder.serve();
            log(id, "leaving");
            std::process::exit(0)
        }
        Err(error) => {
            log(id, &format!("not started: {error}"));
            say(&format!("failed {}", error.raw_os_error().unwrap_or(libc::EIO)));
            std::process::exit(1)
        }
    }
}

/// Every descriptor above the standard three, closed. `close_range` on
/// Linux 5.9 and later; elsewhere — macOS, an older kernel — what
/// `/dev/fd` lists, collected first, since reading it opens one more.
fn close_inherited() {
    #[cfg(target_os = "linux")]
    if unsafe { libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32) } == 0 {
        return;
    }
    let open: Vec<RawFd> = std::fs::read_dir("/dev/fd")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .filter(|fd| *fd > 2)
        .collect();
    for fd in open {
        // The directory's own descriptor is gone by now: EBADF, harmless.
        unsafe { libc::close(fd) };
    }
}

fn say(line: &str) {
    let _ = writeln!(io::stdout(), "{line}");
    let _ = io::stdout().flush();
}

/// The daemon reads standard output to its end; what replaces it is
/// `/dev/null`, so the number is not reused for something that would then
/// keep the daemon's pipe open.
fn close_stdout() {
    let null = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_RDWR) };
    if null >= 0 {
        unsafe {
            libc::dup2(null, 0);
            libc::dup2(null, 1);
            libc::close(null);
        }
    }
}

/// One line on standard error, which the daemon pointed at `hold.log`.
/// Plain text and no logging library: the holder depends on libc alone.
fn log(id: u64, message: &str) {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    // One write per line: every holder appends to the same file, and
    // `writeln!` on unbuffered stderr writes piece by piece — holders that
    // lost the daemon at the same moment wrote their lines into each other.
    let line = format!("{secs} hold {id} [{}] {message}\n", std::process::id());
    let _ = io::stderr().write_all(line.as_bytes());
}

struct Holder {
    id: u64,
    core: Core,
    socket: PathBuf,
    master: File,
    child: libc::pid_t,
    listener: UnixListener,
    wake: RawFd,
    /// The runtime directory under a shared lock, against cleaners of
    /// `/tmp`, for as long as the holder's socket is in it.
    _runtime: Option<File>,
    stream: Option<UnixStream>,
}

/// How a connection's bytes were read.
enum Received {
    /// Everything there was; the connection stays.
    Open,
    /// The daemon closed it, or broke the protocol.
    Gone,
}

impl Holder {
    fn start(request: Request) -> io::Result<Self> {
        let socket = crate::holder_path(&request.dir, &request.name);
        // `bind` would cut a long path short without a word on some
        // systems; a session must not end up listening somewhere else.
        if socket.as_os_str().len() > SOCKET_PATH_MAX {
            return Err(io::Error::from_raw_os_error(libc::ENAMETOOLONG));
        }
        let wake = self_pipe()?;
        let (master, slave) = open_terminal(request.cols, request.rows)?;
        let child = start_child(&request, slave)?;
        // The program started in its folder; the holder stays in none, so
        // it keeps no file system busy for weeks.
        let _ = std::env::set_current_dir("/");
        let listener = match listen(&request.dir, &socket) {
            Ok(listener) => listener,
            Err(error) => {
                unsafe { libc::killpg(child, libc::SIGKILL) };
                let mut status = 0;
                unsafe { libc::waitpid(child, &mut status, 0) };
                return Err(error);
            }
        };
        let runtime = request.dir.parent().and_then(|dir| File::open(dir).ok());
        if let Some(dir) = &runtime {
            unsafe { libc::flock(dir.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) };
        }
        let mut config = Config::default();
        if let Some(birth) = request.birth {
            config.birth_deadline = birth;
        }
        Ok(Holder {
            id: request.id,
            core: Core::new(config, request.id, child, Instant::now()),
            socket,
            master,
            child,
            listener,
            wake,
            _runtime: runtime,
            stream: None,
        })
    }

    fn serve(&mut self) {
        loop {
            self.core.tick(Instant::now());
            self.apply_effects();
            if self.core.done() {
                break;
            }
            let reading = self.core.wants_read();
            let mut fds = vec![
                pollfd(self.wake, libc::POLLIN),
                pollfd(self.listener.as_raw_fd(), libc::POLLIN),
                pollfd(if reading { self.master.as_raw_fd() } else { -1 }, libc::POLLIN),
            ];
            if let Some(stream) = &self.stream {
                let events = libc::POLLIN | if self.core.pending_out().is_empty() { 0 } else { libc::POLLOUT };
                fds.push(pollfd(stream.as_raw_fd(), events));
            }
            let timeout = match self.core.next_deadline() {
                Some(at) => {
                    let wait = at.saturating_duration_since(Instant::now());
                    // Rounded up: woken a millisecond early, the deadline
                    // is not due yet and `poll` spins.
                    i32::try_from(wait.as_millis() + 1).unwrap_or(i32::MAX)
                }
                None => -1,
            };
            let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout) };
            if ready < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                log(self.id, &format!("poll failed: {}", io::Error::last_os_error()));
                break;
            }
            if fds[0].revents != 0 {
                self.woken();
            }
            if fds[2].revents != 0 {
                self.read_master();
            }
            if let Some(connection) = fds.get(3) {
                let revents = connection.revents;
                if revents & libc::POLLOUT != 0 {
                    self.flush();
                }
                if revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0
                    && let Received::Gone = self.receive()
                {
                    self.drop_connection();
                }
            }
            // After the connection's own bytes: a daemon that checkpointed
            // and left just as the next one came has its last word applied
            // before the next one is greeted.
            if fds[1].revents != 0 {
                self.accept();
            }
        }
        let _ = std::fs::remove_file(&self.socket);
    }

    fn apply_effects(&mut self) {
        for effect in self.core.take_effects() {
            match effect {
                Effect::HangUp => {
                    if !self.core.ever_connected() {
                        log(self.id, "nobody connected after the start: hanging up");
                    }
                    self.hang_up();
                }
                // The daemon writes input and sets the size through the
                // master it was passed; these are Windows's.
                Effect::Input(_) | Effect::Resize(..) => {}
                // No grace on Unix, and the master is the daemon's too: it
                // stays open, unread, once the program is over.
                Effect::EndStragglers | Effect::CloseTerminal => {}
            }
        }
    }

    /// A signal came: the child changed state, or somebody asked the holder
    /// to end the session.
    fn woken(&mut self) {
        let mut bytes = [0u8; 64];
        loop {
            let count = unsafe { libc::read(self.wake, bytes.as_mut_ptr().cast(), bytes.len()) };
            if count <= 0 {
                break;
            }
            if bytes[..count as usize].contains(&WOKEN_BY_TERM) {
                log(self.id, "SIGTERM");
                self.core.hang_up(Instant::now());
            }
        }
        let mut status = 0;
        if unsafe { libc::waitpid(self.child, &mut status, libc::WNOHANG) } == self.child {
            log(self.id, &format!("program ended, status {status}"));
            self.core.program_exited(status, Instant::now());
        }
    }

    /// Readable after `poll`, so a blocking read returns what is there. The
    /// master is never made non-blocking: the flag lives on the open file,
    /// which the daemon shares, and its writes would then fail with
    /// `WouldBlock` on a full pty (`resilient`, 91a22945).
    fn read_master(&mut self) {
        let mut buffer = [0u8; 64 * 1024];
        match (&self.master).read(&mut buffer) {
            Ok(0) => self.core.terminal_closed(Instant::now()),
            Ok(count) => self.core.output(&buffer[..count], Instant::now()),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            // EIO: the program and everything holding the terminal are gone.
            Err(_) => self.core.terminal_closed(Instant::now()),
        }
    }

    /// A new daemon takes over from the one before: there is only ever one.
    /// What the one before had sent is delivered first — its last
    /// checkpoint and note are what the new one is to get.
    ///
    /// Only a daemon of this holder's own user: whoever connects gets the
    /// terminal and displaces the daemon before. The directory is private,
    /// but a socket can be reached by an open descriptor too (D311, M1).
    fn accept(&mut self) {
        while let Ok((stream, _)) = self.listener.accept() {
            set_cloexec(stream.as_raw_fd());
            match crate::peer::is_own_user(stream.as_raw_fd()) {
                Ok(true) => {}
                Ok(false) => {
                    log(self.id, "refused a connection of another user");
                    continue;
                }
                Err(error) => {
                    log(self.id, &format!("refused a connection whose user is not known: {error}"));
                    continue;
                }
            }
            if self.stream.is_some() {
                self.receive();
                self.drop_connection();
            }
            self.greet(stream);
        }
    }

    /// The hello goes blocking, with the master beside it; the rest is
    /// queued in the core and goes as the daemon reads.
    fn greet(&mut self, stream: UnixStream) {
        let hello = self.core.connected(Instant::now());
        let frame = wire::frame(wire::HELLO, &hello.encode());
        if stream.set_nonblocking(false).is_err()
            || wire::send_with_fd(stream.as_raw_fd(), &frame, self.master.as_raw_fd()).is_err()
            || stream.set_nonblocking(true).is_err()
        {
            self.core.disconnected(Instant::now());
            return;
        }
        self.stream = Some(stream);
        log(self.id, "daemon connected");
    }

    fn flush(&mut self) {
        let Some(stream) = &self.stream else { return };
        match (&*stream).write(self.core.pending_out()) {
            Ok(written) => self.core.wrote(written, Instant::now()),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock || error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => self.drop_connection(),
        }
    }

    fn drop_connection(&mut self) {
        if self.stream.take().is_some() {
            self.core.disconnected(Instant::now());
            log(self.id, "daemon gone");
        }
    }

    /// Everything the daemon has sent so far, to the core.
    fn receive(&mut self) -> Received {
        let Some(stream) = &self.stream else { return Received::Gone };
        let mut buffer = [0u8; 64 * 1024];
        loop {
            match (&*stream).read(&mut buffer) {
                Ok(0) => return Received::Gone,
                Ok(count) => {
                    if let Err(error) = self.core.received(&buffer[..count], Instant::now()) {
                        log(self.id, &format!("daemon dropped: {error}"));
                        return Received::Gone;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Received::Open,
                Err(_) => return Received::Gone,
            }
        }
    }

    /// What the kernel does when a real terminal hangs up: SIGHUP and then
    /// SIGCONT to the session leader's group and to the foreground group —
    /// a stopped job acts on a hangup only once continued, and not every
    /// shell passes a hangup on to the job in front. The pid is still the
    /// child's: only this process reaps it, and the core asks for this only
    /// before it has heard of the exit.
    fn hang_up(&self) {
        let foreground = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
        for signal in [libc::SIGHUP, libc::SIGCONT] {
            unsafe { libc::killpg(self.child, signal) };
            if foreground > 1 && foreground != self.child {
                unsafe { libc::killpg(foreground, signal) };
            }
        }
    }
}

/// The socket, made private as it is born: the directory `0700`, the file
/// under `umask 077`. Whoever can connect gets the terminal.
fn listen(dir: &Path, socket: &Path) -> io::Result<UnixListener> {
    let path = CString::new(dir.as_os_str().as_encoded_bytes()).map_err(io::Error::other)?;
    if unsafe { libc::mkdir(path.as_ptr(), 0o700) } < 0
        && io::Error::last_os_error().kind() != io::ErrorKind::AlreadyExists
    {
        return Err(io::Error::last_os_error());
    }
    let _ = std::fs::remove_file(socket);
    let old = unsafe { libc::umask(0o077) };
    let bound = UnixListener::bind(socket);
    unsafe { libc::umask(old) };
    let listener = bound?;
    set_cloexec(listener.as_raw_fd());
    listener.set_nonblocking(true)?;
    Ok(listener)
}

fn pollfd(fd: RawFd, events: libc::c_short) -> libc::pollfd {
    libc::pollfd { fd, events, revents: 0 }
}

extern "C" fn on_child(_: libc::c_int) {
    wake_with(WOKEN_BY_CHILD);
}

extern "C" fn on_term(_: libc::c_int) {
    wake_with(WOKEN_BY_TERM);
}

fn wake_with(byte: u8) {
    let fd = WAKE.load(Ordering::Relaxed);
    if fd >= 0 {
        unsafe { libc::write(fd, [byte].as_ptr().cast(), 1) };
    }
}

/// SIGCHLD and SIGTERM, turned into bytes on a pipe `poll` waits on.
fn self_pipe() -> io::Result<RawFd> {
    let mut fds = [0; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    for fd in fds {
        set_cloexec(fd);
        unsafe { libc::fcntl(fd, libc::F_SETFL, libc::fcntl(fd, libc::F_GETFL) | libc::O_NONBLOCK) };
    }
    WAKE.store(fds[1], Ordering::Relaxed);
    for (signal, handler) in [(libc::SIGCHLD, on_child as extern "C" fn(libc::c_int)), (libc::SIGTERM, on_term)] {
        let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
        action.sa_sigaction = handler as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART | libc::SA_NOCLDSTOP;
        unsafe { libc::sigaction(signal, &action, std::ptr::null_mut()) };
    }
    Ok(fds[0])
}

fn set_cloexec(fd: RawFd) {
    unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
}

/// The program as the leader of a new session with the pty as its
/// controlling terminal. The holder ignores SIGHUP and SIGPIPE; the program
/// gets them back, or `yes | head -1` would not end quietly and a hangup
/// would not end it at all.
///
/// Nothing but the terminal reaches the program (D153): what the holder
/// inherited is closed at its start, and everything it opens after is
/// close-on-exec.
fn start_child(request: &Request, slave: File) -> io::Result<libc::pid_t> {
    let mut command = Command::new(&request.program);
    command.args(&request.args).stdin(slave.try_clone()?).stdout(slave.try_clone()?).stderr(slave);
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            libc::signal(libc::SIGHUP, libc::SIG_DFL);
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
            Ok(())
        });
    }
    Ok(command.spawn()?.id() as libc::pid_t)
}

/// What the program reads with TIOCGWINSZ; the pixels are the engine's
/// nominal cell of 8 × 16, as the daemon sets them on a resize.
fn winsize(cols: u16, rows: u16) -> libc::winsize {
    let pixels = |cells: u16, per_cell: u32| u16::try_from(u32::from(cells) * per_cell).unwrap_or(u16::MAX);
    libc::winsize { ws_row: rows, ws_col: cols, ws_xpixel: pixels(cols, 8), ws_ypixel: pixels(rows, 16) }
}

fn open_terminal(cols: u16, rows: u16) -> io::Result<(File, File)> {
    let master = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY) };
    if master < 0 {
        return Err(io::Error::last_os_error());
    }
    set_cloexec(master);
    let master = unsafe { File::from_raw_fd(master) };
    if unsafe { libc::grantpt(master.as_raw_fd()) } < 0 || unsafe { libc::unlockpt(master.as_raw_fd()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let slave = open_slave(&master)?;
    if unsafe { libc::ioctl(slave.as_raw_fd(), libc::TIOCSWINSZ, &winsize(cols, rows)) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((master, slave))
}

/// By name, which Darwin hands out through TIOCPTYGNAME into a buffer of our
/// own rather than through `ptsname`'s static one.
#[cfg(target_os = "macos")]
fn open_slave(master: &File) -> io::Result<File> {
    let mut name = [0 as libc::c_char; 128];
    if unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCPTYGNAME as _, name.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let slave = unsafe { libc::open(name.as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) };
    if slave < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(slave) })
}

/// TIOCGPTPEER opens the slave atomically with CLOEXEC, without a path
/// lookup that could race with another mount.
#[cfg(target_os = "linux")]
fn open_slave(master: &File) -> io::Result<File> {
    let flags = libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC;
    let slave = unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCGPTPEER, flags) };
    if slave < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(slave) })
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
compile_error!("molf-hold opens ptys on Linux and macOS, and a pseudoconsole on Windows");
