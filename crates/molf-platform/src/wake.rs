//! Waking a connection thread from another thread.
//!
//! Both ends use this: the daemon's thread per client, and the client's one
//! thread for its socket. A connection blocks in `poll` on two descriptors:
//! its socket and the read end of a pipe. Anybody with something for that
//! client — the screen pump, a session's event — writes a byte.
//! The alternative the spike used was a 16 ms read timeout as a frame clock,
//! which is sixty wake-ups a second per client with nothing to say (A8).
//!
//! On Windows the same shape stands on `WSAPoll`, which waits on sockets
//! only: the pipe is a pair of AF_UNIX sockets, and everything waited on
//! with it is a socket too (spec/windows.md, slice 2). Linux and macOS keep
//! their one `poll`.

#[cfg(unix)]
use std::{
    fs::File,
    os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
};
use std::{
    io::{self, Read, Write},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

pub use crate::socket::RawSocket;

#[cfg(unix)]
type End = File;
#[cfg(windows)]
type End = crate::socket::UnixStream;

pub struct Waker {
    write: End,
    /// Collapses a burst of wake-ups into one byte in the pipe.
    armed: AtomicBool,
}

pub struct WakeReader {
    read: End,
}

#[cfg(unix)]
pub fn pair() -> std::io::Result<(Waker, WakeReader)> {
    let [read, write] = pipe()?;
    let (read, write) = (File::from(read), File::from(write));
    Ok((Waker { write, armed: AtomicBool::new(false) }, WakeReader { read }))
}

#[cfg(windows)]
pub fn pair() -> std::io::Result<(Waker, WakeReader)> {
    let (read, write) = crate::socket::pair()?;
    read.set_nonblocking(true)?;
    write.set_nonblocking(true)?;
    Ok((Waker { write, armed: AtomicBool::new(false) }, WakeReader { read }))
}

/// A non-blocking pipe that no child inherits.
///
/// The daemon forks shells from other threads all the time. With `pipe` and
/// then `fcntl(FD_CLOEXEC)` a fork landing between the two calls hands the
/// shell both ends; it keeps them for its whole life, and the pipe never sees
/// its last writer close. `pipe2` sets the flags in the same call.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn pipe() -> io::Result<[OwnedFd; 2]> {
    let mut fds = [0 as RawFd; 2];
    // SAFETY: `fds` is two writable ints, as pipe2 requires.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: pipe2 succeeded, so both are open descriptors nobody else owns.
    Ok(fds.map(|fd| unsafe { OwnedFd::from_raw_fd(fd) }))
}

/// macOS has no `pipe2`: the window between the two calls stays open there.
/// Closing it would take a lock every fork in the process honours, and the
/// standard library's `Command` takes none. A shell is covered all the same:
/// the holder that starts it closes everything it inherited above stderr
/// (D153).
#[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
fn pipe() -> io::Result<[OwnedFd; 2]> {
    let mut fds = [0 as RawFd; 2];
    // SAFETY: `fds` is two writable ints, as pipe requires.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: pipe succeeded, so both are open descriptors nobody else owns;
    // owned from here, they are closed on every return below.
    let fds = fds.map(|fd| unsafe { OwnedFd::from_raw_fd(fd) });
    for fd in &fds {
        let fd = fd.as_raw_fd();
        // SAFETY: fcntl on a descriptor we own, with integer arguments.
        let ok = unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            flags >= 0
                && libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) == 0
                && libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) == 0
        };
        if !ok {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(fds)
}

impl Waker {
    pub fn wake(&self) {
        if !self.armed.swap(true, Ordering::AcqRel) {
            let _ = (&self.write).write(&[1]);
        }
    }

    /// Called by the owner of the reading end once it is awake, before it
    /// looks at its queues: a wake-up that arrives after this is not lost.
    fn disarm(&self) {
        self.armed.store(false, Ordering::Release);
    }
}

