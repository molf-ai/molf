//! Who is on the other end of a holder's connection (D311): the user, which
//! both ends check — a holder serves only its own user's daemon, a daemon
//! takes only its own user's holders — and, for the one holder a daemon
//! ends without a word, the process, pinned through the connection itself.
//!
//! The name of a socket says nothing about who listens on it now; the
//! connection does. A holder's process stays the connection's other end for
//! as long as the connection is up, so a process pinned while it is up
//! cannot be another one that took the pid over.

/// Whether a peer of `peer`'s user may talk to a process of `own`'s. Only
/// the same user: whoever connects to a holder gets the terminal. (Windows
/// compares SIDs with `EqualSid` instead.)
pub fn accepts<U: PartialEq>(peer: U, own: U) -> bool {
    peer == own
}

#[cfg(unix)]
pub use unix::{is_own_user, kill_pinned};

#[cfg(windows)]
pub use windows::{is_own_user_client, is_own_user_server, kill_pinned};

#[cfg(unix)]
mod unix {
    use std::{io, os::fd::RawFd};

    /// Whether the process at the other end of `fd`, a connected unix
    /// socket, runs as this process's effective user. On the connecting
    /// side the peer is whoever listened, as of their `listen`.
    pub fn is_own_user(fd: RawFd) -> io::Result<bool> {
        Ok(super::accepts(peer_uid(fd)?, unsafe { libc::geteuid() }))
    }

    #[cfg(target_os = "linux")]
    fn peer_uid(fd: RawFd) -> io::Result<libc::uid_t> {
        Ok(credentials(fd)?.uid)
    }

