//! The running daemon as its files say, for those who cannot ask it: a
//! client of another build cannot read its hello (D204). Whether one runs is
//! its lock, held for its whole life (DM2); who it is, the record inside the
//! lock — its pid, how it is asked to leave, its build, and the fingerprint
//! of the protocol it speaks (D286), written whole in one line as it takes
//! the lock (D242); its children, how many sessions it has.

use std::{
    fs::File,
    io,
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
    /// The lock's holder: its pid, its build and its protocol's
    /// fingerprint — `"unknown"` for what a daemon did not write: its build
    /// before D242, its fingerprint before D286. `holders` for a daemon
    /// whose sessions outlive it (docs/plan/holders.md); `None` before.
    Running { pid: u32, build: String, wire: String, holders: Option<Holders> },
}

/// What a daemon whose sessions have holders says of itself in its record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holders {
    /// The holder protocol it speaks.
    pub version: u16,
    /// Its own program, `molf-server`: the window of the same build lies
    /// beside it, for a window of an older one to reopen as.
    pub exe: std::path::PathBuf,
}

/// The line a daemon writes into its lock as it takes it: pid, build and
/// the protocol's fingerprint, whole, ended by a newline, so a reader tells
/// a whole record from one being written. The fingerprint is last: a record
/// of a daemon before D286 reads as an unknown one, so as another protocol.
pub fn record(pid: u32, build: &str, wire: &str) -> String {
    format!("{pid} {build} {wire}\n")
}

/// The record of a daemon with holders: the holder protocol after the
/// fingerprint, and the program last, since a path may hold spaces. A
/// reader of a build before holders reads its first three fields and stops.
pub fn record_with_holders(pid: u32, build: &str, wire: &str, holders: &Holders) -> String {
    format!("{pid} {build} {wire} {} {}\n", holders.version, holders.exe.display())
}

