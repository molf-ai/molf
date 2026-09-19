//! Waking a connection thread from another thread.
//!
//! Both ends use this: the daemon's thread per client, and the client's one
//! thread for its socket. A connection blocks in `poll` on two descriptors: its socket and the read
//! end of a pipe. Anybody with something for that client — the screen pump,
//! the git service, a worker finishing a directory listing — writes a byte.
//! The alternative the spike used was a 16 ms read timeout as a frame clock,
//! which is sixty wake-ups a second per client with nothing to say (A8).

use std::{
    fs::File,
    io::{Read, Write},
    os::fd::{AsRawFd, FromRawFd, RawFd},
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
    let mut fds = [0 as RawFd; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    for fd in fds {
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
    }
    let (read, write) = unsafe { (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) };
    Ok((Waker { write, armed: AtomicBool::new(false) }, WakeReader { read }))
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