    #[cfg(target_os = "linux")]
    fn credentials(fd: RawFd) -> io::Result<libc::ucred> {
        let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let got =
            unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut cred).cast(), &mut len) };
        if got < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(cred)
    }

    #[cfg(target_os = "macos")]
    fn peer_uid(fd: RawFd) -> io::Result<libc::uid_t> {
        let (mut uid, mut gid) = (0, 0);
        if unsafe { libc::getpeereid(fd, &mut uid, &mut gid) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(uid)
    }

    /// Whether the connection on `fd` still has its other end: neither
    /// hung up nor in error, and not at its end with nothing left to read.
    /// A holder that died takes its listening socket with it, and a
    /// connection waiting in that socket's queue goes with it.
    fn still_up(fd: RawFd) -> bool {
        let mut poll = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        if unsafe { libc::poll(&mut poll, 1, 0) } < 0 {
            return false;
        }
        if poll.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
            return false;
        }
        if poll.revents & libc::POLLIN != 0 {
            let mut byte = 0u8;
            let peeked = unsafe { libc::recv(fd, (&raw mut byte).cast(), 1, libc::MSG_PEEK | libc::MSG_DONTWAIT) };
            return peeked > 0;
        }
        true
    }

    /// `SO_PEERPIDFD` (Linux 6.5): a pidfd of the peer as it was at
    /// `connect`, which no later process can be. Not in the `libc` crate's
    /// stable names; 77 on every architecture molf builds for, sparc aside.
    #[cfg(target_os = "linux")]
    const SO_PEERPIDFD: libc::c_int = if cfg!(any(target_arch = "sparc", target_arch = "sparc64")) { 0x56 } else { 77 };

    /// The peer's process as a pidfd. Before 6.5 the pid from
    /// `SO_PEERCRED` is opened, and only then is the connection checked:
    /// still up after the pidfd was taken, the peer was alive when it was,
    /// so the pidfd is the peer's and not the pid's next owner's.
    #[cfg(target_os = "linux")]
    fn pinned(fd: RawFd) -> io::Result<std::os::fd::OwnedFd> {
        use std::os::fd::FromRawFd;
        let mut pidfd: libc::c_int = -1;
        let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        if unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, SO_PEERPIDFD, (&raw mut pidfd).cast(), &mut len) } == 0
            && pidfd >= 0
        {
            return Ok(unsafe { std::os::fd::OwnedFd::from_raw_fd(pidfd) });
        }
        let pid = credentials(fd)?.pid;
        if pid <= 0 {
            return Err(io::Error::new(io::ErrorKind::NotFound, "the peer has no pid"));
        }
        let opened = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        if opened < 0 {
            return Err(io::Error::last_os_error());
        }
        let pidfd = unsafe { std::os::fd::OwnedFd::from_raw_fd(opened as libc::c_int) };
        if !still_up(fd) {
            return Err(io::Error::new(io::ErrorKind::NotConnected, "the peer went before it was pinned"));
        }
        Ok(pidfd)
    }

    /// SIGKILL to the process at the other end of `fd`, pinned through the
    /// connection: for a holder that took the connection and said nothing
    /// within its time, which no frame can reach.
    #[cfg(target_os = "linux")]
    pub fn kill_pinned(fd: RawFd) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        let pidfd = pinned(fd)?;
        let sent = unsafe {
            libc::syscall(libc::SYS_pidfd_send_signal, pidfd.as_raw_fd(), libc::SIGKILL, std::ptr::null::<()>(), 0)
        };
        if sent < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// macOS has no pidfd: the pid from `LOCAL_PEERPID`, the connection
    /// checked to be up, then `kill`. Between the check and the signal a
    /// few microseconds remain in which the holder could die and its pid be
    /// taken (D311, the residual risk).
    #[cfg(target_os = "macos")]
    pub fn kill_pinned(fd: RawFd) -> io::Result<()> {
        let mut pid: libc::pid_t = 0;
        let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
        let got =
            unsafe { libc::getsockopt(fd, libc::SOL_LOCAL, libc::LOCAL_PEERPID, (&raw mut pid).cast(), &mut len) };
        if got < 0 {
            return Err(io::Error::last_os_error());
        }
        if pid <= 0 {
            return Err(io::Error::new(io::ErrorKind::NotFound, "the peer has no pid"));
        }
        if !still_up(fd) {
            return Err(io::Error::new(io::ErrorKind::NotConnected, "the peer went before it was pinned"));
        }
        if unsafe { libc::kill(pid, libc::SIGKILL) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

#[cfg(windows)]
mod windows {
    use std::io;

    use windows_sys::Win32::{
        Foundation::HANDLE,
        Security::{EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser},
        System::{
            Pipes::{GetNamedPipeClientProcessId, GetNamedPipeServerProcessId, PeekNamedPipe},
            Threading::{
                GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
                PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess,
            },
        },
    };

    use crate::{pipe::Pipe, win::Handle};

    /// The user of `process`'s token, as `TOKEN_USER` in a buffer of u64s
    /// (for its alignment).
    fn token_user(process: HANDLE) -> io::Result<Vec<u64>> {
        let mut token = std::ptr::null_mut();
        // SAFETY: a process handle the caller holds; the token is owned right after.
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = Handle(token);
        let mut needed = 0u32;
        // SAFETY: the first call only reports the size.
        unsafe { GetTokenInformation(token.raw(), TokenUser, std::ptr::null_mut(), 0, &mut needed) };
        let mut buffer = vec![0u64; (needed as usize).div_ceil(8).max(1)];
        // SAFETY: a buffer of at least the size asked for.
        if unsafe { GetTokenInformation(token.raw(), TokenUser, buffer.as_mut_ptr().cast(), needed, &mut needed) } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(buffer)
    }

    fn is_own(pid: u32) -> io::Result<bool> {
        // SAFETY: a plain call; the handle is owned right after.
        let process = Handle::checked(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })?;
        let theirs = token_user(process.raw())?;
        // SAFETY: the pseudo-handle of this process, never closed.
        let ours = token_user(unsafe { GetCurrentProcess() })?;
        // SAFETY: both buffers were filled as TOKEN_USER by the calls above.
        Ok(unsafe {
            let (theirs, ours) = (&*(theirs.as_ptr() as *const TOKEN_USER), &*(ours.as_ptr() as *const TOKEN_USER));
            EqualSid(theirs.User.Sid, ours.User.Sid) != 0
        })
    }

    /// The daemon's check of a holder: whether the process serving `pipe`
    /// runs as this process's user.
    pub fn is_own_user_server(pipe: &Pipe) -> io::Result<bool> {
        let mut pid = 0u32;
        // SAFETY: the pipe's own handle, open while it is borrowed.
        if unsafe { GetNamedPipeServerProcessId(pipe.raw(), &mut pid) } == 0 {
            return Err(io::Error::last_os_error());
        }
        is_own(pid)
    }

    /// The holder's check of a daemon: whether the client of `pipe` runs as
    /// this process's user.
    pub fn is_own_user_client(pipe: &Pipe) -> io::Result<bool> {
        let mut pid = 0u32;
        // SAFETY: the pipe's own handle, open while it is borrowed.
        if unsafe { GetNamedPipeClientProcessId(pipe.raw(), &mut pid) } == 0 {
            return Err(io::Error::last_os_error());
        }
        is_own(pid)
    }

    /// Ends the process serving `pipe`, pinned by a handle taken while the
    /// pipe is still connected: once the handle is open the pid cannot
    /// pass to another process, and the pipe, still up after it was
    /// opened, says the handle is the holder's.
    pub fn kill_pinned(pipe: &Pipe) -> io::Result<()> {
        let mut pid = 0u32;
        // SAFETY: the pipe's own handle, open while it is borrowed.
        if unsafe { GetNamedPipeServerProcessId(pipe.raw(), &mut pid) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a plain call; the handle is owned right after.
        let process = Handle::checked(unsafe { OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, pid) })?;
        let mut available = 0u32;
        // SAFETY: the pipe's own handle, open while it is borrowed; only the count is asked.
        let up = unsafe {
            PeekNamedPipe(
                pipe.raw(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                &mut available,
                std::ptr::null_mut(),
            )
        };
        if up == 0 {
            return Err(io::Error::new(io::ErrorKind::NotConnected, "the holder went before it was pinned"));
        }
        // SAFETY: a process handle we own.
        if unsafe { TerminateProcess(process.raw(), 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Another user's process is refused, whichever side asks; the same
    /// user's taken. The kernel's half — which user it reports — needs a
    /// second user to test, and root to make one.
    #[test]
    fn only_the_same_user_is_accepted() {
        assert!(accepts(1000u32, 1000));
        assert!(!accepts(0u32, 1000));
        assert!(!accepts(1001u32, 1000));
    }

    #[cfg(unix)]
    #[test]
    fn a_connection_of_this_process_is_its_own_user() {
        use std::os::fd::AsRawFd;
        let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        assert!(is_own_user(ours.as_raw_fd()).unwrap());
        assert!(is_own_user(theirs.as_raw_fd()).unwrap());
    }
}
