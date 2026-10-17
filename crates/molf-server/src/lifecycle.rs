//! Becoming the daemon: detach, take the lock, bind the socket (DM1–DM3).
//!
//! Liveness is a lock the daemon holds for its whole life, never a pid file.
//! A pid is reused; a pid file left by `kill -9` claims a daemon that is not
//! there. A lock makes the question stop existing. And only the daemon ever
//! takes it: a client that tested the lock before spawning left a gap in which
//! two clients each started a daemon (`research/remote`, item 8).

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
    /// otherwise lose its socket from under it (research/remote-ssh §1).
    /// Windows keeps the directory in Local, which nothing empties.
    #[cfg(unix)]
    _dir: std::fs::File,
}

impl DaemonLock {
    /// Empties the record before the lock goes: a reader who comes while
    /// the daemon is closing waits, and does not name or connect to a
    /// daemon on its way out (D242).
    pub fn clear(&self) {
        let _ = self.file.set_len(0);
    }
}

/// `Ok(None)` means somebody else holds it, which is the same as "a daemon is
/// running", because nothing else ever takes this lock.
pub fn try_lock(dirs: &Dirs, build: &str) -> std::io::Result<Option<DaemonLock>> {
    dirs.ensure_runtime()?;
    let file = std::fs::OpenOptions::new().create(true).read(true).write(true).truncate(false).open(dirs.lock())?;
    if molf_platform::running::try_lock(&file, true)? {
        // Who holds it — the pid, for `proxy --replace` and the count of
        // sessions, and the build, for a client of another build that
        // cannot read a hello (D204) — in one line written whole: read
        // apart, a reader could pair this daemon's lock with the build the
        // one before left beside it (D242). Until it is written, a reader
        // sees no whole record and waits.
        let mut file = file;
        let _ = file.set_len(0).and_then(|()| {
            use std::io::{Seek, Write};
            file.seek(std::io::SeekFrom::Start(0))?;
            file.write_all(molf_platform::running::record(std::process::id(), build).as_bytes())
        });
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

/// Detaches from whoever started us: a new session so the daemon does not die
/// with the terminal that launched the app, and no inherited standard streams
/// so that terminal gets its prompt back.
///
/// On Windows the starter has done the detaching already
/// (`molf_platform::windows::spawn_detached`: no console, no job, no handle
/// of its): what is left is the log, which becomes the standard output and
/// error. Rust's `stderr` asks Windows for the handle on every write, so the
/// subscriber installed before writes into the log from here on.
#[cfg(windows)]
pub fn daemonise(dirs: &Dirs) -> std::io::Result<()> {
    use std::os::windows::io::IntoRawHandle;
    use windows_sys::Win32::System::Console::{STD_ERROR_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle};
    let log_path = dirs.daemon_log();
    if let Some(parent) = log_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let log = std::fs::OpenOptions::new().create(true).append(true).open(log_path)?;
    let out = log.try_clone()?;
    // SAFETY: two handles of our own, given to the process for its life.
    unsafe {
        SetStdHandle(STD_ERROR_HANDLE, log.into_raw_handle().cast());
        SetStdHandle(STD_OUTPUT_HANDLE, out.into_raw_handle().cast());
    }
    Ok(())
}

#[cfg(unix)]
pub fn daemonise(dirs: &Dirs) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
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
    let listener = UnixListener::bind(&path)?;
    // The socket is the whole authority on this machine: whoever can connect
    // can start processes as this user. It holds only while there is no
    // network surface. On Windows the runtime directory's ACL — the
    // profile's — is what keeps others out.
    #[cfg(unix)]
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    Ok(listener)
}
