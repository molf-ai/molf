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

/// How long a holder has to say hello: one that does not answer within it
/// is not one to wait for at a daemon's start.
const HELLO_WITHIN: Duration = Duration::from_secs(5);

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
    pub id: u64,
    pub cols: u16,
    pub rows: u16,
    /// Windows: the folder of molf's own ConPTY, `None` for the system's.
    /// Unix has one pty and reads nothing here.
    pub conpty: Option<&'a Path>,
    pub program: &'a str,
    pub args: &'a [String],
}

/// The holder's command line; the caller adds the session's environment
/// and folder, which are the program's.
pub fn command(exe: &Path, spawn: &Spawn) -> Command {
    let mut command = Command::new(exe);
    command.arg(spawn.dir).args([spawn.id.to_string(), spawn.cols.to_string(), spawn.rows.to_string()]);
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

/// What a holder is started with on Windows (WIN5): no console, a process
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
/// started inside it, as the daemon is (WIN5).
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

/// Starts the holder and connects to it. `log` is its standard error. An
/// error means there is no program: the holder's own `failed` comes back as
/// the error it names, `NotFound` for a program that is not there.
pub fn start(mut command: Command, dir: &Path, id: u64, log: Option<File>) -> io::Result<Held> {
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(log.map_or_else(Stdio::null, Stdio::from));
    let mut child = spawn_holder(&mut command)?;
    let mut said = String::new();
    // To the end: the holder closes its standard output right after its
    // one line. On Unix the process started here has left by then, the
    // holder being its fork; on Windows it is the holder, and lives on.
    let read = child.stdout.take().map(|mut out| out.read_to_string(&mut said));
    #[cfg(unix)]
    let _ = child.wait();
    read.transpose()?;
    let line = said.lines().next().unwrap_or_default();
    match line.split_once(' ') {
        Some(("ready", pid)) => {
            let pid: u32 = pid.trim().parse().map_err(|_| io::Error::other(format!("holder said {line:?}")))?;
            // A holder that started its program and was not reached would
            // live on with it unseen, and the next daemon would bring back
            // a session nobody has: it is ended, as a hangup would.
            connect(&socket_path(dir, id, pid)).inspect_err(|_| end(pid))
        }
        Some(("failed", code)) => Err(io::Error::from_raw_os_error(code.trim().parse().unwrap_or(FAILED))),
        _ => Err(io::Error::other(format!("the holder said {line:?}"))),
    }
}

#[cfg(unix)]
const FAILED: i32 = libc::EIO;
#[cfg(windows)]
const FAILED: i32 = 1;

/// SIGTERM, which a holder takes for a hang-up.
#[cfg(unix)]
fn end(pid: u32) {
    unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
}

/// The holder's leave event — the Windows SIGTERM — or, when it has none,
/// its end outright.
#[cfg(windows)]
fn end(pid: u32) {
    use windows_sys::Win32::System::Threading::{
        EVENT_MODIFY_STATE, OpenEventW, OpenProcess, PROCESS_TERMINATE, SetEvent, TerminateProcess,
    };
    let name = crate::win::leave_event_name(pid);
    // SAFETY: a NUL-terminated name; the handle is owned right after.
    if let Ok(event) = crate::win::Handle::checked(unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) }) {
        // SAFETY: an event handle we own.
        unsafe { SetEvent(event.raw()) };
        return;
    }
    // SAFETY: a plain call; the handle is owned right after.
    if let Ok(process) = crate::win::Handle::checked(unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) }) {
        // SAFETY: a process handle we own.
        unsafe { TerminateProcess(process.raw(), 1) };
    }
}

pub use crate::{parse_socket_name, socket_path};

/// Why connecting to a holder failed.
#[derive(Debug)]
pub enum Refused {
    /// Nothing answered, or what answered said nothing a hello is made of.
    Io(io::Error),
    /// A hello of a version this daemon does not speak. It was told to hang
    /// up: a holder nobody takes is a session nobody sees.
    Version(Hello),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Io(error) => write!(f, "{error}"),
            Refused::Version(hello) => {
                write!(f, "holder protocol {} is outside {}..={}", hello.version, crate::VERSION_MIN, crate::VERSION)
            }
        }
    }
}

impl From<Refused> for io::Error {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::Io(error) => error,
            refused => io::Error::new(io::ErrorKind::InvalidData, refused.to_string()),
        }
    }
}

