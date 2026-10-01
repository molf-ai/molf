use std::ffi::CString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

use crate::wire::{self, Hello};

const TAIL_CAP: usize = 64 << 20;
const OUTBOX_CAP: usize = 4 << 20;
const DRAIN_AFTER_EXIT: Duration = Duration::from_millis(200);
const SPAWNER_FD: RawFd = 3;

static CHILD_EXITED: AtomicI32 = AtomicI32::new(-1);

struct Request {
    socket: PathBuf,
    id: u64,
    incarnation: u32,
    cols: u16,
    rows: u16,
    login: bool,
    program: String,
    args: Vec<String>,
}

fn parse(args: &[String]) -> Option<Request> {
    let args = args.strip_prefix(&[crate::FLAG.to_string()]).unwrap_or(args);
    let split = args.iter().position(|arg| arg == "--")?;
    let (head, tail) = (&args[..split], &args[split + 1..]);
    let (program, rest) = tail.split_first()?;
    let login = head.iter().any(|arg| arg == "--login");
    let fixed: Vec<&String> = head.iter().filter(|arg| *arg != "--login").collect();
    let [socket, id, incarnation, cols, rows] = fixed.as_slice() else { return None };
    Some(Request {
        socket: PathBuf::from(socket),
        id: id.parse().ok()?,
        incarnation: incarnation.parse().ok()?,
        cols: cols.parse().ok()?,
        rows: rows.parse().ok()?,
        login,
        program: program.clone(),
        args: rest.to_vec(),
    })
}

