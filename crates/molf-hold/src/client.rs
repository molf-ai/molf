//! The daemon's end: start a holder, connect to one, read what it says and
//! tell it what to keep.
//!
//! There is one way to a holder's session — through its socket, the way a
//! daemon that adopts it after a restart comes too. A session started a
//! moment ago is reached by the same path: a rare path is a path that rots.
//!
//! On Unix the socket is a unix socket and the pty's master comes with the
//! hello; on Windows it is a named pipe (`pipe.rs`), and input and size go
//! to the holder as frames (`Control::input`, `Control::resize`).

use std::{
    fs::File,
    io::{self, Read},
    path::Path,
    process::{Command, Stdio},
    sync::Mutex,
    time::Duration,
};

use crate::wire::{self, Hello};

/// How long a holder has for its `ready` line, and for each part of its
/// greeting: one that does not answer within it is not one to wait
/// for while a session starts or a daemon comes up.
pub const HELLO_WITHIN: Duration = Duration::from_secs(5);

/// The longest hello this daemon reads: a later holder's grows by fields,
/// not by kilobytes.
#[cfg(unix)]
const HELLO_MAX: usize = 64 << 10;

/// The connection to a holder.
#[cfg(unix)]
type Stream = std::os::unix::net::UnixStream;
#[cfg(windows)]
type Stream = std::sync::Arc<crate::pipe::Pipe>;

