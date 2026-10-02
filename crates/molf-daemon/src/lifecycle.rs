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
            fs::{DirBuilderExt, PermissionsExt},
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
pub fn try_lock(dirs: &Dirs, wait: bool) -> std::io::Result<Option<DaemonLock>> {
    dirs.ensure_runtime()?;
    let file = std::fs::OpenOptions::new().create(true).read(true).write(true).truncate(false).open(dirs.lock())?;
    if wait && unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        tracing::info!("another daemon serves; standing by until it leaves");
    }
    let mode = if wait { libc::LOCK_EX } else { libc::LOCK_EX | libc::LOCK_NB };
    let rc = loop {
        let rc = unsafe { libc::flock(file.as_raw_fd(), mode) };
        if rc == 0 || std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            break rc;
        }
    };
    if rc == 0 {
        return Ok(Some(DaemonLock { _file: file }));
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::EWOULDBLOCK) { Ok(None) } else { Err(error) }
}

/// Detaches from whoever started us: a new session so the daemon does not die
/// with the terminal that launched the app, and no inherited standard streams
/// so that terminal gets its prompt back.
pub fn daemonise(dirs: &Dirs, foreground: bool) -> std::io::Result<()> {
    // The log is opened before the lock, including on a first-ever launch,
    // so its directory has to exist first.
    let log_path = dirs.daemon_log();
    if let Some(parent) = log_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Safe here and nowhere later: this runs before any thread exists.
    if !foreground {
        match unsafe { libc::fork() } {
            -1 => return Err(std::io::Error::last_os_error()),
            0 => {}
            _ => std::process::exit(0),
        }
        if unsafe { libc::setsid() } == -1 {
            return Err(std::io::Error::last_os_error());
        }
    }
    let log = std::fs::OpenOptions::new().create(true).append(true).open(log_path)?;
    let null = std::fs::File::open("/dev/null")?;
    unsafe {
        libc::dup2(null.as_raw_fd(), 0);
        libc::dup2(log.as_raw_fd(), 1);
        libc::dup2(log.as_raw_fd(), 2);
    }
    drop((log, null));
    // Whatever the starter left without CLOEXEC — the window's GPU node, a
    // pipe from its launcher — is nothing the daemon needs, and it would
    // outlive the window in the daemon and everything it starts (D153).
    // Nothing of ours is open yet: the lock and the socket come after.
    molf_platform::fds::close_above_stderr();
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

/// The runtime folder left macOS's `$TMPDIR`, which loses anything unread for
/// three days — the shell integration went first. The holders of running
/// sessions are moved with their sockets (a renamed socket still connects),
/// and the old folder becomes a link to the new one: the shells already
/// running, and a window from before, still name their sockets and shims
/// there. A holder that cannot be moved keeps the old folder as it is.
pub fn move_legacy_runtime(dirs: &Dirs) {
    let Some(legacy) = &dirs.legacy_runtime else { return };
    let Ok(meta) = std::fs::symlink_metadata(legacy) else { return };
    if !meta.is_dir() {
        return;
    }
    let holders = dirs.holders_dir();
    if let Err(error) = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&holders) {
        tracing::warn!("runtime not moved from {}: {error}", legacy.display());
        return;
    }
    let mut stuck = false;
    for entry in std::fs::read_dir(legacy.join("h")).into_iter().flatten().flatten() {
        if let Err(error) = std::fs::rename(entry.path(), holders.join(entry.file_name())) {
            tracing::warn!("holder {} not moved: {error}", entry.path().display());
            stuck = true;
        }
    }
    if stuck {
        return;
    }
    match std::fs::remove_dir_all(legacy).and_then(|()| std::os::unix::fs::symlink(&dirs.runtime, legacy)) {
        Ok(()) => tracing::info!(from = %legacy.display(), to = %dirs.runtime.display(), "runtime moved"),
        Err(error) => tracing::warn!("runtime moved, the old folder stays: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_holder_moves_with_the_runtime_and_the_old_path_still_leads_there() {
        let temp = tempfile::tempdir().unwrap();
        let legacy = temp.path().join("T").join("molf-501");
        std::fs::create_dir_all(legacy.join("h")).unwrap();
        std::fs::write(legacy.join("daemon.lock"), b"").unwrap();
        let listener = UnixListener::bind(legacy.join("h").join("7-1.sock")).unwrap();
        let mut dirs = Dirs::new(temp.path().join("c"), temp.path().join("s"), temp.path().join("home/.molf"));
        dirs.legacy_runtime = Some(legacy.clone());

        move_legacy_runtime(&dirs);

        assert!(std::fs::symlink_metadata(&legacy).unwrap().file_type().is_symlink());
        assert!(UnixStream::connect(dirs.holders_dir().join("7-1.sock")).is_ok(), "the moved socket still answers");
        assert!(UnixStream::connect(legacy.join("h").join("7-1.sock")).is_ok(), "and so does its old name");
        drop(listener);
        move_legacy_runtime(&dirs);
        assert!(std::fs::symlink_metadata(&legacy).unwrap().file_type().is_symlink(), "once is enough");
    }
}