/// The daemon of `dirs` now.
pub fn daemon(dirs: &Dirs) -> Daemon {
    if !lock_held(dirs).unwrap_or(false) {
        return Daemon::None;
    }
    let text = std::fs::read_to_string(dirs.lock()).unwrap_or_default();
    match parse(&text) {
        Some((pid, build, wire, holders)) if crate::process::alive(pid) => {
            Daemon::Running { pid, build, wire, holders }
        }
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

/// A whole record: a line with the pid and, after spaces, the build and
/// the fingerprint.
fn parse(text: &str) -> Option<(u32, String, String, Option<Holders>)> {
    let line = text.strip_suffix('\n')?;
    let mut fields = line.splitn(5, ' ');
    let pid = fields.next()?.parse().ok().filter(|pid| *pid > 0)?;
    let mut field = || fields.next().map(str::trim).filter(|f| !f.is_empty()).unwrap_or("unknown").to_string();
    let (build, wire) = (field(), field());
    let holders = fields.next().and_then(|version| version.parse().ok()).and_then(|version| {
        let exe = fields.next().filter(|exe| !exe.is_empty())?;
        Some(Holders { version, exe: exe.into() })
    });
    Some((pid, build, wire, holders))
}

/// Asks the daemon in the lock file to leave, then waits for the lock to
/// come free. Its sessions end as in a crash; the next daemon starts with
/// none (DM13).
pub fn stop(dirs: &Dirs) -> io::Result<()> {
    let Daemon::Running { pid, .. } = daemon(dirs) else {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "no whole record in the daemon's lock file"));
    };
    // The pid is read under the daemon's own lock, which it holds for its
    // whole life, so the number is its. One that cannot be asked — killed
    // half-way through its start — is ended outright, the last resort.
    crate::process::leave("daemon", pid)?;
    let deadline = Instant::now() + LEAVE;
    while lock_held(dirs)? {
        if Instant::now() > deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "the other daemon did not leave in time"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// Asks the daemon of `dirs` to leave and keep its sessions for the next
/// one, then waits for the lock to come free. A signal, which every build
/// with holders reads the same, whatever its protocol (`process::restart`).
/// `Unsupported` for a daemon before holders: its sessions would close.
pub fn restart(dirs: &Dirs) -> io::Result<()> {
    let Daemon::Running { pid, holders, .. } = daemon(dirs) else {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "no whole record in the daemon's lock file"));
    };
    if holders.is_none() {
        return Err(io::Error::new(io::ErrorKind::Unsupported, "the daemon has no holders"));
    }
    crate::process::restart("daemon", pid)?;
    let deadline = Instant::now() + LEAVE;
    while lock_held(dirs)? {
        if Instant::now() > deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "the other daemon did not leave in time"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// How many sessions the daemon of `dirs` has, told by its processes
/// rather than by asking it: a daemon of another build is not spoken to
/// (D204, D223). The window asks it of its own machine, `molf-server proxy`
/// of the one it runs on, for the window across `ssh`. Every session is a child of the daemon that leads a
/// terminal of its own (`setsid` and `TIOCSCTTY` in molf-session); the
/// other things it starts — an agent's `--version`, the login shell asked
/// for the environment — have no terminal. `None` when the processes could
/// not be read: then the person is asked, never the daemon replaced.
pub fn sessions(dirs: &Dirs) -> Option<usize> {
    let Daemon::Running { pid, .. } = daemon(dirs) else { return None };
    children_with_terminal(pid).map(|children| children.len())
}

/// On Windows a session is a pseudoconsole, and every pseudoconsole is a
/// console host the daemon started: `OpenConsole.exe` from molf's own
/// ConPTY, `conhost.exe` from the system's. One per session, and nothing
/// else the daemon starts has one of its own — its helpers run without a
/// console (`CREATE_NO_WINDOW`).
#[cfg(windows)]
fn children_with_terminal(parent: u32) -> Option<Vec<u32>> {
    use crate::windows::inspect;
    if !crate::process::alive(parent) {
        return None;
    }
    let all = inspect::snapshot();
    Some(all.iter().filter(|e| e.parent == parent && inspect::is_console_host(&e.name)).map(|e| e.pid).collect())
}

/// The children of `parent` that have a controlling terminal, by pid.
/// Android has `/proc` as Linux has; the phone's core is built with this
/// crate though it never counts sessions.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn children_with_terminal(parent: u32) -> Option<Vec<u32>> {
    // A pid whose process is gone would count nothing, and nothing would
    // read as "no sessions".
    if !std::path::Path::new(&format!("/proc/{parent}")).is_dir() {
        return None;
    }
    let mut children = Vec::new();
    for entry in std::fs::read_dir("/proc").ok()?.map_while(Result::ok) {
        let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<u32>().ok()) else { continue };
        // Gone meanwhile: not a session.
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else { continue };
        if stat_parent_with_terminal(&stat) == Some(parent) {
            children.push(pid);
        }
    }
    Some(children)
}

/// The parent of a `/proc/<pid>/stat` line's process when it has a
/// controlling terminal. The name in parentheses may hold spaces and
/// parentheses of its own: the fields are counted from its last `)`.
#[cfg(any(target_os = "linux", target_os = "android", test))]
fn stat_parent_with_terminal(stat: &str) -> Option<u32> {
    let (_, rest) = stat.rsplit_once(')')?;
    // state ppid pgrp session tty_nr
    let fields: Vec<&str> = rest.split_whitespace().take(5).collect();
    let tty: i64 = fields.get(4)?.parse().ok()?;
    (tty != 0).then(|| fields[1].parse().ok()).flatten()
}