/// Some bytes, `Some(0)` at the end, `None` when nothing came within
/// `timeout`.
#[cfg(unix)]
fn read_some(stream: &Stream, buffer: &mut [u8], timeout: Option<Duration>) -> io::Result<Option<usize>> {
    // macOS refuses `SO_RCVTIMEO` with EINVAL once the other end has closed
    // (Linux does not). The read cannot block then — it returns what is left
    // and after that the end — so the deadline is not needed, and taking the
    // refusal for an error would report a holder that exited as a failure.
    // A zero timeout is the other EINVAL, std's own, and stays an error.
    if let Err(error) = stream.set_read_timeout(timeout)
        && (error.kind() != io::ErrorKind::InvalidInput || timeout.is_some_and(|t| t.is_zero()))
    {
        return Err(error);
    }
    loop {
        match (&*stream).read(buffer) {
            Ok(count) => return Ok(Some(count)),
            Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                return Ok(None);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

#[cfg(windows)]
fn read_some(stream: &Stream, buffer: &mut [u8], timeout: Option<Duration>) -> io::Result<Option<usize>> {
    stream.read(buffer, timeout)
}

#[cfg(unix)]
fn write_all(stream: &Stream, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    (&*stream).write_all(bytes)
}

#[cfg(windows)]
fn write_all(stream: &Stream, bytes: &[u8]) -> io::Result<()> {
    stream.write_all(bytes)
}

/// A holder, connected.
pub struct Held {
    pub hello: Hello,
    /// The pty's master, passed with the hello. The daemon writes the
    /// program's input to it and sets its size; it never reads it.
    #[cfg(unix)]
    pub master: File,
    pub snapshot: Vec<u8>,
    pub note: Vec<u8>,
    /// Output from `hello.base` to `hello.end`.
    pub tail: Vec<u8>,
    pub reader: Reader,
    pub control: Control,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Message {
    Out(Vec<u8>),
    /// `waitpid`'s status; the exit code on Windows.
    Exit(i32),
}

pub enum Next {
    Message(Message),
    /// Nothing for as long as was asked.
    Idle,
    /// The holder is gone.
    Closed,
}

pub struct Reader {
    stream: Stream,
    frames: wire::FrameReader,
}

impl Reader {
    /// The next message; an error for a frame that breaks the protocol —
    /// too long, or an `EXIT` too short to say how the program ended.
    pub fn next(&mut self, idle: Option<Duration>) -> io::Result<Next> {
        loop {
            match self.frames.next_frame()? {
                Some((wire::OUT, payload)) => return Ok(Next::Message(Message::Out(payload.to_vec()))),
                Some((wire::EXIT, payload)) => return Ok(Next::Message(Message::Exit(wire::exit_status(payload)?))),
                // A later holder's.
                Some(_) => continue,
                None => {}
            }
            let mut chunk = [0u8; 64 * 1024];
            match read_some(&self.stream, &mut chunk, idle)? {
                None => return Ok(Next::Idle),
                Some(0) => return Ok(Next::Closed),
                Some(count) => self.frames.push(&chunk[..count]),
            }
        }
    }
}

/// What the daemon says to its holder. Shared by the threads of a session:
/// a frame is written whole under the lock.
pub struct Control(Mutex<Stream>);

/// Input goes in frames of at most this: a paste of megabytes is not one
/// allocation of that size in the holder.
const INPUT_FRAME: usize = 64 * 1024;

/// The largest snapshot a checkpoint carries: a frame, less its tag and the
/// offset.
pub const MOST_CHECKPOINTED: usize = wire::MAX_FRAME - wire::HEADER - 8;

impl Control {
    pub fn checkpoint(&self, offset: u64, blob: &[u8]) -> io::Result<()> {
        self.send(&wire::checkpoint(offset, blob))
    }

    /// A checkpoint whose offset and snapshot are taken under this lock, so
    /// two of them cannot reach the holder in the opposite order to the one
    /// they were taken in.
    pub fn checkpoint_with(&self, take: impl FnOnce() -> Option<(u64, Vec<u8>)>) -> io::Result<Option<u64>> {
        let stream = self.0.lock().unwrap();
        let Some((offset, blob)) = take() else { return Ok(None) };
        write_all(&stream, &wire::checkpoint(offset, &blob))?;
        Ok(Some(offset))
    }

    pub fn note(&self, blob: &[u8]) -> io::Result<()> {
        self.send(&wire::frame(wire::NOTE, blob))
    }

    pub fn hang_up(&self) -> io::Result<()> {
        self.send(&wire::frame(wire::HANGUP, &[]))
    }

    pub fn release(&self) -> io::Result<()> {
        self.send(&wire::frame(wire::RELEASE, &[]))
    }

    /// Bytes for the program, where only the holder can write them
    /// (Windows).
    pub fn input(&self, bytes: &[u8]) -> io::Result<()> {
        let stream = self.0.lock().unwrap();
        for chunk in bytes.chunks(INPUT_FRAME) {
            write_all(&stream, &wire::frame(wire::INPUT, chunk))?;
        }
        Ok(())
    }

    /// The terminal's size, where only the holder can set it (Windows).
    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        self.send(&wire::resize(cols, rows))
    }

    /// Lets go without a word, as a daemon that dies does: the holder keeps
    /// the session for the next one.
    #[cfg(unix)]
    pub fn abandon(&self) {
        let _ = self.0.lock().unwrap().shutdown(std::net::Shutdown::Both);
    }

    /// Lets go without a word: what is pending on the pipe ends, and the
    /// handle closes with the session. The holder takes the next daemon
    /// whether or not it has seen this one go.
    #[cfg(windows)]
    pub fn abandon(&self) {
        self.0.lock().unwrap().cancel();
    }

    fn send(&self, bytes: &[u8]) -> io::Result<()> {
        write_all(&self.0.lock().unwrap(), bytes)
    }
}

/// How to start a holder.
pub struct Spawn<'a> {
    /// Where its socket goes: `runtime/h`.
    pub dir: &'a Path,
    /// What it listens under ([`crate::new_name`]).
    pub name: &'a str,
    pub id: u64,
    pub cols: u16,
    pub rows: u16,
    /// Windows: the folder of molf's own ConPTY, `None` for the system's.
    /// Unix has one pty and reads nothing here.
    pub conpty: Option<&'a Path>,
    pub program: &'a str,
    pub args: &'a [String],
}

impl Spawn<'_> {
    /// Where the holder listens: what [`start`] connects to.
    pub fn path(&self) -> std::path::PathBuf {
        crate::holder_path(self.dir, self.name)
    }
}

/// The holder's command line; the caller adds the session's environment
/// and folder, which are the program's.
pub fn command(exe: &Path, spawn: &Spawn) -> Command {
    let mut command = Command::new(exe);
    command.arg(spawn.dir).args([spawn.id.to_string(), spawn.cols.to_string(), spawn.rows.to_string()]);
    command.args(["--name", spawn.name]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.arg("--conpty");
        match spawn.conpty {
            Some(dir) => command.arg(dir),
            None => command.arg("system"),
        };
        command.creation_flags(DETACHED);
    }
    command.arg("--").arg(spawn.program).args(spawn.args);
    command
}

/// What a holder is started with on Windows: no console, a process
/// group of its own, out of the daemon's job — whatever the daemon's end,
/// the holder is not in it.
#[cfg(windows)]
const DETACHED: u32 = windows_sys::Win32::System::Threading::DETACHED_PROCESS
    | windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP
    | windows_sys::Win32::System::Threading::CREATE_BREAKAWAY_FROM_JOB;

#[cfg(unix)]
fn spawn_holder(command: &mut Command) -> io::Result<std::process::Child> {
    command.spawn()
}

/// A job that forbids leaving it refuses the breakaway: the holder is then
/// started inside it, as the daemon is.
#[cfg(windows)]
fn spawn_holder(command: &mut Command) -> io::Result<std::process::Child> {
    use std::os::windows::process::CommandExt as _;
    match command.spawn() {
        Err(error) if error.raw_os_error() == Some(windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED as i32) => {
            command.creation_flags(DETACHED & !windows_sys::Win32::System::Threading::CREATE_BREAKAWAY_FROM_JOB);
            command.spawn()
        }
        other => other,
    }
}

/// Starts the holder and connects to it at `path` ([`Spawn::path`]): [`spawn`]
/// and [`Starting::finish`] in one, for a process that starts nothing else
/// meanwhile.
pub fn start(command: Command, path: &Path, log: Option<File>) -> io::Result<Held> {
    spawn(command, log)?.finish(path)
}

/// A holder's process, started, its `ready` not yet read.
pub struct Starting {
    child: std::process::Child,
}

/// Starts the holder. `log` is its standard error. Only this is a moment
/// in which another start must not happen on Windows (`spawn_guard` in
/// `molf-session`): the pipe the holder answers on is inheritable while
/// `CreateProcess` runs, and the daemon's own end of it never is.
pub fn spawn(mut command: Command, log: Option<File>) -> io::Result<Starting> {
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(log.map_or_else(Stdio::null, Stdio::from));
    Ok(Starting { child: spawn_holder(&mut command)? })
}

impl Starting {
    /// Reads the holder's line and connects to it at `path`. An error means
    /// there is no program: the holder's own `failed` comes back as the
    /// error it names, `NotFound` for a program that is not there.
    ///
    /// A holder that said `ready` and was not reached is not ended from
    /// here: it hangs its program up itself when nobody has connected by
    /// its birth deadline. Nothing the daemon could aim at it would
    /// be surer — the name is all it knows, and the pid behind a name is a
    /// guess.
    pub fn finish(self, path: &Path) -> io::Result<Held> {
        let mut child = self.child;
        let said = child.stdout.take().map(|out| read_line(out, HELLO_WITHIN)).transpose();
        if said.is_err() {
            // Nothing within the time: the process started here is ended by
            // its own handle — unreaped, its pid is nobody else's yet. On
            // Unix that is the holder before its fork, or a zombie after it.
            let _ = child.kill();
        }
        // On Unix the process started here leaves at once, the holder being
        // its fork; on Windows it is the holder, and lives on.
        #[cfg(unix)]
        let _ = child.wait();
        let said = said?.unwrap_or_default();
        let line = said.lines().next().unwrap_or_default().trim();
        match line.split_once(' ') {
            None if line == "ready" => match connect(path, HELLO_WITHIN) {
                Ok(held) => Ok(held),
                Err(Refused::Silent(silent)) => {
                    let _ = silent.end();
                    Err(io::ErrorKind::TimedOut.into())
                }
                Err(Refused::Broken(error, connection)) => {
                    connection.hang_up();
                    Err(error)
                }
                Err(refused) => Err(refused.into()),
            },
            Some(("failed", code)) => Err(io::Error::from_raw_os_error(code.trim().parse().unwrap_or(FAILED))),
            _ => Err(io::Error::other(format!("the holder said {line:?}"))),
        }
    }
}

#[cfg(unix)]
const FAILED: i32 = libc::EIO;
#[cfg(windows)]
const FAILED: i32 = 1;

/// The holder's one line, read to its end — the holder closes its output
/// right after it — within `within`: a holder stuck before its line must
/// not hold up the daemon that is starting a session.
#[cfg(unix)]
fn read_line(out: std::process::ChildStdout, within: Duration) -> io::Result<String> {
    use std::os::fd::AsRawFd;
    let deadline = std::time::Instant::now() + within;
    let mut said = Vec::new();
    let mut out = out;
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "the holder said nothing within its time"));
        }
        let mut poll = libc::pollfd { fd: out.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        let ms = i32::try_from(left.as_millis() + 1).unwrap_or(i32::MAX);
        if unsafe { libc::poll(&mut poll, 1, ms) } < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        if poll.revents == 0 {
            continue;
        }
        let mut chunk = [0u8; 256];
        match out.read(&mut chunk) {
            Ok(0) => return Ok(String::from_utf8_lossy(&said).into_owned()),
            Ok(count) => said.extend_from_slice(&chunk[..count]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

/// Windows has no `poll` for an anonymous pipe: a thread reads, and the
/// wait is on its answer. A thread left behind past the deadline ends when
/// the holder closes its output, at the latest when it leaves.
#[cfg(windows)]
fn read_line(mut out: std::process::ChildStdout, within: Duration) -> io::Result<String> {
    let (send, said) = std::sync::mpsc::channel();
    std::thread::Builder::new().name("holder-ready".into()).spawn(move || {
        let mut text = String::new();
        let _ = send.send(out.read_to_string(&mut text).map(|_| text));
    })?;
    said.recv_timeout(within)
        .unwrap_or_else(|_| Err(io::Error::new(io::ErrorKind::TimedOut, "the holder said nothing within its time")))
}

/// A connection to a holder that a daemon cannot take, given back so that
/// the caller decides how the holder ends — the only two ways there are.
pub struct Connection(Stream);

impl Connection {
    /// `HANGUP`: the holder ends its program and leaves.
    pub fn hang_up(self) {
        let _ = write_all(&self.0, &wire::frame(wire::HANGUP, &[]));
    }

    /// SIGKILL — `TerminateProcess` on Windows — to the holder at the other
    /// end, for one that took the connection and said nothing: a wedged
    /// holder reads no frame. See [`end_unresponsive`].
    pub fn end(self) -> io::Result<()> {
        end_unresponsive(&self.0)
    }
}

/// Ends the holder at the other end of `stream`, pinned through the
/// connection while it is up (`peer::kill_pinned`): never by a pid read
/// from a name, which may by now be any process's.
#[cfg(unix)]
pub fn end_unresponsive(stream: &Stream) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    crate::peer::kill_pinned(stream.as_raw_fd())
}

#[cfg(windows)]
pub fn end_unresponsive(stream: &Stream) -> io::Result<()> {
    crate::peer::kill_pinned(stream)
}

/// Why connecting to a holder did not give a session.
pub enum Refused {
    /// Nobody listens under the name: the holder has left, and only its
    /// name is still there (`ECONNREFUSED`, or nothing there at all).
    Stale(io::Error),
    /// The holder is another user's: not this daemon's to take or end.
    Stranger,
    /// It took the connection and did not greet within the time: wedged or
    /// stopped. Not taken; the caller ends it ([`Connection::end`]).
    Silent(Connection),
    /// A holder that needs a newer daemon than this one (`min_daemon`). The
    /// connection is closed without a word: the session goes on for a
    /// daemon that can read it.
    Newer(Hello),
    /// It greeted and then broke the protocol: not one to keep. The caller
    /// may hang it up ([`Connection::hang_up`]).
    Broken(io::Error, Connection),
    /// Nothing a greeting is made of: the other end closed, or said
    /// something that is no hello.
    Io(io::Error),
}

impl std::fmt::Debug for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self}")
    }
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Stale(error) => write!(f, "nobody listens: {error}"),
            Refused::Stranger => write!(f, "the holder runs as another user"),
            Refused::Silent(_) => write!(f, "the holder said nothing within its time"),
            Refused::Newer(hello) => {
                write!(f, "the holder needs daemon protocol {}; this one speaks {}", hello.min_daemon, crate::VERSION)
            }
            Refused::Broken(error, _) | Refused::Io(error) => write!(f, "{error}"),
        }
    }
}

