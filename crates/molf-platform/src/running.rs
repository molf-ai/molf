//! The running daemon as its files say, for those who cannot ask it: a
//! client of another build cannot read its hello (D204). Whether one runs is
//! its lock, held for its whole life (DM2); who it is, the record inside the
//! lock — its pid, how it is asked to leave, its build, the fingerprint of
//! the protocol it speaks (D286) and its own program, written whole in one
//! line as it takes the lock (D242).

use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use crate::Dirs;

/// How long a daemon may take to let go of its lock after being asked to
/// leave.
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
    if try_lock(&file, false)? {
        unlock(&file);
        return Ok(false);
    }
    Ok(true)
}

/// Takes the daemon's lock on `file` without waiting: `Ok(false)` when
/// somebody holds it. `exclusive` is the daemon's; a shared one only looks.
///
/// `flock` on Unix. On Windows `LockFileEx` on one byte far past the end:
/// its locks are mandatory, and a lock over the record would keep every
/// reader from it (D242). `File::try_lock` would lock the whole file.
#[cfg(unix)]
pub fn try_lock(file: &File, exclusive: bool) -> io::Result<bool> {
    use std::os::fd::AsRawFd;
    let kind = if exclusive { libc::LOCK_EX } else { libc::LOCK_SH };
    // SAFETY: a plain syscall on a descriptor we own.
    if unsafe { libc::flock(file.as_raw_fd(), kind | libc::LOCK_NB) } == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::EWOULDBLOCK) { Ok(false) } else { Err(error) }
}

#[cfg(windows)]
pub fn try_lock(file: &File, exclusive: bool) -> io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::{
        Foundation::ERROR_LOCK_VIOLATION,
        Storage::FileSystem::{LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx},
    };
    let mut overlapped = far_byte();
    let flags = LOCKFILE_FAIL_IMMEDIATELY | if exclusive { LOCKFILE_EXCLUSIVE_LOCK } else { 0 };
    // SAFETY: a handle we own and an OVERLAPPED that outlives the call,
    // which on a synchronous handle returns before it is done with it.
    if unsafe { LockFileEx(file.as_raw_handle(), flags, 0, 1, 0, &mut overlapped) } != 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32) { Ok(false) } else { Err(error) }
}

/// The byte the lock lies on, past anything the record will ever be.
#[cfg(windows)]
fn far_byte() -> windows_sys::Win32::System::IO::OVERLAPPED {
    let mut overlapped: windows_sys::Win32::System::IO::OVERLAPPED = unsafe { std::mem::zeroed() };
    overlapped.Anonymous.Anonymous.Offset = u32::MAX - 1;
    overlapped.Anonymous.Anonymous.OffsetHigh = u32::MAX >> 1;
    overlapped
}

#[cfg(unix)]
fn unlock(file: &File) {
    use std::os::fd::AsRawFd;
    // SAFETY: a plain syscall on a descriptor we own.
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
}

#[cfg(windows)]
fn unlock(file: &File) {
    use std::os::windows::io::AsRawHandle;
    let mut overlapped = far_byte();
    // SAFETY: as in `try_lock`.
    unsafe { windows_sys::Win32::Storage::FileSystem::UnlockFileEx(file.as_raw_handle(), 0, 1, 0, &mut overlapped) };
}

/// The daemon of `dirs`, as its lock says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Daemon {
    /// Nobody holds the lock.
    None,
    /// The lock is held, and its record is not that holder's yet: empty
    /// or cut short — a daemon that has just taken the lock, or one that
    /// cleared it on its way out — or the pid of a process that is gone,
    /// left by a daemon that crashed, read before the next one wrote its
    /// own. Who it is, is not known: it is waited for, never named.
    Changing,
    /// The lock's holder: its pid, its build, its protocol's fingerprint
    /// and its own program, `molf-server` — the window of the same build
    /// lies beside it, for a window of another build to reopen as (DM20).
    /// `exe` is `None` when the daemon could not name its program.
    Running { pid: u32, build: String, wire: String, exe: Option<PathBuf> },
}