#[cfg(target_os = "macos")]
fn children_with_terminal(parent: u32) -> Option<Vec<u32>> {
    let out = std::process::Command::new("/bin/ps").args(["-A", "-o", "pid=,ppid=,tty="]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let parent = parent.to_string();
    let listed = String::from_utf8_lossy(&out.stdout);
    let children = listed
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let pid = fields.next()?.parse().ok()?;
            // `??` is no terminal.
            (fields.next() == Some(parent.as_str()) && fields.next().is_some_and(|tty| !tty.starts_with('?')))
                .then_some(pid)
        })
        .collect();
    Some(children)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A record is whole only with its newline; one with a pid alone is a
    /// daemon of a build before records — of an unknown build, not none —
    /// and one without a fingerprint is of an unknown protocol.
    #[test]
    fn a_record_is_read_only_whole() {
        let read = |build: &str, wire: &str| Some((812, build.to_string(), wire.to_string(), None));
        assert_eq!(parse(&record(812, "a1b2c3d", "f00d")), read("a1b2c3d", "f00d"));
        assert_eq!(parse("812 a1b2"), None, "cut short");
        assert_eq!(parse(""), None, "not written yet");
        assert_eq!(parse("812\n"), read("unknown", "unknown"));
        assert_eq!(parse("812 a1b2c3d\n"), read("a1b2c3d", "unknown"), "before D286");
        assert_eq!(parse("x y\n"), None);
        let holders = Holders { version: 1, exe: "/Applications/molf app/molf-server".into() };
        assert_eq!(
            parse(&record_with_holders(812, "a1b2c3d", "f00d", &holders)),
            Some((812, "a1b2c3d".into(), "f00d".into(), Some(holders))),
            "the path whole, spaces and all"
        );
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
        std::fs::write(dirs.lock(), record(i32::MAX as u32 - 3, "old", "w")).unwrap();
        assert_eq!(daemon(&dirs), Daemon::Changing, "a dead pid's");
        std::fs::write(dirs.lock(), record(std::process::id(), "abc", "w")).unwrap();
        let me = std::process::id();
        assert_eq!(daemon(&dirs), Daemon::Running { pid: me, build: "abc".into(), wire: "w".into(), holders: None });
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

    /// A session is a child with a terminal; a name with a parenthesis
    /// and spaces of its own does not shift the fields.
    #[test]
    fn a_session_is_a_child_with_a_terminal() {
        assert_eq!(stat_parent_with_terminal("812 (zsh) S 700 812 812 34817 812 4194560 0"), Some(700));
        assert_eq!(stat_parent_with_terminal("813 (claude (x) y) S 700 813 813 34818 813 0"), Some(700));
        assert_eq!(stat_parent_with_terminal("900 (bash) S 700 900 900 0 -1 0"), None, "no terminal");
        assert_eq!(stat_parent_with_terminal("garbage"), None);
    }

    /// The window's own children: one that leads a terminal is counted,
    /// one without is not, and a pid nobody has is not "no sessions".
    #[cfg(target_os = "linux")]
    #[test]
    fn children_are_counted_by_their_terminal() {
        use std::os::{fd::FromRawFd as _, unix::process::CommandExt as _};
        let (mut leader, mut follower) = (0, 0);
        // SAFETY: plain calls; the descriptors are owned right after.
        let opened = unsafe {
            libc::openpty(&mut leader, &mut follower, std::ptr::null_mut(), std::ptr::null(), std::ptr::null())
        };
        assert_eq!(opened, 0);
        let (_leader, follower) = unsafe { (std::fs::File::from_raw_fd(leader), std::fs::File::from_raw_fd(follower)) };
        let alone = || {
            let mut command = std::process::Command::new("sleep");
            command.arg("30");
            // SAFETY: async-signal-safe calls between fork and exec.
            unsafe {
                command.pre_exec(|| {
                    libc::setsid();
                    Ok(())
                })
            };
            command
        };
        let mut without = alone().spawn().unwrap();
        let mut session = alone();
        session.stdin(follower.try_clone().unwrap());
        // SAFETY: as above; stdin is the terminal by then.
        unsafe {
            session.pre_exec(|| {
                libc::ioctl(0, libc::TIOCSCTTY, 0);
                Ok(())
            })
        };
        let mut with = session.spawn().unwrap();
        let counted = children_with_terminal(std::process::id()).unwrap();
        for child in [&mut without, &mut with] {
            child.kill().unwrap();
            child.wait().unwrap();
        }
        // Other tests run children of this process meanwhile: only these
        // two are looked at.
        assert!(counted.contains(&with.id()));
        assert!(!counted.contains(&without.id()));
        assert_eq!(children_with_terminal(u32::MAX), None);
    }
}
