//! The holder process on Linux and macOS: it owns the pty and the program on
//! it, keeps what the program printed since the daemon's last snapshot, and
//! hands all of it to whichever daemon connects (docs/plan/holders.md,
//! «Жизнь сторожа»).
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

use crate::wire::{self, Hello};

/// Output kept while no daemon listens; past it the program waits for one,
/// and nothing is lost.
const TAIL_CAP: usize = 64 << 20;
/// Output queued to a connected daemon; past it the program waits for the
/// daemon to catch up.
const OUTBOX_CAP: usize = 4 << 20;
/// How long output is still read after the program's exit: the kernel moves
/// a pty's last bytes to the master on a work queue of its own.
const DRAIN_AFTER_EXIT: Duration = Duration::from_millis(200);
/// The longest socket path both systems take, the terminating zero aside:
/// `sun_path` is 108 bytes on Linux and 104 on macOS.
const SOCKET_PATH_MAX: usize = 103;

/// The write end of the self-pipe, for the signal handlers.
static WAKE: AtomicI32 = AtomicI32::new(-1);
const WOKEN_BY_CHILD: u8 = b'c';
const WOKEN_BY_TERM: u8 = b't';

struct Request {
    dir: PathBuf,
    id: u64,
    cols: u16,
    rows: u16,
    login: bool,
    program: String,
    args: Vec<String>,
}

/// `DIR ID COLS ROWS [--login] -- PROGRAM [ARGS…]`.
fn parse(args: &[String]) -> Option<Request> {
    let split = args.iter().position(|arg| arg == "--")?;
    let (head, tail) = (&args[..split], &args[split + 1..]);
    let (program, rest) = tail.split_first()?;
    let login = head.iter().any(|arg| arg == "--login");
    let fixed: Vec<&String> = head.iter().filter(|arg| *arg != "--login").collect();
    let [dir, id, cols, rows] = fixed.as_slice() else { return None };
    Some(Request {
        dir: PathBuf::from(dir),
        id: id.parse().ok()?,
        cols: cols.parse().ok()?,
        rows: rows.parse().ok()?,
        login,
        program: program.clone(),
        args: rest.to_vec(),
    })
}