impl From<Refused> for io::Error {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::Stale(error) | Refused::Io(error) | Refused::Broken(error, _) => error,
            Refused::Stranger => io::Error::new(io::ErrorKind::PermissionDenied, refused.to_string()),
            Refused::Silent(_) => io::Error::new(io::ErrorKind::TimedOut, refused.to_string()),
            Refused::Newer(_) => io::Error::new(io::ErrorKind::Unsupported, refused.to_string()),
        }
    }
}

/// Connects to the holder at `path`, waiting at most `within` for each
/// part of its greeting: a holder that does not answer in it is not one to
/// wait for at a daemon's start.
pub fn connect(path: &Path, within: Duration) -> Result<Held, Refused> {
    let stream = open(path, within)
        .map_err(|error| if is_stale(&error) { Refused::Stale(error) } else { Refused::Io(error) })?;
    match own_user(&stream) {
        Ok(true) => {}
        Ok(false) => return Err(Refused::Stranger),
        Err(error) => return Err(Refused::Io(error)),
    }
    let mut frames = wire::FrameReader::new(wire::MAX_FRAME);
    let hello = match greet(&stream, &mut frames, within) {
        Ok(hello) => hello,
        Err(error) if is_timeout(&error) => return Err(Refused::Silent(Connection(stream))),
        Err(error) => return Err(Refused::Io(error)),
    };
    #[cfg(unix)]
    let (hello, master) = hello;
    if hello.min_daemon > crate::VERSION {
        return Err(Refused::Newer(hello));
    }
    let kept = (|| -> io::Result<Held> {
        #[cfg(unix)]
        let master = master.ok_or_else(|| io::Error::other("the holder sent no terminal"))?;
        let payload = expect(&stream, &mut frames, wire::KEPT, within)?;
        let (snapshot, note) = wire::split_kept(&payload).ok_or_else(|| io::Error::other("a KEPT frame cut short"))?;
        let (snapshot, note) = (snapshot.to_vec(), note.to_vec());
        let tail = tail(&stream, &mut frames, &hello, within)?;
        Ok(Held {
            hello,
            #[cfg(unix)]
            master,
            snapshot,
            note,
            tail,
            // What came after the tail — live output, the exit — is
            // already in `frames`, and is the reader's.
            reader: Reader { stream: duplicate(&stream)?, frames },
            control: Control(Mutex::new(duplicate(&stream)?)),
        })
    })();
    kept.map_err(|error| {
        if is_timeout(&error) {
            Refused::Silent(Connection(stream))
        } else {
            Refused::Broken(error, Connection(stream))
        }
    })
}

