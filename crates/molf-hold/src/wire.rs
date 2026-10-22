//! The holder's protocol: a frame is a tag (`u8`), a length (`u32` LE) and
//! that many bytes. Integers are little-endian.
//!
//! A holder lives with the code it was started with, so the protocol only
//! grows: new tags, new fields at the end of a frame. Both sides skip a tag
//! they do not know and read a frame longer than they expect. `HELLO` and
//! `HANGUP` never change meaning. A daemon never ends a holder over its
//! version: one whose `min_daemon` is past the daemon's is left running for
//! a daemon that can read it (D313).

use std::io;

// Holder → daemon.
pub const HELLO: u8 = 1;
/// The last snapshot and the last note the daemon left.
pub const KEPT: u8 = 2;
pub const OUT: u8 = 3;
pub const EXIT: u8 = 4;

// Daemon → holder.
/// Everything before an offset is covered by a snapshot: drop it.
pub const CHECKPOINT: u8 = 16;
/// The daemon's description of the session, kept and handed back unread.
pub const NOTE: u8 = 17;
/// End the program.
pub const HANGUP: u8 = 18;
/// Leave once the program has ended.
pub const RELEASE: u8 = 19;
/// Windows: bytes for the program, which only the console's owner can write.
pub const INPUT: u8 = 20;
/// Windows: `cols`, `rows` — `ResizePseudoConsole` works only for its owner.
pub const RESIZE: u8 = 21;

pub const HEADER: usize = 5;

/// The longest frame either side accepts. The largest real one is a
/// snapshot of a full scrollback, a few MiB; a length past this is garbage
/// or not a holder at all, and is not something to allocate for.
pub const MAX_FRAME: usize = 256 << 20;

/// The tail a holder hands a new daemon goes in `OUT` frames of at most
/// this, not one frame of up to 64 MiB: neither side allocates the whole
/// tail for one frame.
pub const OUT_CHUNK: usize = 1 << 20;

/// What a holder says first. On Unix the pty's master travels with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hello {
    pub version: u16,
    pub id: u64,
    /// The program's pid.
    pub child: i32,
    /// Where the snapshot ends: the first byte of output it does not cover.
    pub base: u64,
    /// How many bytes of output there have been in all.
    pub end: u64,
    /// The program's status (`waitpid`'s, or the exit code on Windows) when
    /// it ended while no daemon listened.
    pub exit: Option<i32>,
    /// Output between the snapshot and `base` was dropped: the daemon
    /// before fell behind with its checkpoints and the tail hit its cap.
    /// The next daemon starts the screen clean and says so.
    pub lost: bool,
    /// The oldest daemon protocol that reads this holder right
    /// ([`crate::MIN_DAEMON`]). A daemon older than that closes the
    /// connection without a word and leaves the session running.
    pub min_daemon: u16,
}

impl Hello {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(37);
        out.extend(self.version.to_le_bytes());
        out.extend(self.id.to_le_bytes());
        out.extend(self.child.to_le_bytes());
        out.extend(self.base.to_le_bytes());
        out.extend(self.end.to_le_bytes());
        out.push(self.exit.is_some() as u8);
        out.extend(self.exit.unwrap_or(0).to_le_bytes());
        out.push(self.lost as u8);
        out.extend(self.min_daemon.to_le_bytes());
        out
    }

    /// Reads the fields this version knows; anything after them is a later
    /// version's and is left alone. `lost` and `min_daemon` came later than
    /// the rest: a hello without them lost nothing and is read by any
    /// daemon.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let mut at = Cursor(bytes);
        let version = u16::from_le_bytes(at.take()?);
        let id = u64::from_le_bytes(at.take()?);
        let child = i32::from_le_bytes(at.take()?);
        let base = u64::from_le_bytes(at.take()?);
        let end = u64::from_le_bytes(at.take()?);
        let [flag] = at.take()?;
        let status = i32::from_le_bytes(at.take()?);
        let lost = at.take::<1>().is_some_and(|[lost]| lost != 0);
        let min_daemon = at.take().map_or(1, u16::from_le_bytes);
        Some(Hello { version, id, child, base, end, exit: (flag != 0).then_some(status), lost, min_daemon })
    }
}

struct Cursor<'a>(&'a [u8]);

impl Cursor<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk::<N>()?;
        self.0 = rest;
        Some(*head)
    }
}

pub fn frame(tag: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER + payload.len());
    out.push(tag);
    out.extend((payload.len() as u32).to_le_bytes());
    out.extend(payload);
    out
}