pub enum Ready {
    Socket,
    Woken,
    Timeout,
}

/// What a wait for a socket in both directions found. A wake-up and a
/// timeout need no telling apart there: whoever waits looks at its queues,
/// its socket and its clock after every one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Io {
    /// Bytes came, or the socket's end.
    pub readable: bool,
    /// The socket takes bytes again — asked for only while some wait to
    /// be written.
    pub writable: bool,
}

/// What `poll` said of the socket and of the pipe.
struct Polled {
    readable: bool,
    writable: bool,
    woken: bool,
}

impl WakeReader {
    /// The descriptor that becomes readable on a wake-up, for a waiter that
    /// blocks in something other than `wait` — a kqueue on macOS.
    #[cfg(unix)]
    pub fn raw_fd(&self) -> RawFd {
        self.read.as_raw_fd()
    }

    #[cfg(windows)]
    fn poll(&mut self, socket: RawSocket, write: bool, timeout: Option<Duration>) -> std::io::Result<Option<Polled>> {
        use windows_sys::Win32::Networking::WinSock::{
            POLLERR, POLLHUP, POLLRDNORM, POLLWRNORM, SOCKET, SOCKET_ERROR, WSAEINTR, WSAGetLastError, WSAPOLLFD,
            WSAPoll,
        };
        let events = if write { POLLRDNORM | POLLWRNORM } else { POLLRDNORM };
        let mut fds = [
            WSAPOLLFD { fd: socket as SOCKET, events, revents: 0 },
            WSAPOLLFD { fd: crate::socket::raw(&self.read) as SOCKET, events: POLLRDNORM, revents: 0 },
        ];
        let millis = timeout.map(|t| t.as_millis().min(i32::MAX as u128) as i32).unwrap_or(-1);
        // SAFETY: two initialised entries, as the count says.
        let rc = unsafe { WSAPoll(fds.as_mut_ptr(), 2, millis) };
        if rc == SOCKET_ERROR {
            // SAFETY: reads the calling thread's last socket error.
            let code = unsafe { WSAGetLastError() };
            return if code == WSAEINTR { Ok(None) } else { Err(io::Error::from_raw_os_error(code)) };
        }
        Ok(Some(Polled {
            // A closed peer is readable too: the read that follows sees the end.
            readable: fds[0].revents & (POLLRDNORM | POLLHUP | POLLERR) != 0,
            writable: fds[0].revents & POLLWRNORM != 0,
            woken: fds[1].revents != 0,
        }))
    }

    #[cfg(unix)]
    fn poll(&mut self, socket: RawFd, write: bool, timeout: Option<Duration>) -> std::io::Result<Option<Polled>> {
        let events = if write { libc::POLLIN | libc::POLLOUT } else { libc::POLLIN };
        let mut fds = [
            libc::pollfd { fd: socket, events, revents: 0 },
            libc::pollfd { fd: self.read.as_raw_fd(), events: libc::POLLIN, revents: 0 },
        ];
        let millis = timeout.map(|t| t.as_millis().min(i32::MAX as u128) as i32).unwrap_or(-1);
        // SAFETY: two initialised entries, as the count says.
        let rc = unsafe { libc::poll(fds.as_mut_ptr(), 2, millis) };
        if rc < 0 {
            let error = std::io::Error::last_os_error();
            return if error.kind() == std::io::ErrorKind::Interrupted { Ok(None) } else { Err(error) };
        }
        Ok(Some(Polled {
            // An end or an error is readable too: the read that follows
            // sees it.
            readable: fds[0].revents & !libc::POLLOUT != 0,
            writable: fds[0].revents & libc::POLLOUT != 0,
            woken: fds[1].revents != 0,
        }))
    }

    /// Takes the wake-up out of the pipe, so that the next one is seen.
    fn woken(&mut self, waker: &Waker) {
        let mut sink = [0u8; 64];
        while matches!((&self.read).read(&mut sink), Ok(n) if n > 0) {}
        waker.disarm();
    }