fn is_timeout(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock)
}

/// Nobody listens under the name: on Unix a socket file nobody has open
/// (`ECONNREFUSED`) or no file; on Windows no pipe of the name, or no
/// marker.
fn is_stale(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound)
}

#[cfg(unix)]
fn own_user(stream: &Stream) -> io::Result<bool> {
    use std::os::fd::AsRawFd;
    crate::peer::is_own_user(stream.as_raw_fd())
}

#[cfg(windows)]
fn own_user(stream: &Stream) -> io::Result<bool> {
    crate::peer::is_own_user_server(stream)
}

#[cfg(unix)]
fn duplicate(stream: &Stream) -> io::Result<Stream> {
    stream.try_clone()
}

#[cfg(windows)]
fn duplicate(stream: &Stream) -> io::Result<Stream> {
    Ok(stream.clone())
}

/// The tail, `hello.end - hello.base` bytes in as many `OUT` frames as
/// the holder cut it into.
fn tail(stream: &Stream, frames: &mut wire::FrameReader, hello: &Hello, within: Duration) -> io::Result<Vec<u8>> {
    let want = hello
        .end
        .checked_sub(hello.base)
        .and_then(|len| usize::try_from(len).ok())
        .ok_or_else(|| io::Error::other(format!("a tail from {} to {}", hello.base, hello.end)))?;
    let mut tail = Vec::with_capacity(want.min(wire::MAX_FRAME));
    while tail.len() < want {
        tail.extend(expect(stream, frames, wire::OUT, within)?);
    }
    if tail.len() > want {
        return Err(io::Error::other(format!("a tail of {} bytes, said to be {want}", tail.len())));
    }
    Ok(tail)
}