/// The line a daemon writes into its lock as it takes it: pid, build, the
/// protocol's fingerprint and its program, whole, ended by a newline, so a
/// reader tells a whole record from one being written. The program is last,
/// since a path may hold spaces. The holders' protocol is not in it: a
/// daemon never ends a holder over a version, so nobody outside would read
/// it (D313).
pub fn record(pid: u32, build: &str, wire: &str, exe: &Path) -> String {
    format!("{pid} {build} {wire} {}\n", exe.display())
}

/// The daemon of `dirs` now.
pub fn daemon(dirs: &Dirs) -> Daemon {
    if !lock_held(dirs).unwrap_or(false) {
        return Daemon::None;
    }
    let text = std::fs::read_to_string(dirs.lock()).unwrap_or_default();
    match parse(&text) {
        Some((pid, build, wire, exe)) if crate::process::alive(pid) => Daemon::Running { pid, build, wire, exe },
        _ => Daemon::Changing,
    }
}

/// The build of the daemon that runs now, when one does and its record is
/// whole.
pub fn build(dirs: &Dirs) -> Option<String> {
    match daemon(dirs) {
        Daemon::Running { build, .. } => Some(build),
        Daemon::None | Daemon::Changing => None,
    }
}

/// A whole record: a line with the pid and, after spaces, the build, the
/// fingerprint and the program. Builds before any of these are not read
/// (D209): nothing before release is kept compatible.
fn parse(text: &str) -> Option<(u32, String, String, Option<PathBuf>)> {
    let line = text.strip_suffix('\n')?;
    let mut fields = line.splitn(4, ' ');
    let pid = fields.next()?.parse().ok().filter(|pid| *pid > 0)?;
    let mut field = || fields.next().filter(|f| !f.is_empty()).map(str::to_string);
    let (build, wire) = (field()?, field()?);
    let exe = field().map(PathBuf::from);
    Some((pid, build, wire, exe))
}

/// The master of the daemon of `dirs` — the one process a client asks to
/// stop or restart it (D319) — as its record names it: `None` when no
/// daemon runs. A record that is not whole is a daemon coming or going, and
/// is waited for (`LEAVE` at most): coming, it is the master that writes
/// it; going, the lock comes free. The pid is read under the master's own
/// lock, held for its whole life, so the number is its.
fn master(dirs: &Dirs) -> io::Result<Option<u32>> {
    let deadline = Instant::now() + LEAVE;
    loop {
        match daemon(dirs) {
            Daemon::Running { pid, .. } => return Ok(Some(pid)),
            Daemon::None => return Ok(None),
            Daemon::Changing if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Daemon::Changing => {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "the daemon's lock has no whole record"));
            }
        }
    }
}

/// Asks the daemon of `dirs` to stop, and returns at once: its master hands
/// the stop to its worker, which ends every session (DM4) — and ends a
/// worker that does not carry it out in time (D318). The one way any client
/// stops the daemon, whatever its build (D319). Whether one was asked: no
/// daemon is nothing to stop.
pub fn ask_stop(dirs: &Dirs) -> io::Result<bool> {
    let Some(pid) = master(dirs)? else { return Ok(false) };
    crate::process::leave("daemon", pid)?;
    Ok(true)
}

