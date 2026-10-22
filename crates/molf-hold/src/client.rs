//! The daemon's end: start a holder, connect to one, read what it says and
//! tell it what to keep.
//!
//! There is one way to a holder's session — through its socket, the way a
//! daemon that adopts it after a restart comes too. A session started a
//! moment ago is reached by the same path: a rare path is a path that rots.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

use crate::wire::{self, Hello};

/// A holder, connected.
pub struct Held {
    pub hello: Hello,
    /// The pty's master, passed with the hello. The daemon writes the
    /// program's input to it and sets its size; it never reads it.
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
    /// `waitpid`'s status.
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
    stream: UnixStream,
    buffer: Vec<u8>,
}

impl Reader {
    pub fn next(&mut self, idle: Option<Duration>) -> io::Result<Next> {
        loop {
            if let Some((tag, payload, used)) = wire::parse(&self.buffer) {
                let message = match tag {
                    wire::OUT => Some(Message::Out(payload.to_vec())),
                    wire::EXIT => Some(Message::Exit(status(payload))),
                    _ => None,
                };
                self.buffer.drain(..used);
                match message {
                    Some(message) => return Ok(Next::Message(message)),
                    None => continue,
                }
            }
            self.stream.set_read_timeout(idle)?;
            let mut chunk = [0u8; 64 * 1024];
            match self.stream.read(&mut chunk) {
                Ok(0) => return Ok(Next::Closed),
                Ok(count) => self.buffer.extend_from_slice(&chunk[..count]),
                Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                    return Ok(Next::Idle);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    }
}

fn status(payload: &[u8]) -> i32 {
    payload.first_chunk::<4>().map(|bytes| i32::from_le_bytes(*bytes)).unwrap_or(0)
}

/// What the daemon says to its holder. Shared by the threads of a session:
/// a frame is written whole under the lock.
pub struct Control(Mutex<UnixStream>);

impl Control {
    pub fn checkpoint(&self, offset: u64, blob: &[u8]) -> io::Result<()> {
        self.send(&wire::checkpoint(offset, blob))
    }

    /// A checkpoint whose offset and snapshot are taken under this lock, so
    /// two of them cannot reach the holder in the opposite order to the one
    /// they were taken in.
    pub fn checkpoint_with(&self, take: impl FnOnce() -> Option<(u64, Vec<u8>)>) -> io::Result<Option<u64>> {
        let mut stream = self.0.lock().unwrap();
        let Some((offset, blob)) = take() else { return Ok(None) };
        stream.write_all(&wire::checkpoint(offset, &blob))?;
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

    /// Lets go without a word, as a daemon that dies does: the holder keeps
    /// the session for the next one.
    pub fn abandon(&self) {
        let _ = self.0.lock().unwrap().shutdown(std::net::Shutdown::Both);
    }

    fn send(&self, bytes: &[u8]) -> io::Result<()> {
        self.0.lock().unwrap().write_all(bytes)
    }
}

/// How to start a holder.
pub struct Spawn<'a> {
    /// Where its socket goes: `runtime/h`.
    pub dir: &'a Path,
    pub id: u64,
    pub cols: u16,
    pub rows: u16,
    /// Started as a login shell (`-zsh`).
    pub login: bool,
    pub program: &'a str,
    pub args: &'a [String],
}

/// The holder's command line; the caller adds the session's environment
/// and folder, which are the program's.
pub fn command(exe: &Path, spawn: &Spawn) -> Command {
    let mut command = Command::new(exe);
    command.arg(spawn.dir).args([spawn.id.to_string(), spawn.cols.to_string(), spawn.rows.to_string()]);
    if spawn.login {
        command.arg("--login");
    }
    command.arg("--").arg(spawn.program).args(spawn.args);
    command
}

/// Starts the holder and connects to it. `log` is its standard error. An
/// error means there is no program: the holder's own `failed` comes back as
/// the error it names, `NotFound` for a program that is not there.
pub fn start(mut command: Command, dir: &Path, id: u64, log: Option<File>) -> io::Result<Held> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(log.map_or_else(Stdio::null, Stdio::from))
        .spawn()?;
    let mut said = String::new();
    // To the end: the holder closes its standard output right after its
    // one line, and the process started here has left by then.
    let read = child.stdout.take().map(|mut out| out.read_to_string(&mut said));
    let _ = child.wait();
    read.transpose()?;
    let line = said.lines().next().unwrap_or_default();
    match line.split_once(' ') {
        Some(("ready", pid)) => {
            let pid: u32 = pid.trim().parse().map_err(|_| io::Error::other(format!("holder said {line:?}")))?;
            // A holder that started its program and was not reached would
            // live on with it unseen, and the next daemon would bring back
            // a session nobody has: it is ended, as a hangup would.
            connect(&socket_path(dir, id, pid)).inspect_err(|_| unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGTERM);
            })
        }
        Some(("failed", errno)) => Err(io::Error::from_raw_os_error(errno.trim().parse().unwrap_or(libc::EIO))),
        _ => Err(io::Error::other(format!("the holder said {line:?}"))),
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
            Refused::Version(hello) => write!(
                f,
                "holder protocol {} is outside {}..={}",
                hello.version,
                crate::VERSION_MIN,
                crate::VERSION
            ),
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
    let stream = UnixStream::connect(socket).map_err(Refused::Io)?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).map_err(Refused::Io)?;
    let (hello, master) = hello(&stream).map_err(Refused::Io)?;
    if !(crate::VERSION_MIN..=crate::VERSION).contains(&hello.version) {
        let _ = (&stream).write_all(&wire::frame(wire::HANGUP, &[]));
        return Err(Refused::Version(hello));
    }
    let master = master.ok_or_else(|| Refused::Io(io::Error::other("the holder sent no terminal")))?;
    let mut reader = stream.try_clone().map_err(Refused::Io)?;
    let (snapshot, note) = {
        let payload = expect(&mut reader, wire::KEPT).map_err(Refused::Io)?;
        let (snapshot, note) =
            wire::split_kept(&payload).ok_or_else(|| Refused::Io(io::Error::other("a KEPT frame cut short")))?;
        (snapshot.to_vec(), note.to_vec())
    };
    let tail = expect(&mut reader, wire::OUT).map_err(Refused::Io)?;
    reader.set_read_timeout(None).map_err(Refused::Io)?;
    Ok(Held {
        hello,
        master,
        snapshot,
        note,
        tail,
        reader: Reader { stream: reader, buffer: Vec::new() },
        control: Control(Mutex::new(stream)),
    })
}

/// The hello and the master that came with it. The descriptor arrives with
/// the frame's first byte, so the header is read by one `recvmsg`.
fn hello(stream: &UnixStream) -> io::Result<(Hello, Option<File>)> {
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
    let mut payload = vec![0u8; len];
    (&*stream).read_exact(&mut payload)?;
    let hello = Hello::decode(&payload).ok_or_else(|| io::Error::other("a hello cut short"))?;
    Ok((hello, master))
}

/// The frame of `tag`, past any a later holder sends before it.
fn expect(stream: &mut UnixStream, tag: u8) -> io::Result<Vec<u8>> {
    loop {
        match wire::read_frame(stream)? {
            Some((got, payload)) if got == tag => return Ok(payload),
            Some((got, _)) if got > wire::EXIT => {}
            Some((got, _)) => return Err(io::Error::other(format!("expected frame {tag}, got {got}"))),
            None => return Err(io::ErrorKind::UnexpectedEof.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A later holder's frame is passed over, and a frame that comes in
    /// pieces is read whole: the two promises that let the protocol grow.
    #[test]
    fn the_reader_skips_what_it_does_not_know_and_waits_for_whole_frames() {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let mut reader = Reader { stream: ours, buffer: Vec::new() };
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
}
