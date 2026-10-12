//! The pty under a session: opening the pair, starting the program on it,
//! the threads that read and write it, and waiting for the program's end.
//! What a session does with the bytes is the root's.

use std::{
    fs::File,
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::process::CommandExt,
    },
    process::Command,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use molf_platform::wake::{Ready, WakeReader, Waker};

use crate::{Event, Exit, Launch, PtyId, Shared, Size, input::write_queued};

/// How long `reap` pauses before waiting again for a child it found running.
/// Only reached when `waitid` fails without the child having exited.
pub(crate) const REAP_RETRY: Duration = Duration::from_millis(50);

/// Blocks until the child has exited, leaving it a zombie (`WNOWAIT`) so
/// that the pid stays the child's until it is reaped. Returns whether that
/// was seen; a failure other than an interruption is not an exit.
pub(crate) fn wait_for_exit(child: libc::pid_t) -> bool {
    loop {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::waitid(libc::P_PID, child as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT) };
        if rc == 0 {
            return true;
        }
        if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return false;
        }
    }
}

/// The child's exit, if it has exited. WNOHANG: after `wait_for_exit` the
/// child is a zombie and this returns at once; if that wait failed — the
/// child is not ours to wait for — this must not block with the lock held
/// either. `None` is a child still running.
pub(crate) fn try_reap(child: libc::pid_t) -> Option<Exit> {
    loop {
        let mut status: libc::c_int = 0;
        let rc = unsafe { libc::waitpid(child, &mut status, libc::WNOHANG) };
        if rc == child {
            return Some(if libc::WIFEXITED(status) {
                Exit::Code(libc::WEXITSTATUS(status))
            } else if libc::WIFSIGNALED(status) {
                Exit::Signal(libc::WTERMSIG(status))
            } else {
                Exit::Unknown
            });
        }
        if rc == 0 {
            return None;
        }
        if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return Some(Exit::Unknown);
        }
    }
}

fn default_env(id: PtyId) -> Vec<(String, String)> {
    vec![
        // No terminfo of our own ships, so the name every program knows.
        ("TERM".to_string(), "xterm-256color".to_string()),
        ("COLORTERM".to_string(), "truecolor".to_string()),
        ("TERM_PROGRAM".to_string(), "molf".to_string()),
        ("TERM_PROGRAM_VERSION".to_string(), env!("CARGO_PKG_VERSION").to_string()),
        ("MOLF_SESSION".to_string(), id.0.to_string()),
    ]
}

/// Start the program on the slave side of a pty, as the leader of a new
/// session with the pty as its controlling terminal — what `login_tty` does,
/// without doing it by hand after a raw `fork`.
///
/// `Command` is the point: between its fork and its exec it runs nothing
/// that allocates or takes a lock, which is all a child of a threaded daemon
/// may do; it resets SIGPIPE, which the Rust runtime ignores in the daemon,
/// and the signal mask to their defaults, so that `yes | head -1` ends
/// quietly as it does in any other terminal; and a program that cannot be
/// executed or a folder that cannot be entered comes back as an error
/// instead of a child that exits 127.
pub(crate) fn start(id: PtyId, launch: &Launch, slave: File) -> io::Result<libc::pid_t> {
    let mut command = Command::new(&launch.program);
    command
        .args(&launch.args)
        .current_dir(&launch.cwd)
        .envs(default_env(id))
        .envs(launch.env.iter().map(|(key, value)| (key, value)));
    for name in &launch.unset {
        command.env_remove(name);
    }
    command.stdin(slave.try_clone()?).stdout(slave.try_clone()?).stderr(slave);
    // SAFETY: setsid, ioctl and fcntl are async-signal-safe, and nothing
    // else runs here. Standard input is the slave by the time this closure
    // runs.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            // The program gets the pty and nothing else of the daemon's:
            // not a descriptor some library opened without CLOEXEC, nor the
            // other end of a pipe caught half made (D153).
            molf_platform::fds::cloexec_above_stderr();
            Ok(())
        });
    }
    let child = command.spawn()?;
    // The pid is all we keep: the reader waits for it itself, under the lock
    // `kill` signals under, which `Child::wait` would not know about. The
    // parent's copies of the slave go with `command`: kept open, they would
    // keep the reader from ever seeing the hangup.
    Ok(child.id() as libc::pid_t)
}

// The slave end is opened in a way of each system's own (`open_slave`), and
// only these two are written: another system is a port to make, not a build
// that happens to compile and then misbehaves.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
compile_error!("molf-session opens ptys on Linux and macOS only");