pub fn run(args: &[String]) -> ! {
    let Some(request) = parse(args) else {
        eprintln!("usage: molf --hold SOCKET ID INCARNATION COLS ROWS [--login] -- PROGRAM [ARGS…]");
        std::process::exit(2);
    };
    match unsafe { libc::fork() } {
        -1 => std::process::exit(1),
        0 => {}
        _ => unsafe { libc::_exit(0) },
    }
    unsafe {
        libc::setsid();
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    let spawner = unsafe { UnixStream::from_raw_fd(SPAWNER_FD) };
    set_cloexec(SPAWNER_FD);
    match Holder::start(request) {
        Ok(mut holder) => {
            holder.greet(spawner);
            holder.serve();
            std::process::exit(0)
        }
        Err(error) => {
            let errno = error.raw_os_error().unwrap_or(libc::EIO);
            let _ = (&spawner).write_all(&wire::frame(wire::FAILED, &errno.to_le_bytes()));
            std::process::exit(1)
        }
    }
}

struct Connection {
    stream: UnixStream,
    inbox: Vec<u8>,
    outbox: Vec<u8>,
}

struct Holder {
    id: u64,
    incarnation: u32,
    socket: PathBuf,
    master: File,
    child: libc::pid_t,
    listener: UnixListener,
    wake: (RawFd, RawFd),
    blob: Vec<u8>,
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
        let wake = self_pipe()?;
        let (master, slave) = open_terminal(request.cols, request.rows)?;
        let child = start_child(&request, slave)?;
        let _ = std::fs::remove_file(&request.socket);
        let listener = UnixListener::bind(&request.socket)?;
        set_cloexec(listener.as_raw_fd());
        listener.set_nonblocking(true)?;
        let path = CString::new(request.socket.as_os_str().as_encoded_bytes()).map_err(io::Error::other)?;
        unsafe { libc::chmod(path.as_ptr(), 0o600) };
        set_nonblocking(master.as_raw_fd());
        Ok(Holder {
            id: request.id,
            incarnation: request.incarnation,
            socket: request.socket,
            master,
            child,
            listener,
            wake,
            blob: Vec::new(),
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
            incarnation: self.incarnation,
            child: self.child,
            base: self.base,
            end: self.end(),
            exit: self.status.filter(|_| finished),
        };
        if wire::send_with_fd(stream.as_raw_fd(), &wire::frame(wire::HELLO, &hello.encode()), self.master.as_raw_fd()).is_err() {
            return;
        }
        if stream.set_nonblocking(true).is_err() {
            return;
        }
        let mut outbox = wire::frame(wire::SNAPSHOT, &self.blob);
        outbox.extend(wire::frame(wire::OUT, &self.tail));
        self.exit_sent = finished;
        self.connection = Some(Connection { stream, inbox: Vec::new(), outbox });
    }

    fn serve(&mut self) {
        loop {
            self.report_exit();
            if self.finished() && (self.released || self.hung_up) && self.connection.as_ref().is_none_or(|c| c.outbox.is_empty()) {
                let _ = std::fs::remove_file(&self.socket);
                return;
            }
            let reading = !self.master_closed
                && !self.finished()
                && match &self.connection {
                    Some(connection) => connection.outbox.len() < OUTBOX_CAP,
                    None => self.tail.len() < TAIL_CAP,
                };
            let mut fds = vec![
                pollfd(self.wake.0, libc::POLLIN),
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
                return;
            }
            if fds[0].revents != 0 {
                self.reap();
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
    }

    fn reap(&mut self) {
        let mut byte = [0u8; 64];
        while unsafe { libc::read(self.wake.0, byte.as_mut_ptr().cast(), byte.len()) } > 0 {}
        if self.status.is_some() {
            return;
        }
        let mut status = 0;
        if unsafe { libc::waitpid(self.child, &mut status, libc::WNOHANG) } == self.child {
            self.status = Some(status);
            self.drain_until = Some(Instant::now() + DRAIN_AFTER_EXIT);
        }
    }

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
            Err(error) if error.kind() == io::ErrorKind::WouldBlock || error.kind() == io::ErrorKind::Interrupted => {}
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
        match (&connection.stream).write(&connection.outbox) {
            Ok(written) => {
                connection.outbox.drain(..written);
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock || error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => self.connection = None,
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
        if !open {
            self.connection = None;
        }
        let mut at = 0;
        while let Some((tag, payload, used)) = wire::parse(&inbox[at..]) {
            match tag {
                wire::CHECKPOINT => {
                    if let Some((offset, blob)) = wire::split_checkpoint(payload) {
                        self.checkpoint(offset, blob);
                    }
                }
                wire::HANGUP => self.hang_up(),
                wire::RELEASE => self.released = true,
                _ => {}
            }
            at += used;
        }
        if let Some(connection) = &mut self.connection {
            connection.inbox = inbox[at..].to_vec();
        }
    }

    fn checkpoint(&mut self, offset: u64, blob: &[u8]) {
        if offset < self.base || offset > self.end() {
            return;
        }
        self.tail.drain(..(offset - self.base) as usize);
        self.base = offset;
        self.blob = blob.to_vec();
    }

    fn hang_up(&mut self) {
        self.hung_up = true;
        if self.status.is_some() {
            return;
        }
        let foreground = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
        for signal in [libc::SIGHUP, libc::SIGCONT] {
            unsafe { libc::killpg(self.child, signal) };
            if foreground > 0 && foreground != self.child {
                unsafe { libc::killpg(foreground, signal) };
            }
        }
    }
}

fn pollfd(fd: RawFd, events: libc::c_short) -> libc::pollfd {
    libc::pollfd { fd, events, revents: 0 }
}

extern "C" fn on_child(_: libc::c_int) {
    let fd = CHILD_EXITED.load(Ordering::Relaxed);
    if fd >= 0 {
        unsafe { libc::write(fd, [1u8].as_ptr().cast(), 1) };
    }
}

fn self_pipe() -> io::Result<(RawFd, RawFd)> {
    let mut fds = [0; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    for fd in fds {
        set_cloexec(fd);
        set_nonblocking(fd);
    }
    CHILD_EXITED.store(fds[1], Ordering::Relaxed);
    let handler: extern "C" fn(libc::c_int) = on_child;
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = handler as libc::sighandler_t;
    action.sa_flags = libc::SA_RESTART | libc::SA_NOCLDSTOP;
    unsafe { libc::sigaction(libc::SIGCHLD, &action, std::ptr::null_mut()) };
    Ok((fds[0], fds[1]))
}

fn set_cloexec(fd: RawFd) {
    unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
}

fn set_nonblocking(fd: RawFd) {
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
    }
}

fn cloexec_above_stderr() {
    let Ok(entries) = std::fs::read_dir("/dev/fd") else { return };
    let open: Vec<RawFd> = entries.flatten().filter_map(|entry| entry.file_name().to_str()?.parse().ok()).collect();
    for fd in open.into_iter().filter(|fd| *fd > 2) {
        set_cloexec(fd);
    }
}

fn start_child(request: &Request, slave: File) -> io::Result<libc::pid_t> {
    cloexec_above_stderr();
    let mut command = Command::new(&request.program);
    if request.login {
        let name = std::path::Path::new(&request.program).file_name().and_then(|name| name.to_str()).unwrap_or(&request.program);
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
    let size = libc::winsize { ws_row: rows, ws_col: cols, ws_xpixel: cols * 8, ws_ypixel: rows * 16 };
    if unsafe { libc::ioctl(slave.as_raw_fd(), libc::TIOCSWINSZ, &size) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((master, slave))
}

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
fn open_slave(_: &File) -> io::Result<File> {
    Err(io::ErrorKind::Unsupported.into())
}
