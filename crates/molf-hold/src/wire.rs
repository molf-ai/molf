//! The holder's protocol: a frame is a tag (`u8`), a length (`u32` LE) and
//! that many bytes. Integers are little-endian.
//!
//! A holder lives with the code it was started with, so the protocol only
//! grows: new tags, new fields at the end of a frame. Both sides skip a tag
//! they do not know and read a frame longer than they expect. `HELLO`,
//! `HANGUP` and SIGTERM never change meaning — they are how a newer daemon
//! ends a holder it does not understand.

use std::io::{self, Read};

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
}

impl Hello {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(35);
        out.extend(self.version.to_le_bytes());
        out.extend(self.id.to_le_bytes());
        out.extend(self.child.to_le_bytes());
        out.extend(self.base.to_le_bytes());
        out.extend(self.end.to_le_bytes());
        out.push(self.exit.is_some() as u8);
        out.extend(self.exit.unwrap_or(0).to_le_bytes());
        out
    }

    /// Reads the fields this version knows; anything after them is a later
    /// version's and is left alone.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let mut at = Cursor(bytes);
        let version = u16::from_le_bytes(at.take()?);
        let id = u64::from_le_bytes(at.take()?);
        let child = i32::from_le_bytes(at.take()?);
        let base = u64::from_le_bytes(at.take()?);
        let end = u64::from_le_bytes(at.take()?);
        let [flag] = at.take()?;
        let status = i32::from_le_bytes(at.take()?);
        Some(Hello { version, id, child, base, end, exit: (flag != 0).then_some(status) })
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

/// One whole frame at the start of `buffer`: its tag, payload and length.
pub fn parse(buffer: &[u8]) -> Option<(u8, &[u8], usize)> {
    let (header, rest) = buffer.split_first_chunk::<HEADER>()?;
    let len = u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
    (rest.len() >= len).then(|| (header[0], &rest[..len], HEADER + len))
}

/// The next frame from a blocking stream; `None` at its end.
pub fn read_frame(stream: &mut impl Read) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut header = [0u8; HEADER];
    match stream.read_exact(&mut header) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        other => other?,
    }
    let len = u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload)?;
    Ok(Some((header[0], payload)))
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

    /// A later holder's hello is longer; this one reads what it knows.
    #[test]
    fn a_longer_hello_reads_as_the_fields_it_knows() {
        let hello = Hello { version: 1, id: 7, child: 42, base: 10, end: 99, exit: Some(3) };
        let mut bytes = hello.encode();
        bytes.extend([1, 2, 3]);
        assert_eq!(Hello::decode(&bytes), Some(hello));
        assert_eq!(Hello::decode(&bytes[..10]), None);
    }

    #[test]
    fn a_resize_reads_back_as_its_size() {
        let frame = resize(120, 40);
        let (tag, payload, _) = parse(&frame).unwrap();
        assert_eq!(tag, RESIZE);
        assert_eq!(split_resize(payload), Some((120, 40)));
        assert_eq!(split_resize(&payload[..3]), None);
    }

    #[test]
    fn kept_splits_into_the_snapshot_and_the_note() {
        let frame = kept(b"snap", b"note");
        let (tag, payload, _) = parse(&frame).unwrap();
        assert_eq!(tag, KEPT);
        assert_eq!(split_kept(payload), Some((&b"snap"[..], &b"note"[..])));
    }
}