    /// Blocks until the socket is readable, somebody woke us, or the timeout.
    pub fn wait(&mut self, socket: RawSocket, waker: &Waker, timeout: Option<Duration>) -> std::io::Result<Ready> {
        let Some(polled) = self.poll(socket, false, timeout)? else { return Ok(Ready::Timeout) };
        if polled.woken {
            self.woken(waker);
            // The socket may be readable as well; the caller looks at both
            // after any wake-up, so reporting one of them is enough.
            return Ok(Ready::Woken);
        }
        Ok(if polled.readable { Ready::Socket } else { Ready::Timeout })
    }

    /// Blocks until the socket is readable — or, when `write` asks, takes
    /// bytes again — somebody woke us, or the timeout. For a connection
    /// that never blocks in a write: it waits here for room instead, and
    /// goes on reading meanwhile.
    pub fn wait_io(
        &mut self,
        socket: RawSocket,
        write: bool,
        waker: &Waker,
        timeout: Option<Duration>,
    ) -> std::io::Result<Io> {
        let Some(polled) = self.poll(socket, write, timeout)? else {
            return Ok(Io { readable: false, writable: false });
        };
        if polled.woken {
            self.woken(waker);
        }
        Ok(Io { readable: polled.readable, writable: polled.writable })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn flags(file: &File) -> (i32, i32) {
        let fd = file.as_raw_fd();
        // SAFETY: fcntl queries on an open descriptor.
        unsafe { (libc::fcntl(fd, libc::F_GETFL), libc::fcntl(fd, libc::F_GETFD)) }
    }

    #[cfg(unix)]
    #[test]
    fn both_ends_are_non_blocking_and_closed_on_exec() {
        let (waker, reader) = pair().unwrap();
        for file in [&waker.write, &reader.read] {
            let (status, descriptor) = flags(file);
            assert_ne!(status & libc::O_NONBLOCK, 0);
            assert_ne!(descriptor & libc::FD_CLOEXEC, 0);
        }
    }

    #[test]
    fn a_burst_of_wakes_is_one_wake_up() {
        let (waker, mut reader) = pair().unwrap();
        let (socket, _other) = crate::socket::pair().unwrap();
        let socket = crate::socket::raw(&socket);
        waker.wake();
        waker.wake();
        let ready = reader.wait(socket, &waker, Some(Duration::from_secs(5))).unwrap();
        assert!(matches!(ready, Ready::Woken));
        let ready = reader.wait(socket, &waker, Some(Duration::ZERO)).unwrap();
        assert!(matches!(ready, Ready::Timeout), "nothing left in the pipe");
    }

    /// A socket with room says so only to a waiter that asked.
    #[test]
    fn room_to_write_is_told_when_asked_for() {
        let (waker, mut reader) = pair().unwrap();
        let (socket, _other) = crate::socket::pair().unwrap();
        let raw = crate::socket::raw(&socket);
        assert!(reader.wait_io(raw, true, &waker, Some(Duration::from_secs(5))).unwrap().writable);
        assert!(!reader.wait_io(raw, false, &waker, Some(Duration::ZERO)).unwrap().writable);
    }

    /// Readable data and a closed peer both wake the waiter as the socket.
    #[test]
    fn the_socket_wakes_on_data_and_on_its_end() {
        let (waker, mut reader) = pair().unwrap();
        let (socket, mut other) = crate::socket::pair().unwrap();
        let raw = crate::socket::raw(&socket);
        other.write_all(b"x").unwrap();
        assert!(matches!(reader.wait(raw, &waker, Some(Duration::from_secs(5))).unwrap(), Ready::Socket));
        let mut one = [0u8; 1];
        (&socket).read_exact(&mut one).unwrap();
        drop(other);
        assert!(matches!(reader.wait(raw, &waker, Some(Duration::from_secs(5))).unwrap(), Ready::Socket));
    }
}