#[cfg(unix)]
fn open(socket: &Path, _within: Duration) -> io::Result<Stream> {
    Stream::connect(socket)
}

/// The marker's name is the pipe's: `\\.\pipe\molf-<SID>-<name>`. A marker
/// whose pipe is not there is a holder gone.
#[cfg(windows)]
fn open(marker: &Path, within: Duration) -> io::Result<Stream> {
    let name =
        marker.file_stem().and_then(|stem| stem.to_str()).filter(|name| crate::is_name(name)).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, format!("not a holder's name: {}", marker.display()))
        })?;
    // No pipe of the name is ERROR_FILE_NOT_FOUND, which std reads as
    // `NotFound`: the stale name `is_stale` looks for.
    Ok(std::sync::Arc::new(crate::pipe::Pipe::open(&crate::pipe::name(name)?, within)?))
}

/// The greeting's first frame: the hello — on Unix with the pty's master,
/// which arrives with the frame's first byte, so the header is read by one
/// `recvmsg`.
#[cfg(unix)]
fn greet(stream: &Stream, _frames: &mut wire::FrameReader, within: Duration) -> io::Result<(Hello, Option<File>)> {
    use std::os::fd::{AsRawFd, FromRawFd};
    stream.set_read_timeout(Some(within))?;
    let mut header = [0u8; wire::HEADER];
    let (mut got, fd) = wire::recv_with_fd(stream.as_raw_fd(), &mut header)?;
    let master = fd.map(|fd| unsafe { File::from_raw_fd(fd) });
    if got == 0 {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the holder closed before saying hello"));
    }
    while got < header.len() {
        let count = (&*stream).read(&mut header[got..])?;
        if count == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        got += count;
    }
    if header[0] != wire::HELLO {
        return Err(io::Error::other(format!("the holder began with frame {}", header[0])));
    }
    let len = u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
    // A hello is tens of bytes; a length past this is not one.
    if len > HELLO_MAX {
        return Err(wire::Protocol::TooLong { tag: wire::HELLO, len }.into());
    }
    let mut payload = vec![0u8; len];
    (&*stream).read_exact(&mut payload)?;
    let hello = Hello::decode(&payload).ok_or_else(|| io::Error::other("a hello cut short"))?;
    Ok((hello, master))
}

