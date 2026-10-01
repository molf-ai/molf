use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;

use crate::wire::{self, Hello};

pub struct Held {
    pub hello: Hello,
    pub master: File,
    pub snapshot: Vec<u8>,
    pub tail: Vec<u8>,
    pub reader: Reader,
    pub control: Control,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Message {
    Out(Vec<u8>),
    Exit(i32),
}

pub enum Next {
    Message(Message),
    Idle,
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
                    wire::EXIT => Some(Message::Exit(payload.first_chunk::<4>().map(|bytes| i32::from_le_bytes(*bytes)).unwrap_or(0))),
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
                Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => return Ok(Next::Idle),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    }
}

pub struct Control(Mutex<UnixStream>);

impl Control {
    pub fn checkpoint(&self, offset: u64, blob: &[u8]) -> io::Result<()> {
        self.send(&wire::checkpoint(offset, blob))
    }

    pub fn checkpoint_with(&self, take: impl FnOnce() -> Option<(u64, Vec<u8>)>) -> io::Result<Option<u64>> {
        let mut stream = self.0.lock().unwrap();
        let Some((offset, blob)) = take() else { return Ok(None) };
        stream.write_all(&wire::checkpoint(offset, &blob))?;
        Ok(Some(offset))
    }

    pub fn abandon(&self) {
        let _ = self.0.lock().unwrap().shutdown(std::net::Shutdown::Both);
    }

    pub fn hang_up(&self) -> io::Result<()> {
        self.send(&wire::frame(wire::HANGUP, &[]))
    }

    pub fn release(&self) -> io::Result<()> {
        self.send(&wire::frame(wire::RELEASE, &[]))
    }

    fn send(&self, bytes: &[u8]) -> io::Result<()> {
        self.0.lock().unwrap().write_all(bytes)
    }
}

pub struct Spawn<'a> {
    pub socket: &'a Path,
    pub id: u64,
    pub incarnation: u32,
    pub cols: u16,
    pub rows: u16,
    pub login: bool,
    pub program: &'a str,
    pub args: &'a [String],
}

pub fn command(exe: &Path, spawn: &Spawn) -> Command {
    let mut command = Command::new(exe);
    command.arg(crate::FLAG).arg(spawn.socket).args([
        spawn.id.to_string(),
        spawn.incarnation.to_string(),
        spawn.cols.to_string(),
        spawn.rows.to_string(),
    ]);
    if spawn.login {
        command.arg("--login");
    }
    command.arg("--").arg(spawn.program).args(spawn.args);
    command
}

pub fn start(mut command: Command) -> io::Result<Held> {
    let (ours, theirs) = UnixStream::pair()?;
    for end in [&ours, &theirs] {
        unsafe { libc::fcntl(end.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    let given = theirs.as_raw_fd();
    unsafe {
        command.pre_exec(move || {
            let placed = if given == 3 { libc::fcntl(3, libc::F_SETFD, 0) } else { libc::dup2(given, 3) };
            if placed < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut intermediate = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    drop(theirs);
    intermediate.wait()?;
    handshake(ours)
}

pub fn connect(socket: &Path) -> io::Result<Held> {
    handshake(UnixStream::connect(socket)?)
}

fn handshake(stream: UnixStream) -> io::Result<Held> {
    let mut header = [0u8; wire::HEADER];
    let (mut got, fd) = wire::recv_with_fd(stream.as_raw_fd(), &mut header)?;
    if got == 0 {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the holder closed before saying hello"));
    }
    while got < header.len() {
        let count = (&stream).read(&mut header[got..])?;
        if count == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        got += count;
    }
    let len = u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
    let mut payload = vec![0u8; len];
    (&stream).read_exact(&mut payload)?;
    let master = fd.map(|fd| unsafe { File::from_raw_fd(fd) });
    match header[0] {
        wire::FAILED => {
            let errno = payload.first_chunk::<4>().map(|bytes| i32::from_le_bytes(*bytes)).unwrap_or(libc::EIO);
            return Err(io::Error::from_raw_os_error(errno));
        }
        wire::HELLO => {}
        other => return Err(io::Error::other(format!("the holder began with frame {other}"))),
    }
    let hello = Hello::decode(&payload).ok_or_else(|| io::Error::other("a hello the daemon cannot read"))?;
    if hello.version != crate::VERSION {
        return Err(io::Error::other(format!("holder protocol {} is not {}", hello.version, crate::VERSION)));
    }
    let master = master.ok_or_else(|| io::Error::other("the holder sent no terminal"))?;
    let mut reader = stream.try_clone()?;
    let snapshot = expect(&mut reader, wire::SNAPSHOT)?;
    let tail = expect(&mut reader, wire::OUT)?;
    Ok(Held { hello, master, snapshot, tail, reader: Reader { stream: reader, buffer: Vec::new() }, control: Control(Mutex::new(stream)) })
}

fn expect(stream: &mut UnixStream, tag: u8) -> io::Result<Vec<u8>> {
    match wire::read_frame(stream)? {
        Some((got, payload)) if got == tag => Ok(payload),
        Some((got, _)) => Err(io::Error::other(format!("expected frame {tag}, got {got}"))),
        None => Err(io::ErrorKind::UnexpectedEof.into()),
    }
}
