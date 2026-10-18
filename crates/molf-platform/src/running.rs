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
    /// before D242, its fingerprint before D286.
    Running { pid: u32, build: String, wire: String },
}

/// The line a daemon writes into its lock as it takes it: pid, build and
/// the protocol's fingerprint, whole, ended by a newline, so a reader tells
/// a whole record from one being written. The fingerprint is last: a record
/// of a daemon before D286 reads as an unknown one, so as another protocol.
pub fn record(pid: u32, build: &str, wire: &str) -> String {
    format!("{pid} {build} {wire}\n")
}

/// The daemon of `dirs` now.
pub fn daemon(dirs: &Dirs) -> Daemon {
    if !lock_held(dirs).unwrap_or(false) {
        return Daemon::None;
    }
    let text = std::fs::read_to_string(dirs.lock()).unwrap_or_default();
    match parse(&text) {
        Some((pid, build, wire)) if crate::process::alive(pid) => Daemon::Running { pid, build, wire },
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
fn parse(text: &str) -> Option<(u32, String, String)> {
    let line = text.strip_suffix('\n')?;
    let mut fields = line.split(' ');
    let pid = fields.next()?.parse().ok().filter(|pid| *pid > 0)?;
    let mut field = || fields.next().map(str::trim).filter(|f| !f.is_empty()).unwrap_or("unknown").to_string();
    let (build, wire) = (field(), field());
    Some((pid, build, wire))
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

/// iOS: the phone's core is built with this crate though it never counts a
/// daemon's sessions, and an app may not list other processes.
#[cfg(not(any(windows, target_os = "linux", target_os = "android", target_os = "macos")))]
fn children_with_terminal(_parent: u32) -> Option<Vec<u32>> {
    None
}

/// One session of the daemon, as the kernel knows it: what `molf-server ctl`
/// shows beside the list, which says neither when a session started nor
/// when it last printed — the daemon does not keep either, and putting them
/// on the wire would change the protocol for two numbers a script wants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionProcess {
    /// `MOLF_SESSION` of its environment, the session's id.
    pub session: u64,
    /// `MOLF_INCARNATION` of its environment.
    pub incarnation: u32,
    pub pid: u32,
    /// When the process started: when this incarnation of the session did.
    pub started: Option<std::time::SystemTime>,
    /// When something was last written to its terminal: the terminal's
    /// mtime, which Linux moves on a write, at most every eight seconds (so
    /// that it does not tell keystrokes apart).
    pub printed: Option<std::time::SystemTime>,
}

/// The leading process of each session of the daemon of `dirs`. `None` where
/// it cannot be read — no daemon, or a system without `/proc`: only Linux
/// tells another process's environment without asking.
pub fn session_processes(dirs: &Dirs) -> Option<Vec<SessionProcess>> {
    let Daemon::Running { pid, .. } = daemon(dirs) else { return None };
    session_processes_of(pid)
}

#[cfg(target_os = "linux")]
fn session_processes_of(daemon: u32) -> Option<Vec<SessionProcess>> {
    use std::time::SystemTime;
    let booted = std::fs::read_to_string("/proc/stat").ok().as_deref().and_then(boot_time);
    // SAFETY: a plain query with no arguments.
    let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    let mut out = Vec::new();
    for pid in children_with_terminal(daemon)? {
        // Gone meanwhile, or not ours to read: not a session to tell of.
        let Ok(environ) = std::fs::read(format!("/proc/{pid}/environ")) else { continue };
        let Some((session, incarnation)) = session_of(&environ) else { continue };
        let started = std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .as_deref()
            .and_then(start_ticks)
            .zip(booted)
            .filter(|_| ticks > 0)
            .map(|(start, boot)| SystemTime::UNIX_EPOCH + Duration::from_secs(boot) + ticks_to(start, ticks as u64));
        let printed = std::fs::metadata(format!("/proc/{pid}/fd/0")).and_then(|meta| meta.modified()).ok();
        out.push(SessionProcess { session, incarnation, pid, started, printed });
    }
    Some(out)
}

#[cfg(not(target_os = "linux"))]
fn session_processes_of(_daemon: u32) -> Option<Vec<SessionProcess>> {
    None
}

#[cfg(any(target_os = "linux", test))]
fn ticks_to(ticks: u64, per_second: u64) -> Duration {
    Duration::from_secs(ticks / per_second) + Duration::from_nanos((ticks % per_second) * 1_000_000_000 / per_second)
}

/// `btime` of `/proc/stat`: the boot, in seconds since the epoch.
#[cfg(any(target_os = "linux", test))]
fn boot_time(stat: &str) -> Option<u64> {
    stat.lines().find_map(|line| line.strip_prefix("btime ")).and_then(|secs| secs.trim().parse().ok())
}

/// `starttime` of a `/proc/<pid>/stat` line, in clock ticks since the boot:
/// the twentieth field after the name, which is counted from its last `)`.
#[cfg(any(target_os = "linux", test))]
fn start_ticks(stat: &str) -> Option<u64> {
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(19)?.parse().ok()
}

/// The session and incarnation the daemon put into a process's environment
/// (`launch.rs` in molf-server): both, or nothing.
#[cfg(any(target_os = "linux", test))]
fn session_of(environ: &[u8]) -> Option<(u64, u32)> {
    let mut session = None;
    let mut incarnation = None;
    for entry in environ.split(|byte| *byte == 0) {
        if let Some(value) = entry.strip_prefix(b"MOLF_SESSION=") {
            session = std::str::from_utf8(value).ok()?.parse().ok();
        } else if let Some(value) = entry.strip_prefix(b"MOLF_INCARNATION=") {
            incarnation = std::str::from_utf8(value).ok()?.parse().ok();
        }
    }
    session.zip(incarnation)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the kernel files say, read apart: the boot, a process's start
    /// in ticks, and the session the daemon put into its environment.
    #[test]
    fn a_session_process_is_read_from_its_files() {
        assert_eq!(boot_time("cpu  1 2 3\nbtime 1760000000\nprocesses 9\n"), Some(1_760_000_000));
        assert_eq!(boot_time("cpu 1\n"), None);
        let stat = "4242 (claude (x) y) S 700 4242 4242 34818 4242 4194560 1 2 3 4 5 6 7 8 20 0 1 0 123456 9 9";
        assert_eq!(start_ticks(stat), Some(123_456));
        assert_eq!(start_ticks("garbage"), None);
        assert_eq!(ticks_to(250, 100), Duration::from_millis(2500));
        let environ = b"HOME=/h\0MOLF_SESSION=77\0MOLF_INCARNATION=3\0PATH=/bin\0";
        assert_eq!(session_of(environ), Some((77, 3)));
        assert_eq!(session_of(b"MOLF_SESSION=77\0"), None, "both or nothing");
        assert_eq!(session_of(b"MOLF_SESSION=x\0MOLF_INCARNATION=1\0"), None);
    }

    /// A record is whole only with its newline; one with a pid alone is a
    /// daemon of a build before records — of an unknown build, not none —
    /// and one without a fingerprint is of an unknown protocol.
    #[test]
    fn a_record_is_read_only_whole() {
        let read = |build: &str, wire: &str| Some((812, build.to_string(), wire.to_string()));
        assert_eq!(parse(&record(812, "a1b2c3d", "f00d")), read("a1b2c3d", "f00d"));
        assert_eq!(parse("812 a1b2"), None, "cut short");
        assert_eq!(parse(""), None, "not written yet");
        assert_eq!(parse("812\n"), read("unknown", "unknown"));
        assert_eq!(parse("812 a1b2c3d\n"), read("a1b2c3d", "unknown"), "before D286");
        assert_eq!(parse("x y\n"), None);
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
        assert_eq!(daemon(&dirs), Daemon::Running { pid: me, build: "abc".into(), wire: "w".into() });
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
