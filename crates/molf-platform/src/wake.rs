//! Waking a connection thread from another thread.
//!
//! Both ends use this: the daemon's thread per client, and the client's one
//! thread for its socket. A connection blocks in `poll` on two descriptors:
//! its socket and the read end of a pipe. Anybody with something for that
//! client — the screen pump, the hook listener — writes a byte.
//! The alternative the spike used was a 16 ms read timeout as a frame clock,
//! which is sixty wake-ups a second per client with nothing to say (A8).

use std::{
    fs::File,
    io::{self, Read, Write},
    os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

pub struct Waker {
    write: File,
    /// Collapses a burst of wake-ups into one byte in the pipe.
    armed: AtomicBool,
}

pub struct WakeReader {
    read: File,
}

pub fn pair() -> std::io::Result<(Waker, WakeReader)> {
    let [read, write] = pipe()?;
    let (read, write) = (File::from(read), File::from(write));
    Ok((Waker { write, armed: AtomicBool::new(false) }, WakeReader { read }))
}

/// A non-blocking pipe that no child inherits.
///
/// The daemon forks shells from other threads all the time. With `pipe` and
/// then `fcntl(FD_CLOEXEC)` a fork landing between the two calls hands the
/// shell both ends; it keeps them for its whole life, and the pipe never sees
/// its last writer close. `pipe2` sets the flags in the same call.
#[cfg(target_os = "linux")]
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
/// its start marks everything above stderr `CLOEXEC` (`fds`).
#[cfg(not(target_os = "linux"))]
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

impl WakeReader {
    /// The descriptor that becomes readable on a wake-up, for a waiter that
    /// blocks in something other than `wait` — a kqueue on macOS.
    pub fn raw_fd(&self) -> RawFd {
        self.read.as_raw_fd()
    }

    /// Blocks until the socket is readable, somebody woke us, or the timeout.
    pub fn wait(&mut self, socket: RawFd, waker: &Waker, timeout: Option<Duration>) -> std::io::Result<Ready> {
        let mut fds = [
            libc::pollfd { fd: socket, events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: self.read.as_raw_fd(), events: libc::POLLIN, revents: 0 },
        ];
        let millis = timeout.map(|t| t.as_millis().min(i32::MAX as u128) as i32).unwrap_or(-1);
        let rc = unsafe { libc::poll(fds.as_mut_ptr(), 2, millis) };
        if rc < 0 {
            let error = std::io::Error::last_os_error();
            return if error.kind() == std::io::ErrorKind::Interrupted { Ok(Ready::Timeout) } else { Err(error) };
        }
        if fds[1].revents != 0 {
            let mut sink = [0u8; 64];
            while matches!((&self.read).read(&mut sink), Ok(n) if n > 0) {}
            waker.disarm();
            // The socket may be readable as well; the caller looks at both
            // after any wake-up, so reporting one of them is enough.
            return Ok(Ready::Woken);
        }
        if fds[0].revents != 0 {
            return Ok(Ready::Socket);
        }
        Ok(Ready::Timeout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flags(file: &File) -> (i32, i32) {
        let fd = file.as_raw_fd();
        // SAFETY: fcntl queries on an open descriptor.
        unsafe { (libc::fcntl(fd, libc::F_GETFL), libc::fcntl(fd, libc::F_GETFD)) }
    }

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
        let (socket, _other) = std::os::unix::net::UnixStream::pair().unwrap();
        waker.wake();
        waker.wake();
        let ready = reader.wait(socket.as_raw_fd(), &waker, Some(Duration::from_secs(5))).unwrap();
        assert!(matches!(ready, Ready::Woken));
        let ready = reader.wait(socket.as_raw_fd(), &waker, Some(Duration::ZERO)).unwrap();
        assert!(matches!(ready, Ready::Timeout), "nothing left in the pipe");
    }
}