/// `KEPT`: the snapshot, length first, then the note to the end.
pub fn kept(snapshot: &[u8], note: &[u8]) -> Vec<u8> {
    let mut payload = Vec::with_capacity(4 + snapshot.len() + note.len());
    payload.extend((snapshot.len() as u32).to_le_bytes());
    payload.extend(snapshot);
    payload.extend(note);
    frame(KEPT, &payload)
}

pub fn split_kept(payload: &[u8]) -> Option<(&[u8], &[u8])> {
    let (len, rest) = payload.split_first_chunk::<4>()?;
    rest.split_at_checked(u32::from_le_bytes(*len) as usize)
}

pub fn checkpoint(offset: u64, blob: &[u8]) -> Vec<u8> {
    let mut payload = Vec::with_capacity(8 + blob.len());
    payload.extend(offset.to_le_bytes());
    payload.extend(blob);
    frame(CHECKPOINT, &payload)
}

pub fn split_checkpoint(payload: &[u8]) -> Option<(u64, &[u8])> {
    let (offset, blob) = payload.split_first_chunk::<8>()?;
    Some((u64::from_le_bytes(*offset), blob))
}

/// `RESIZE`: columns, then rows.
pub fn resize(cols: u16, rows: u16) -> Vec<u8> {
    let mut payload = Vec::with_capacity(4);
    payload.extend(cols.to_le_bytes());
    payload.extend(rows.to_le_bytes());
    frame(RESIZE, &payload)
}

pub fn split_resize(payload: &[u8]) -> Option<(u16, u16)> {
    let (cols, rest) = payload.split_first_chunk::<2>()?;
    let rows = rest.first_chunk::<2>()?;
    Some((u16::from_le_bytes(*cols), u16::from_le_bytes(*rows)))
}

/// `EXIT`'s status. Short is an error, not 0: a status made up is a program
/// reported as having ended well.
pub fn exit_status(payload: &[u8]) -> Result<i32, Protocol> {
    payload.first_chunk::<4>().map(|bytes| i32::from_le_bytes(*bytes)).ok_or(Protocol::Short { tag: EXIT })
}

/// One whole frame at the start of `buffer`: its tag, payload and length.
/// The Windows holder's, until it reads through [`FrameReader`] too.
#[cfg(windows)]
pub fn parse(buffer: &[u8]) -> Option<(u8, &[u8], usize)> {
    let (header, rest) = buffer.split_first_chunk::<HEADER>()?;
    let len = u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
    (rest.len() >= len).then(|| (header[0], &rest[..len], HEADER + len))
}

/// What the other end said that is not the protocol. Either side drops the
/// connection on it: nothing after a broken frame can be trusted to start
/// where a frame starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    /// A length past [`MAX_FRAME`].
    TooLong { tag: u8, len: usize },
    /// A frame this side knows, shorter than its fields.
    Short { tag: u8 },
}

impl std::fmt::Display for Protocol {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Protocol::TooLong { tag, len } => write!(f, "frame {tag} of {len} bytes is longer than any sent"),
            Protocol::Short { tag } => write!(f, "frame {tag} cut short"),
        }
    }
}

impl std::error::Error for Protocol {}

impl From<Protocol> for io::Error {
    fn from(protocol: Protocol) -> Self {
        io::Error::new(io::ErrorKind::InvalidData, protocol)
    }
}

/// Frames out of a byte stream that arrives in pieces. Read from a cursor,
/// not drained from the front per frame — a 64 MiB tail in 1 MiB frames
/// moved down 63 times is the quadratic copy the holder's queue once had —
/// and compacted only when the consumed part is the larger half.
#[derive(Debug)]
pub struct FrameReader {
    buffer: Vec<u8>,
    at: usize,
    max: usize,
}

impl FrameReader {
    pub fn new(max: usize) -> Self {
        Self { buffer: Vec::new(), at: 0, max }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        if self.at == self.buffer.len() {
            self.buffer.clear();
            self.at = 0;
        } else if self.at > self.buffer.len() / 2 {
            self.buffer.drain(..self.at);
            self.at = 0;
        }
        self.buffer.extend_from_slice(bytes);
    }

    /// The next whole frame, `None` until one has arrived. A length past
    /// the limit is an error at once, before its bytes come.
    pub fn next_frame(&mut self) -> Result<Option<(u8, &[u8])>, Protocol> {
        let Some((header, rest)) = self.buffer[self.at..].split_first_chunk::<HEADER>() else { return Ok(None) };
        let (tag, len) = (header[0], u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize);
        if len > self.max {
            return Err(Protocol::TooLong { tag, len });
        }
        if rest.len() < len {
            return Ok(None);
        }
        let start = self.at + HEADER;
        self.at = start + len;
        Ok(Some((tag, &self.buffer[start..start + len])))
    }

