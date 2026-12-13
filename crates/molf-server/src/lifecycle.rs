//! Becoming the daemon: detach, take the lock, bind the socket.
//!
//! Liveness is a lock the daemon holds for its whole life, never a pid file.
//! A pid is reused; a pid file left by `kill -9` claims a daemon that is not
//! there. A lock makes the question stop existing. And only the daemon ever
//! takes it: a client that tested the lock before spawning left a gap in which
//! two clients each started a daemon.

use std::io::ErrorKind;

use molf_platform::{
    Dirs,
    socket::{UnixListener, UnixStream},
};

/// The longest socket path both systems accept.
const SOCKET_PATH_MAX: usize = 103;

pub struct DaemonLock {
    file: std::fs::File,
    /// The runtime directory itself, held under a shared lock for the
    /// daemon's life. `systemd-tmpfiles` empties `/tmp` of anything older
    /// than ten days, but skips an object under a BSD lock "with everything
    /// below it" (`tmpfiles.d(5)`) — and a daemon that runs for weeks would
    /// otherwise lose its socket from under it.
    /// Windows keeps the directory in Local, which nothing empties.
    #[cfg(unix)]
    _dir: std::fs::File,
}

impl DaemonLock {
    /// Empties the record before the lock goes: a reader who comes while
    /// the daemon is closing waits, and does not name or connect to a
    /// daemon on its way out.
    pub fn clear(&self) {
        if let Err(error) = self.file.set_len(0) {
            tracing::warn!("the lock's record not emptied, a reader may take this daemon for one that stays: {error}");
        }
    }
}

/// `Ok(None)` means somebody else holds it, which is the same as "a daemon is
/// running", because nothing else ever takes this lock.
pub fn try_lock(dirs: &Dirs, build: &str) -> std::io::Result<Option<DaemonLock>> {
    dirs.ensure_runtime()?;
    let file = std::fs::OpenOptions::new().create(true).read(true).write(true).truncate(false).open(dirs.lock())?;
    if molf_platform::running::try_lock(&file, true)? {
        // Who holds it — the pid, for `proxy --replace` and the count of
        // sessions, the build, to name it, and the protocol's fingerprint,
        // for a client of another protocol that cannot read a hello —
        // in one line written whole: read apart, a reader could
        // pair this daemon's lock with the build the one before left
        // beside it. Until it is written, a reader sees no whole
        // record and waits — for as long as the lock is held, so a
        // daemon that cannot write it does not start: the lock goes with
        // the file, and whoever started this one hears why instead of
        // waiting on a daemon nobody can find.
        let mut file = file;
        file.set_len(0)
            .and_then(|()| {
                use std::io::{Seek, Write};
                file.seek(std::io::SeekFrom::Start(0))?;
                file.write_all(record(build).as_bytes())
            })
            .map_err(|error| std::io::Error::new(error.kind(), format!("the lock's record not written: {error}")))?;
        #[cfg(unix)]
        {
            let dir = std::fs::File::open(&dirs.runtime)?;
            if !molf_platform::running::try_lock(&dir, false).unwrap_or(false) {
                tracing::warn!("runtime directory not locked: {}", std::io::Error::last_os_error());
            }
            return Ok(Some(DaemonLock { file, _dir: dir }));
        }
        #[cfg(windows)]
        return Ok(Some(DaemonLock { file }));
    }
    Ok(None)
}

/// The lock's record, with the daemon's own program: a window of another
/// build reopens as the window beside it.
fn record(build: &str) -> String {
    let exe = std::env::current_exe().unwrap_or_default();
    molf_platform::running::record(std::process::id(), build, molf_proto::WIRE, &exe)
}

/// Detaches from whoever started us (`molf_platform::process::daemonise`),
/// the log opened before the lock, including on a first-ever launch.
pub fn daemonise(dirs: &Dirs) -> std::io::Result<()> {
    molf_platform::process::daemonise(&dirs.daemon_log())
}

/// Binds the socket, replacing one left behind by a daemon that was killed.
///
/// Unlinking is safe only because the master holds the lock: a socket file
/// whose owner is alive is never reached here.
pub fn bind(dirs: &Dirs) -> std::io::Result<UnixListener> {
    let path = dirs.socket();
    // `sun_path` is 104 bytes on macOS and 108 on Linux, the terminating
    // zero included; past that `bind` fails with a message that names
    // neither the path nor the limit.
    if path.as_os_str().len() > SOCKET_PATH_MAX {
        return Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            format!("socket path is longer than {SOCKET_PATH_MAX} bytes: {}", path.display()),
        ));
    }
    if UnixStream::connect(&path).is_ok() {
        return Err(std::io::Error::new(ErrorKind::AddrInUse, "another daemon answers on this socket"));
    }
    let _ = std::fs::remove_file(&path);
    // The socket is the whole authority on this machine: whoever can connect
    // can start processes as this user. It holds only while there is no
    // network surface.
    molf_platform::socket::bind_private(&path)
}