/// A new pty pair, both ends close-on-exec. Nothing but the child may hold
/// the slave: a copy inherited by any other process — a concurrent launch in
/// this daemon — keeps the terminal open after the program's exit, and the
/// reader never sees the hangup that ends the session.
pub(crate) fn open_terminal(size: Size) -> io::Result<(File, File)> {
    let master = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | MASTER_CLOEXEC) };
    if master < 0 {
        return Err(io::Error::last_os_error());
    }
    let master = unsafe { File::from_raw_fd(master) };
    #[cfg(not(target_os = "linux"))]
    set_cloexec(&master)?;
    if unsafe { libc::grantpt(master.as_raw_fd()) } < 0 || unsafe { libc::unlockpt(master.as_raw_fd()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let slave = open_slave(&master)?;
    if unsafe { libc::ioctl(slave.as_raw_fd(), libc::TIOCSWINSZ, &size.winsize()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((master, slave))
}

#[cfg(target_os = "linux")]
const MASTER_CLOEXEC: libc::c_int = libc::O_CLOEXEC;
// Darwin's posix_openpt rejects O_CLOEXEC; the flag is set right after, and a
// fork in between is the one window left.
#[cfg(not(target_os = "linux"))]
const MASTER_CLOEXEC: libc::c_int = 0;

#[cfg(not(target_os = "linux"))]
fn set_cloexec(file: &File) -> io::Result<()> {
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// TIOCGPTPEER opens the slave atomically with CLOEXEC, without a shared
/// ptsname buffer or a path lookup that could race with another mount.
#[cfg(target_os = "linux")]
fn open_slave(master: &File) -> io::Result<File> {
    let flags = libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC;
    let slave = unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCGPTPEER, flags) };
    if slave < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(slave) })
}

/// By name, which Darwin hands out through TIOCPTYGNAME into a buffer of our
/// own rather than through `ptsname`'s static one.
#[cfg(target_os = "macos")]
fn open_slave(master: &File) -> io::Result<File> {
    let mut name = [0 as libc::c_char; 128];
    if unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCPTYGNAME as _, name.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let slave = unsafe { libc::open(name.as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) };
    if slave < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(slave) })
}

/// The reader and the writer. Both hold the session's shared part; neither
/// holds the `Session`, whose drop is what kills the program.
pub(crate) fn spawn_threads(
    shared: &Arc<Shared>,
    writer_master: File,
    reader_master: File,
    (waker, wake_reader): (Waker, WakeReader),
    child: libc::pid_t,
) {
    let id = shared.id;
    let waker = Arc::new(waker);
    let writer = shared.clone();
    std::thread::Builder::new()
        .name(format!("pty-in-{}", id.0))
        .spawn(move || write_queued(&writer.input, writer_master))
        .expect("pty writer thread");

    // The program's exit is heard from the process, not only from the pty:
    // whatever it left behind holding the terminal — a server that called
    // `setsid`, a `nohup` job — keeps the pty open for as long as it lives,
    // and the session ends when its program does (DM10).
    let exited = waker.clone();
    std::thread::Builder::new()
        .name(format!("pty-wait-{}", id.0))
        .spawn(move || {
            if wait_for_exit(child) {
                exited.wake();
            }
        })
        .expect("pty wait thread");

    let reader = shared.clone();
    std::thread::Builder::new()
        .name(format!("pty-{}", id.0))
        .spawn(move || read_until_exit(&reader, reader_master, child, &waker, wake_reader))
        .expect("pty reader thread");
}

/// How long the reader goes on after the program's exit, for what it wrote
/// just before: the kernel moves a pty's output to the master side on a work
/// queue of its own, so the last bytes may be readable only a moment after
/// the exit. Without anything else holding the terminal the end of the pty
/// comes much sooner; this bounds the wait when something does.
const AFTER_EXIT: Duration = Duration::from_millis(200);

fn read_until_exit(shared: &Shared, mut master: File, child: libc::pid_t, waker: &Waker, mut exited: WakeReader) {
    let mut buf = vec![0u8; 65536];
    let mut deadline: Option<Instant> = None;
    loop {
        let timeout = deadline.map(|at| at.saturating_duration_since(Instant::now()));
        match exited.wait(master.as_raw_fd(), waker, timeout) {
            Ok(Ready::Socket) => {}
            Ok(Ready::Woken) => {
                deadline.get_or_insert_with(|| Instant::now() + AFTER_EXIT);
                continue;
            }
            // An interrupted wait reads as a timeout too: only a deadline
            // that has passed ends the loop.
            Ok(Ready::Timeout) if deadline.is_some_and(|at| Instant::now() >= at) => break,
            Ok(Ready::Timeout) => continue,
            Err(_) => break,
        }
        let n = match master.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            // EIO on the master means the slave side is closed: the program
            // exited, and with it — it leads the session — the kernel hung
            // the terminal up under what it left behind in its session.
            Err(_) => break,
        };
        // `MOLF_LOG=molf_session::pty=trace`; the head is built only then.
        tracing::trace!(target: "molf_session::pty", session = shared.id.0, bytes = n, head = ?String::from_utf8_lossy(&buf[..n.min(80)]), "read");
        shared.term.lock().unwrap().feed(&buf[..n]);
        shared.bytes.fetch_add(n as u64, Ordering::Relaxed);
        shared.deliver_reported();
        shared.emit(Event::Output);
    }
    shared.input.close();
    let exit = shared.reap(child);
    shared.emit(Event::Output);
    shared.emit(Event::Exited(exit));
}