    /// Bytes received and not yet handed out as a frame.
    pub fn buffered(&self) -> usize {
        self.buffer.len() - self.at
    }
}

#[cfg(unix)]
pub use fd::{recv_with_fd, send_with_fd};

/// A descriptor beside the bytes (`SCM_RIGHTS`): how the master reaches the
/// daemon.
#[cfg(unix)]
mod fd {
    use std::io;
    use std::os::fd::RawFd;

    pub fn send_with_fd(socket: RawFd, bytes: &[u8], fd: RawFd) -> io::Result<()> {
        let space = unsafe { libc::CMSG_SPACE(std::mem::size_of::<RawFd>() as u32) } as usize;
        let mut control = vec![0u8; space];
        let mut iov = libc::iovec { iov_base: bytes.as_ptr() as *mut _, iov_len: bytes.len() };
        let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
        message.msg_iov = &mut iov;
        message.msg_iovlen = 1;
        message.msg_control = control.as_mut_ptr().cast();
        message.msg_controllen = space as _;
        // SAFETY: the control buffer is CMSG_SPACE bytes for one descriptor,
        // which is what the first header describes.
        unsafe {
            let header = libc::CMSG_FIRSTHDR(&message);
            (*header).cmsg_level = libc::SOL_SOCKET;
            (*header).cmsg_type = libc::SCM_RIGHTS;
            (*header).cmsg_len = libc::CMSG_LEN(std::mem::size_of::<RawFd>() as u32) as _;
            std::ptr::write_unaligned(libc::CMSG_DATA(header).cast::<RawFd>(), fd);
        }
        let sent = loop {
            let sent = unsafe { libc::sendmsg(socket, &message, 0) };
            if sent >= 0 {
                break sent as usize;
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        };
        write_all(socket, &bytes[sent..])
    }

    /// Reads what one `recvmsg` gives, and the descriptor if one came. The
    /// descriptor is made close-on-exec at once: no program the daemon starts
    /// may hold another session's terminal.
    pub fn recv_with_fd(socket: RawFd, buffer: &mut [u8]) -> io::Result<(usize, Option<RawFd>)> {
        let space = unsafe { libc::CMSG_SPACE(std::mem::size_of::<RawFd>() as u32) } as usize;
        let mut control = vec![0u8; space];
        let mut iov = libc::iovec { iov_base: buffer.as_mut_ptr().cast(), iov_len: buffer.len() };
        let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
        message.msg_iov = &mut iov;
        message.msg_iovlen = 1;
        message.msg_control = control.as_mut_ptr().cast();
        message.msg_controllen = space as _;
        #[cfg(target_os = "linux")]
        let flags = libc::MSG_CMSG_CLOEXEC;
        #[cfg(not(target_os = "linux"))]
        let flags = 0;
        let received = loop {
            let received = unsafe { libc::recvmsg(socket, &mut message, flags) };
            if received >= 0 {
                break received as usize;
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        };
        let mut fd = None;
        // SAFETY: the headers are walked as the kernel filled them, within
        // `msg_controllen`.
        unsafe {
            let mut header = libc::CMSG_FIRSTHDR(&message);
            while !header.is_null() {
                if (*header).cmsg_level == libc::SOL_SOCKET && (*header).cmsg_type == libc::SCM_RIGHTS {
                    let passed = std::ptr::read_unaligned(libc::CMSG_DATA(header).cast::<RawFd>());
                    libc::fcntl(passed, libc::F_SETFD, libc::FD_CLOEXEC);
                    fd = Some(passed);
                }
                header = libc::CMSG_NXTHDR(&message, header);
            }
        }
        Ok((received, fd))
    }

    fn write_all(fd: RawFd, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            let written = unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
            if written < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
            bytes = &bytes[written as usize..];
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(frame: &[u8]) -> (u8, Vec<u8>) {
        let mut reader = FrameReader::new(MAX_FRAME);
        reader.push(frame);
        let (tag, payload) = reader.next_frame().unwrap().expect("a whole frame");
        (tag, payload.to_vec())
    }

    /// A later holder's hello is longer; this one reads what it knows.
    #[test]
    fn a_longer_hello_reads_as_the_fields_it_knows() {
        let hello = Hello { version: 1, id: 7, child: 42, base: 10, end: 99, exit: Some(3), lost: true, min_daemon: 2 };
        let mut bytes = hello.encode();
        bytes.extend([1, 2, 3]);
        assert_eq!(Hello::decode(&bytes), Some(hello));
        assert_eq!(Hello::decode(&bytes[..10]), None);
    }

    /// A hello from before `lost` was added lost nothing, and one from
    /// before `min_daemon` is read by any daemon.
    #[test]
    fn a_hello_without_its_later_fields_lost_nothing_and_needs_no_daemon_in_particular() {
        let hello = Hello { version: 1, id: 7, child: 42, base: 10, end: 99, exit: None, lost: true, min_daemon: 3 };
        let bytes = hello.encode();
        assert_eq!(Hello::decode(&bytes[..bytes.len() - 2]), Some(Hello { min_daemon: 1, ..hello }));
        assert_eq!(Hello::decode(&bytes[..bytes.len() - 3]), Some(Hello { lost: false, min_daemon: 1, ..hello }));
    }

    #[test]
    fn a_resize_reads_back_as_its_size() {
        let (tag, payload) = one(&resize(120, 40));
        assert_eq!(tag, RESIZE);
        assert_eq!(split_resize(&payload), Some((120, 40)));
        assert_eq!(split_resize(&payload[..3]), None);
    }

    #[test]
    fn kept_splits_into_the_snapshot_and_the_note() {
        let (tag, payload) = one(&kept(b"snap", b"note"));
        assert_eq!(tag, KEPT);
        assert_eq!(split_kept(&payload), Some((&b"snap"[..], &b"note"[..])));
    }

    /// Short is an error, not a status of 0: a program that crashed must
    /// not read as one that ended well.
    #[test]
    fn a_short_exit_is_an_error() {
        assert_eq!(exit_status(&256i32.to_le_bytes()), Ok(256));
        assert_eq!(exit_status(&[1, 0]), Err(Protocol::Short { tag: EXIT }));
        assert_eq!(exit_status(&[]), Err(Protocol::Short { tag: EXIT }));
    }

    /// Frames come in any pieces — a byte at a time, two in one read — and
    /// come out whole and in order.
    #[test]
    fn frames_in_pieces_come_out_whole() {
        let mut stream = frame(OUT, b"hello");
        stream.extend(frame(NOTE, b""));
        stream.extend(frame(EXIT, &3i32.to_le_bytes()));
        let mut reader = FrameReader::new(MAX_FRAME);
        let mut seen = Vec::new();
        for byte in &stream {
            reader.push(std::slice::from_ref(byte));
            while let Some((tag, payload)) = reader.next_frame().unwrap() {
                seen.push((tag, payload.to_vec()));
            }
        }
        assert_eq!(seen, vec![(OUT, b"hello".to_vec()), (NOTE, vec![]), (EXIT, 3i32.to_le_bytes().to_vec())]);
        assert_eq!(reader.buffered(), 0);
    }

    /// A length past the limit is refused from its header alone: nothing is
    /// buffered towards it.
    #[test]
    fn a_frame_past_the_limit_is_refused_by_its_header() {
        let mut reader = FrameReader::new(16);
        reader.push(&frame(OUT, &[0; 16]));
        assert!(reader.next_frame().unwrap().is_some(), "at the limit is fine");
        reader.push(&[OUT, 17, 0, 0, 0]);
        assert_eq!(reader.next_frame(), Err(Protocol::TooLong { tag: OUT, len: 17 }));
        let mut reader = FrameReader::new(MAX_FRAME);
        reader.push(&[CHECKPOINT, 0xff, 0xff, 0xff, 0xff]);
        assert_eq!(reader.next_frame(), Err(Protocol::TooLong { tag: CHECKPOINT, len: u32::MAX as usize }));
    }

    /// Reading frame by frame keeps the buffer bounded by what is unread,
    /// not by everything that ever came.
    #[test]
    fn the_buffer_does_not_keep_what_was_read() {
        let mut reader = FrameReader::new(MAX_FRAME);
        let chunk = frame(OUT, &[7; 1000]);
        for _ in 0..1000 {
            reader.push(&chunk);
            reader.push(&chunk[..10]);
            assert!(reader.next_frame().unwrap().is_some());
            reader.push(&chunk[10..]);
            assert!(reader.next_frame().unwrap().is_some());
            assert!(reader.buffer.len() <= 4 * chunk.len(), "{}", reader.buffer.len());
        }
    }
}