/// Connects to the holder at `socket`. Bounded: a holder that does not
/// answer within the timeout is not one to wait for at a daemon's start.
pub fn connect(socket: &Path) -> io::Result<Held> {
    connect_checked(socket).map_err(io::Error::from)
}

pub fn connect_checked(socket: &Path) -> Result<Held, Refused> {
    let stream = open(socket).map_err(Refused::Io)?;
    let mut frames = wire::FrameReader::new(wire::MAX_FRAME);
    #[cfg(unix)]
    let (hello, master) = hello(&stream).map_err(Refused::Io)?;
    #[cfg(windows)]
    let hello = {
        let payload = expect(&stream, &mut frames, wire::HELLO).map_err(Refused::Io)?;
        Hello::decode(&payload).ok_or_else(|| Refused::Io(io::Error::other("a hello cut short")))?
    };
    if !(crate::VERSION_MIN..=crate::VERSION).contains(&hello.version) {
        let _ = write_all(&stream, &wire::frame(wire::HANGUP, &[]));
        return Err(Refused::Version(hello));
    }
    #[cfg(unix)]
    let master = master.ok_or_else(|| Refused::Io(io::Error::other("the holder sent no terminal")))?;
    let (snapshot, note) = {
        let payload = expect(&stream, &mut frames, wire::KEPT).map_err(Refused::Io)?;
        let (snapshot, note) =
            wire::split_kept(&payload).ok_or_else(|| Refused::Io(io::Error::other("a KEPT frame cut short")))?;
        (snapshot.to_vec(), note.to_vec())
    };
    let tail = tail(&stream, &mut frames, &hello).map_err(Refused::Io)?;
    #[cfg(unix)]
    let reader = stream.try_clone().map_err(Refused::Io)?;
    #[cfg(windows)]
    let reader = stream.clone();
    Ok(Held {
        hello,
        #[cfg(unix)]
        master,
        snapshot,
        note,
        tail,
        // What came after the tail — live output, the exit — is already
        // in `frames`, and is the reader's.
        reader: Reader { stream: reader, frames },
        control: Control(Mutex::new(stream)),
    })
}

/// The tail, `hello.end - hello.base` bytes in as many `OUT` frames as
/// the holder cut it into.
fn tail(stream: &Stream, frames: &mut wire::FrameReader, hello: &Hello) -> io::Result<Vec<u8>> {
    let want = hello
        .end
        .checked_sub(hello.base)
        .and_then(|len| usize::try_from(len).ok())
        .ok_or_else(|| io::Error::other(format!("a tail from {} to {}", hello.base, hello.end)))?;
    let mut tail = Vec::with_capacity(want.min(wire::MAX_FRAME));
    while tail.len() < want {
        tail.extend(expect(stream, frames, wire::OUT)?);
    }
    if tail.len() > want {
        return Err(io::Error::other(format!("a tail of {} bytes, said to be {want}", tail.len())));
    }
    Ok(tail)
}

#[cfg(unix)]
fn open(socket: &Path) -> io::Result<Stream> {
    Stream::connect(socket)
}

/// The marker names the pipe; the pid in the marker's own name is the
/// holder the pipe must belong to.
#[cfg(windows)]
fn open(marker: &Path) -> io::Result<Stream> {
    let (_, pid) = parse_socket_name(marker).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, format!("not a holder's name: {}", marker.display()))
    })?;
    let name = std::fs::read_to_string(marker)?;
    Ok(std::sync::Arc::new(crate::pipe::Pipe::open(name.trim(), pid, HELLO_WITHIN)?))
}

/// The hello and the master that came with it. The descriptor arrives with
/// the frame's first byte, so the header is read by one `recvmsg`.
#[cfg(unix)]
fn hello(stream: &Stream) -> io::Result<(Hello, Option<File>)> {
    use std::os::fd::{AsRawFd, FromRawFd};
    stream.set_read_timeout(Some(HELLO_WITHIN))?;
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

/// The frame of `tag`, past any a later holder sends before it; each read
/// within `HELLO_WITHIN`.
fn expect(stream: &Stream, frames: &mut wire::FrameReader, tag: u8) -> io::Result<Vec<u8>> {
    loop {
        match frames.next_frame()? {
            Some((got, payload)) if got == tag => return Ok(payload.to_vec()),
            Some((got, _)) if got > wire::EXIT => continue,
            Some((got, _)) => return Err(io::Error::other(format!("expected frame {tag}, got {got}"))),
            None => {}
        }
        let mut chunk = [0u8; 64 * 1024];
        match read_some(stream, &mut chunk, Some(HELLO_WITHIN))? {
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