/// [`ask_stop`], then the wait for the lock to come free: `molf --stop &&
/// molf` starts a new daemon rather than finding the old one on its way
/// out.
pub fn stop(dirs: &Dirs) -> io::Result<()> {
    if !ask_stop(dirs)? {
        return Ok(());
    }
    let deadline = Instant::now() + LEAVE;
    while lock_held(dirs)? {
        if Instant::now() > deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "the daemon did not leave in time"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// Asks the daemon of `dirs` to leave and keep its sessions for the next
/// one, then waits for it to be gone: the lock free, or held by another
/// process. A signal, which every build reads the same, whatever its
/// protocol (`process::restart`). No daemon is gone already.
///
/// A client that does not hold back after a restart — a window afar's
/// `proxy` — may start the next daemon before the lock is ever seen free:
/// measured 2026-10-23, such a starter took the lock 24 ms after the old
/// daemon let go, and a look every 20 ms then never saw it free and said,
/// after ten seconds, that a daemon that had gone did not stop. Whose the
/// new daemon is, is the caller's to read.
pub fn restart(dirs: &Dirs) -> io::Result<()> {
    let Some(pid) = master(dirs)? else { return Ok(()) };
    crate::process::restart("daemon", pid)?;
    let deadline = Instant::now() + LEAVE;
    while lock_held(dirs)? {
        if matches!(daemon(dirs), Daemon::Running { pid: other, .. } if other != pid) {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "the daemon did not leave in time"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A record is `pid build wire exe`, whole only with its newline; the
    /// program's path is read whole, spaces and all, and nothing else
    /// follows it — no holder protocol (D313). A daemon that could not
    /// name its program writes an empty one.
    #[test]
    fn a_record_is_read_only_whole() {
        let exe = Path::new("/Applications/molf app/molf-server");
        assert_eq!(record(812, "a1b2c3d", "f00d", exe), "812 a1b2c3d f00d /Applications/molf app/molf-server\n");
        assert_eq!(
            parse(&record(812, "a1b2c3d", "f00d", exe)),
            Some((812, "a1b2c3d".into(), "f00d".into(), Some(exe.to_path_buf()))),
            "the path whole, spaces and all"
        );
        assert_eq!(
            parse(&record(812, "a1b2c3d", "f00d", Path::new(""))),
            Some((812, "a1b2c3d".into(), "f00d".into(), None))
        );
        assert_eq!(parse("812 a1b2 f00d /x"), None, "cut short");
        assert_eq!(parse(""), None, "not written yet");
        assert_eq!(parse("812 a1b2c3d\n"), None, "no fingerprint: not a record of any build now");
        assert_eq!(parse("x y z\n"), None);
    }

    /// The lock held and its record not whole, or another process's that
    /// is gone, is a daemon changing — never a build to name.
    #[test]
    fn a_held_lock_without_a_whole_record_is_changing() {
        let temp = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(temp.path().join("c"), temp.path().join("s"), temp.path().join("r"));
        std::fs::create_dir_all(&dirs.runtime).unwrap();
        assert_eq!(daemon(&dirs), Daemon::None);
        let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dirs.lock()).unwrap();
        assert!(try_lock(&lock, true).unwrap());
        assert_eq!(daemon(&dirs), Daemon::Changing, "empty");
        std::fs::write(dirs.lock(), format!("{} ab", std::process::id())).unwrap();
        assert_eq!(daemon(&dirs), Daemon::Changing, "cut short");
        // A pid no process has: the record of a daemon that crashed.
        std::fs::write(dirs.lock(), record(i32::MAX as u32 - 3, "old", "w", Path::new("/x"))).unwrap();
        assert_eq!(daemon(&dirs), Daemon::Changing, "a dead pid's");
        std::fs::write(dirs.lock(), record(std::process::id(), "abc", "w", Path::new("/x"))).unwrap();
        let me = std::process::id();
        assert_eq!(
            daemon(&dirs),
            Daemon::Running { pid: me, build: "abc".into(), wire: "w".into(), exe: Some("/x".into()) }
        );
        drop(lock);
        // A test beside this one forks with `pre_exec`, and until its child
        // execs, the child holds a copy of every descriptor — this lock's
        // too, and a `flock` lives as long as any copy does. Gone a moment
        // later.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while daemon(&dirs) != Daemon::None && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(daemon(&dirs), Daemon::None);
    }
}
