//! The running daemon as its files say, for those who cannot ask it: a
//! client of another build cannot read its hello (D204). Whether one runs is
//! its lock, held for its whole life (DM2); which build it is, the file
//! beside the lock; and the pid in the lock is how it is asked to leave.

use std::{
    io,
    os::fd::AsRawFd,
    time::{Duration, Instant},
};

use crate::Dirs;

/// How long a daemon may take to let go of its lock after `SIGTERM`.
const LEAVE: Duration = Duration::from_secs(10);

/// Whether a daemon holds the lock of `dirs` now. Asked of the lock, not of
/// the socket: a connection opened only to look is a broken handshake in
/// the daemon's log.
pub fn lock_held(dirs: &Dirs) -> io::Result<bool> {
    let file = match std::fs::OpenOptions::new().read(true).open(dirs.lock()) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    // SAFETY: plain syscalls on a descriptor we own.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } == 0 {
        unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
        return Ok(false);
    }
    Ok(true)
}

/// The build of the daemon that runs now, when one does: `"unknown"` for a
/// daemon from before builds were written down.
pub fn build(dirs: &Dirs) -> Option<String> {
    if !lock_held(dirs).unwrap_or(false) {
        return None;
    }
    let build = std::fs::read_to_string(dirs.build_file()).map(|s| s.trim().to_string()).unwrap_or_default();
    Some(if build.is_empty() { "unknown".to_string() } else { build })
}

/// `SIGTERM` to the pid in the lock file, then a wait for the lock to come
/// free. Its sessions end as in a crash, and their records stay: the next
/// daemon brings them back as DM13 says, in their folders.
pub fn stop(dirs: &Dirs) -> io::Result<()> {
    let pid: libc::pid_t = std::fs::read_to_string(dirs.lock())?
        .trim()
        .parse()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "no pid in the daemon's lock file"))?;
    // SAFETY: a plain syscall. The pid is read under the daemon's own lock,
    // which it holds for its whole life, so the number is its.
    if unsafe { libc::kill(pid, libc::SIGTERM) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let deadline = Instant::now() + LEAVE;
    while lock_held(dirs)? {
        if Instant::now() > deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "the other daemon did not leave in time"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}