/// The holder's whole life. Standard output is the daemon's pipe: one line,
/// `ready PID` or `failed ERRNO`, and then it is closed. Standard error is
/// the log.
pub fn run(args: &[String]) -> ! {
    let Some(request) = parse(args) else {
        say(&format!("failed {}", libc::EINVAL));
        log(0, "usage: molf-hold DIR ID COLS ROWS [--login] -- PROGRAM [ARGS…]");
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
            say(&format!("ready {}", std::process::id()));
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

struct Connection {
    stream: UnixStream,
    inbox: Vec<u8>,
    outbox: Outbox,
}

/// Bytes bound for the daemon, written from `at` on. Not drained from the
/// front on every write: after a long absence the queue starts with up to
/// 64 MiB of tail, and moving the rest down per write is quadratic — the
/// test of a full tail took minutes.
#[derive(Default)]
struct Outbox {
    bytes: Vec<u8>,
    at: usize,
}

impl Outbox {
    fn pending(&self) -> &[u8] {
        &self.bytes[self.at..]
    }

    fn is_empty(&self) -> bool {
        self.at == self.bytes.len()
    }

    fn len(&self) -> usize {
        self.bytes.len() - self.at
    }

    fn extend(&mut self, bytes: impl IntoIterator<Item = u8>) {
        if self.is_empty() {
            self.bytes.clear();
            self.at = 0;
        }
        self.bytes.extend(bytes);
    }

    fn written(&mut self, count: usize) {
        self.at += count;
        if self.is_empty() {
            self.bytes = Vec::new();
            self.at = 0;
        }
    }
}

struct Holder {
    id: u64,
    socket: PathBuf,
    master: File,
    child: libc::pid_t,
    listener: UnixListener,
    wake: RawFd,
    /// The runtime directory under a shared lock, against cleaners of
    /// `/tmp`, for as long as the holder's socket is in it.
    _runtime: Option<File>,
    snapshot: Vec<u8>,
    note: Vec<u8>,
    /// Output from `base` on: what the snapshot does not cover.
    tail: Vec<u8>,
    base: u64,
    status: Option<i32>,
    drain_until: Option<Instant>,
    master_closed: bool,
    exit_sent: bool,
    hung_up: bool,
    released: bool,
    connection: Option<Connection>,
}

impl Holder {
    fn start(request: Request) -> io::Result<Self> {
        let socket = request.dir.join(format!("{}-{}.sock", request.id, std::process::id()));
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
        Ok(Holder {
            id: request.id,
            socket,
            master,
            child,
            listener,
            wake,
            _runtime: runtime,
            snapshot: Vec::new(),
            note: Vec::new(),
            tail: Vec::new(),
            base: 0,
            status: None,
            drain_until: None,
            master_closed: false,
            exit_sent: false,
            hung_up: false,
            released: false,
            connection: None,
        })
    }

    fn end(&self) -> u64 {
        self.base + self.tail.len() as u64
    }

    fn finished(&self) -> bool {
        self.status.is_some() && (self.master_closed || self.drain_until.is_some_and(|at| Instant::now() >= at))
    }

    fn greet(&mut self, stream: UnixStream) {
        let finished = self.finished();
        let hello = Hello {
            version: crate::VERSION,
            id: self.id,
            child: self.child,
            base: self.base,
            end: self.end(),
            exit: self.status.filter(|_| finished),
        };
        let frame = wire::frame(wire::HELLO, &hello.encode());
        if wire::send_with_fd(stream.as_raw_fd(), &frame, self.master.as_raw_fd()).is_err()
            || stream.set_nonblocking(true).is_err()
        {
            return;
        }
        let mut outbox = Outbox::default();
        outbox.extend(wire::kept(&self.snapshot, &self.note));
        outbox.extend(wire::frame(wire::OUT, &self.tail));
        self.exit_sent = finished;
        self.connection = Some(Connection { stream, inbox: Vec::new(), outbox });
        log(self.id, "daemon connected");
    }

    fn serve(&mut self) {
        loop {
            self.report_exit();
            let flushed = self.connection.as_ref().is_none_or(|c| c.outbox.is_empty());
            if self.finished() && (self.released || self.hung_up) && flushed {
                break;
            }
            // Hung up, and the daemon that asked is gone without waiting for
            // the end: what the kernel did when a daemon that held the
            // master itself went away — the master closes, and a program
            // that ignored the hangup reads the end of its terminal.
            if self.hung_up && self.connection.is_none() {
                log(self.id, "hung up with nobody to report to");
                break;
            }
            // With a daemon the tail is trimmed by its checkpoints, and what
            // bounds reading is the daemon keeping up; without one, the tail.
            let room = match &self.connection {
                Some(connection) => connection.outbox.len() < OUTBOX_CAP,
                None => self.tail.len() < TAIL_CAP,
            };
            let reading = !self.master_closed && !self.finished() && room;
            let mut fds = vec![
                pollfd(self.wake, libc::POLLIN),
                pollfd(self.listener.as_raw_fd(), libc::POLLIN),
                pollfd(if reading { self.master.as_raw_fd() } else { -1 }, libc::POLLIN),
            ];
            if let Some(connection) = &self.connection {
                let events = libc::POLLIN | if connection.outbox.is_empty() { 0 } else { libc::POLLOUT };
                fds.push(pollfd(connection.stream.as_raw_fd(), events));
            }
            let timeout = match self.drain_until {
                Some(at) if !self.finished() => at.saturating_duration_since(Instant::now()).as_millis() as i32 + 1,
                _ => -1,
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
            if fds[1].revents != 0 {
                self.accept();
            }
            if let Some(connection) = fds.get(3) {
                let revents = connection.revents;
                if revents & libc::POLLOUT != 0 {
                    self.flush();
                }
                if revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
                    self.receive();
                }
            }
        }
        let _ = std::fs::remove_file(&self.socket);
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
                self.hang_up();
            }
        }
        if self.status.is_some() {
            return;
        }
        let mut status = 0;
        if unsafe { libc::waitpid(self.child, &mut status, libc::WNOHANG) } == self.child {
            log(self.id, &format!("program ended, status {status}"));
            self.status = Some(status);
            self.drain_until = Some(Instant::now() + DRAIN_AFTER_EXIT);
        }
    }

    /// Readable after `poll`, so a blocking read returns what is there. The
    /// master is never made non-blocking: the flag lives on the open file,
    /// which the daemon shares, and its writes would then fail with
    /// `WouldBlock` on a full pty (`resilient`, 91a22945).
    fn read_master(&mut self) {
        let mut buffer = [0u8; 64 * 1024];
        match (&self.master).read(&mut buffer) {
            Ok(0) => self.master_closed = true,
            Ok(count) => {
                self.tail.extend_from_slice(&buffer[..count]);
                if let Some(connection) = &mut self.connection {
                    connection.outbox.extend(wire::frame(wire::OUT, &buffer[..count]));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            // EIO: the program and everything holding the terminal are gone.
            Err(_) => self.master_closed = true,
        }
    }

    fn report_exit(&mut self) {
        if self.exit_sent || !self.finished() {
            return;
        }
        if let (Some(connection), Some(status)) = (&mut self.connection, self.status) {
            connection.outbox.extend(wire::frame(wire::EXIT, &status.to_le_bytes()));
            self.exit_sent = true;
        }
    }

    /// A new daemon takes over from the one before: there is only ever one.
    fn accept(&mut self) {
        while let Ok((stream, _)) = self.listener.accept() {
            set_cloexec(stream.as_raw_fd());
            let _ = stream.set_nonblocking(false);
            self.connection = None;
            self.greet(stream);
        }
    }

    fn flush(&mut self) {
        let Some(connection) = &mut self.connection else { return };
        match (&connection.stream).write(connection.outbox.pending()) {
            Ok(written) => connection.outbox.written(written),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock || error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => self.drop_connection(),
        }
    }

    fn drop_connection(&mut self) {
        if self.connection.take().is_some() {
            log(self.id, "daemon gone");
        }
    }

    fn receive(&mut self) {
        let Some(connection) = &mut self.connection else { return };
        let mut buffer = [0u8; 64 * 1024];
        let open = loop {
            match (&connection.stream).read(&mut buffer) {
                Ok(0) => break false,
                Ok(count) => connection.inbox.extend_from_slice(&buffer[..count]),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break true,
                Err(_) => break false,
            }
        };
        let inbox = std::mem::take(&mut connection.inbox);
        let mut at = 0;
        while let Some((tag, payload, used)) = wire::parse(&inbox[at..]) {
            match tag {
                wire::CHECKPOINT => {
                    if let Some((offset, blob)) = wire::split_checkpoint(payload) {
                        self.checkpoint(offset, blob);
                    }
                }
                wire::NOTE => self.note = payload.to_vec(),
                wire::HANGUP => self.hang_up(),
                wire::RELEASE => self.released = true,
                // INPUT and RESIZE are Windows's; anything else is a later
                // daemon's and means nothing here.
                _ => {}
            }
            at += used;
        }
        match (&mut self.connection, open) {
            (Some(connection), true) => connection.inbox = inbox[at..].to_vec(),
            _ => self.drop_connection(),
        }
    }

    fn checkpoint(&mut self, offset: u64, blob: &[u8]) {
        if offset < self.base || offset > self.end() {
            return;
        }
        self.tail.drain(..(offset - self.base) as usize);
        self.base = offset;
        self.snapshot = blob.to_vec();
    }

    /// What the kernel does when a real terminal hangs up: SIGHUP and then
    /// SIGCONT to the session leader's group and to the foreground group —
    /// a stopped job acts on a hangup only once continued, and not every
    /// shell passes a hangup on to the job in front. The pid is still the
    /// child's: only this process reaps it.
    fn hang_up(&mut self) {
        self.hung_up = true;
        if self.status.is_some() {
            return;
        }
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

/// Every descriptor the holder has but the three standard ones goes at the
/// program's `exec` (D153): the program gets its terminal and nothing else.
fn cloexec_above_stderr() {
    let limit = unsafe { libc::sysconf(libc::_SC_OPEN_MAX) }.clamp(256, 65_536) as RawFd;
    for fd in 3..limit {
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if flags >= 0 && flags & libc::FD_CLOEXEC == 0 {
            unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
        }
    }
}

/// The program as the leader of a new session with the pty as its
/// controlling terminal. The holder ignores SIGHUP and SIGPIPE; the program
/// gets them back, or `yes | head -1` would not end quietly and a hangup
/// would not end it at all.
fn start_child(request: &Request, slave: File) -> io::Result<libc::pid_t> {
    cloexec_above_stderr();
    let mut command = Command::new(&request.program);
    if request.login {
        let name = Path::new(&request.program).file_name().and_then(|name| name.to_str()).unwrap_or(&request.program);
        command.arg0(format!("-{name}"));
    }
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