#[cfg(windows)]
fn greet(stream: &Stream, frames: &mut wire::FrameReader, within: Duration) -> io::Result<Hello> {
    let payload = expect(stream, frames, wire::HELLO, within)?;
    Hello::decode(&payload).ok_or_else(|| io::Error::other("a hello cut short"))
}

/// The frame of `tag`, past any a later holder sends before it; each read
/// within `within`.
fn expect(stream: &Stream, frames: &mut wire::FrameReader, tag: u8, within: Duration) -> io::Result<Vec<u8>> {
    loop {
        match frames.next_frame()? {
            Some((got, payload)) if got == tag => return Ok(payload.to_vec()),
            Some((got, _)) if got > wire::EXIT => continue,
            Some((got, _)) => return Err(io::Error::other(format!("expected frame {tag}, got {got}"))),
            None => {}
        }
        let mut chunk = [0u8; 64 * 1024];
        match read_some(stream, &mut chunk, Some(within))? {
            None => return Err(io::ErrorKind::TimedOut.into()),
            Some(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Some(count) => frames.push(&chunk[..count]),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::io::Write;

    use super::*;

    /// A later holder's frame is passed over, and a frame that comes in
    /// pieces is read whole: the two promises that let the protocol grow.
    #[test]
    fn the_reader_skips_what_it_does_not_know_and_waits_for_whole_frames() {
        let (ours, mut theirs) = Stream::pair().unwrap();
        let mut reader = Reader { stream: ours, frames: wire::FrameReader::new(wire::MAX_FRAME) };
        let out = wire::frame(wire::OUT, b"hello");
        theirs.write_all(&wire::frame(99, b"from a later holder")).unwrap();
        theirs.write_all(&out[..3]).unwrap();
        let idle = Some(Duration::from_millis(50));
        assert!(matches!(reader.next(idle).unwrap(), Next::Idle), "half a frame is not a message");
        theirs.write_all(&out[3..]).unwrap();
        theirs.write_all(&wire::frame(wire::EXIT, &256i32.to_le_bytes())).unwrap();
        assert!(matches!(reader.next(idle).unwrap(), Next::Message(Message::Out(bytes)) if bytes == b"hello"));
        assert!(matches!(reader.next(idle).unwrap(), Next::Message(Message::Exit(256))));
        drop(theirs);
        assert!(matches!(reader.next(idle).unwrap(), Next::Closed));
    }

    /// An exit too short to say how the program ended is an error, not a
    /// status of 0; so is a frame longer than any holder sends.
    #[test]
    fn the_reader_refuses_what_breaks_the_protocol() {
        let (ours, mut theirs) = Stream::pair().unwrap();
        let mut reader = Reader { stream: ours, frames: wire::FrameReader::new(wire::MAX_FRAME) };
        theirs.write_all(&wire::frame(wire::EXIT, &[1, 0])).unwrap();
        let error = reader.next(Some(Duration::from_millis(50))).err().expect("refused");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);

        let (ours, mut theirs) = Stream::pair().unwrap();
        let mut reader = Reader { stream: ours, frames: wire::FrameReader::new(wire::MAX_FRAME) };
        theirs.write_all(&[wire::OUT, 0xff, 0xff, 0xff, 0x7f]).unwrap();
        let error = reader.next(Some(Duration::from_millis(50))).err().expect("refused");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
}
