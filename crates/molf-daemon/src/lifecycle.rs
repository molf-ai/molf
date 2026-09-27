//! Becoming the daemon: detach, take the lock, bind the socket (DM1–DM3).
//!
//! Liveness is a lock the daemon holds for its whole life, never a pid file.
//! A pid is reused; a pid file left by `kill -9` claims a daemon that is not
//! there. A lock makes the question stop existing. And only the daemon ever
//! takes it: a client that tested the lock before spawning left a gap in which
//! two clients each started a daemon (`research/remote`, п. 8).

use std::{
    io::ErrorKind,
    os::{
        fd::AsRawFd,
        unix::{
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
    },
};

use molf_platform::Dirs;

pub struct DaemonLock {
    _file: std::fs::File,
}

/// `Ok(None)` means somebody else holds it, which is the same as "a daemon is
/// running", because nothing else ever takes this lock.
pub fn try_lock(dirs: &Dirs) -> std::io::Result<Option<DaemonLock>> {
    dirs.ensure_runtime()?;
    let file = std::fs::OpenOptions::new().create(true).read(true).write(true).truncate(false).open(dirs.lock())?;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc == 0 {
        return Ok(Some(DaemonLock { _file: file }));
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::EWOULDBLOCK) { Ok(None) } else { Err(error) }
}

/// Detaches from whoever started us: a new session so the daemon does not die
/// with the terminal that launched the app, and no inherited standard streams
/// so that terminal gets its prompt back.
pub fn daemonise(dirs: &Dirs) -> std::io::Result<()> {
    // The log is opened before the lock, including on a first-ever launch,
    // so its directory has to exist first.
    let log_path = dirs.daemon_log();
    if let Some(parent) = log_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Safe here and nowhere later: this runs before any thread exists.
    match unsafe { libc::fork() } {
        -1 => return Err(std::io::Error::last_os_error()),
        0 => {}
        _ => std::process::exit(0),
    }
    if unsafe { libc::setsid() } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    let log = std::fs::OpenOptions::new().create(true).append(true).open(log_path)?;
    let null = std::fs::File::open("/dev/null")?;
    unsafe {
        libc::dup2(null.as_raw_fd(), 0);
        libc::dup2(log.as_raw_fd(), 1);
        libc::dup2(log.as_raw_fd(), 2);
    }
    drop((log, null));
    close_inherited();
    Ok(())
}

/// Binds the socket, replacing one left behind by a daemon that was killed.
///
/// Unlinking is safe only because we hold the lock: a socket file whose owner
/// is alive is never reached here.
pub fn bind(dirs: &Dirs, _lock: &DaemonLock) -> std::io::Result<UnixListener> {
    let path = dirs.socket();
    if UnixStream::connect(&path).is_ok() {
        return Err(std::io::Error::new(ErrorKind::AddrInUse, "another daemon answers on this socket"));
    }
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    // The socket is the whole authority on this machine: whoever can connect
    // can start processes as this user. It holds only while there is no
    // network surface.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// Closes every descriptor above stderr. Nothing the daemon needs comes in
/// that way, and what does come is whatever its starter happened to leave
/// without `CLOEXEC`: the window's GPU driver opens `/dev/dri/renderD*` so,
/// and without this the render node — and a pipe the window got from its
/// own launcher — lived on in the daemon, the tray and every shell and
/// agent under it. Marking them `CLOEXEC` instead would keep them in the
/// daemon itself for its whole life.
///
/// Called before any thread exists, so no descriptor here belongs to
/// anyone yet. The list is read first and closed after: the directory's own
/// descriptor is among the numbers, and closing it twice only fails with
/// `EBADF`. `/dev/fd` is the same list on Linux and macOS.
fn close_inherited() {
    let Ok(entries) = std::fs::read_dir("/dev/fd") else { return };
    let open: Vec<libc::c_int> =
        entries.filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok()).filter(|fd| *fd > 2).collect();
    for fd in open {
        unsafe { libc::close(fd) };
    }
}

#[cfg(test)]
mod tests {
    use std::{ffi::CString, os::unix::process::ExitStatusExt, process::Command};

    const PROBE: &str = "MOLF_TEST_INHERITED_FD";

    /// In a child of its own, because it closes every descriptor of the
    /// process it runs in: the test binary is started again with only this
    /// test, and a descriptor opened without `CLOEXEC` waiting for it.
    #[test]
    fn what_the_starter_left_open_is_closed() {
        if let Ok(fd) = std::env::var(PROBE) {
            let fd: libc::c_int = fd.parse().unwrap();
            assert_ne!(unsafe { libc::fcntl(fd, libc::F_GETFD) }, -1, "the descriptor was not inherited");
            super::close_inherited();
            assert_eq!(unsafe { libc::fcntl(fd, libc::F_GETFD) }, -1, "the descriptor outlived close_inherited");
            return;
        }
        let path = CString::new("/dev/null").unwrap();
        // Plain `open`, as a GPU driver does: std would add CLOEXEC.
        let fd = unsafe { libc::open(path.as_ptr(), libc::O_RDONLY) };
        assert!(fd > 2);
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "lifecycle::tests::what_the_starter_left_open_is_closed", "--nocapture"])
            .env(PROBE, fd.to_string())
            .status()
            .unwrap();
        unsafe { libc::close(fd) };
        assert!(status.success(), "the probe failed: {status:?} {:?}", status.signal());
    }
}
