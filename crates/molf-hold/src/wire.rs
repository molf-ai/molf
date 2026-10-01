use std::io::{self, Read};
use std::os::fd::RawFd;

pub const HELLO: u8 = 1;
pub const SNAPSHOT: u8 = 2;
pub const OUT: u8 = 3;
pub const EXIT: u8 = 4;
pub const FAILED: u8 = 5;
pub const CHECKPOINT: u8 = 16;
pub const HANGUP: u8 = 17;
pub const RELEASE: u8 = 18;

pub const HEADER: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hello {
    pub version: u16,
    pub id: u64,
    pub incarnation: u32,
    pub child: i32,
    pub base: u64,
    pub end: u64,
    pub exit: Option<i32>,
}

impl Hello {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(39);
        out.extend(self.version.to_le_bytes());
        out.extend(self.id.to_le_bytes());
        out.extend(self.incarnation.to_le_bytes());
        out.extend(self.child.to_le_bytes());
        out.extend(self.base.to_le_bytes());
        out.extend(self.end.to_le_bytes());
        out.push(self.exit.is_some() as u8);
        out.extend(self.exit.unwrap_or(0).to_le_bytes());
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let mut at = Cursor(bytes);
        let hello = Hello {
            version: u16::from_le_bytes(at.take()?),
            id: u64::from_le_bytes(at.take()?),
            incarnation: u32::from_le_bytes(at.take()?),
            child: i32::from_le_bytes(at.take()?),
            base: u64::from_le_bytes(at.take()?),
            end: u64::from_le_bytes(at.take()?),
            exit: None,
        };
        let [flag] = at.take()?;
        let status = i32::from_le_bytes(at.take()?);
        Some(Hello { exit: (flag != 0).then_some(status), ..hello })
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

pub fn parse(buffer: &[u8]) -> Option<(u8, &[u8], usize)> {
    let (header, rest) = buffer.split_first_chunk::<HEADER>()?;
    let len = u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
    (rest.len() >= len).then(|| (header[0], &rest[..len], HEADER + len))
}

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

pub fn send_with_fd(socket: RawFd, bytes: &[u8], fd: RawFd) -> io::Result<()> {
    let space = unsafe { libc::CMSG_SPACE(std::mem::size_of::<RawFd>() as u32) } as usize;
    let mut control = vec![0u8; space];
    let mut iov = libc::iovec { iov_base: bytes.as_ptr() as *mut _, iov_len: bytes.len() };
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &mut iov;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = space as _;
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

pub fn recv_with_fd(socket: RawFd, buffer: &mut [u8]) -> io::Result<(usize, Option<RawFd>)> {
    let space = unsafe { libc::CMSG_SPACE(std::mem::size_of::<RawFd>() as u32) } as usize;
    let mut control = vec![0u8; space];
    let mut iov = libc::iovec { iov_base: buffer.as_mut_ptr().cast(), iov_len: buffer.len() };
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &mut iov;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = space as _;
    let received = loop {
        let received = unsafe { libc::recvmsg(socket, &mut message, 0) };
        if received >= 0 {
            break received as usize;
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    };
    let mut fd = None;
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
