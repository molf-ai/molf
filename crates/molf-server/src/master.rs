//! The daemon as two processes (holders.md, «Мастер и рабочий», D308): the
//! master holds the lock and nothing else, and keeps a worker — the daemon
//! proper — running. It knows no session, no holder and no socket; all it
//! reads of the worker is how it ended.
//!
//! - exit code 0: the worker left on purpose (a stop, a restart for another
//!   build, idle with nothing to keep, DM3) — the master follows it;
//! - anything else — a panic, `abort`, `kill -9`, the OOM killer — and the
//!   worker is started again: after 1 s, then 10 s, then once a minute, for
//!   as long as it takes; a worker that lived a minute starts the count
//!   anew. Nothing runs unseen (D307): sessions live in their holders, and
//!   a worker is what shows them.
//!
//! The master and its worker are always one build, so nothing passes
//! between them but the exit code and the two signals the master hands on.

use std::{
    io,
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use molf_platform::Dirs;

use crate::lifecycle;

/// The hidden command that runs the worker.
pub const WORKER: &str = "worker";

/// The pauses before a crashed worker is started again, in multiples of
/// the first (`Timing::worker_restart`, a second); the last one for good.
const BACKOFF: [u32; 3] = [1, 10, 60];

/// A worker that lived this long crashed for a reason of its own: the
/// pauses start again from the first.
const STEADY: Duration = Duration::from_secs(60);

/// Runs as the master: detach, take the lock, keep a worker, leave with it.
/// Returns only when another daemon already holds the lock.
pub fn run(dirs: Dirs, build: &str) -> io::Result<()> {
    lifecycle::daemonise(&dirs)?;
    let Some(lock) = lifecycle::try_lock(&dirs, build)? else {
        return Ok(());
    };
    let worker = Arc::new(AtomicU32::new(0));
    let leaving = Arc::new(AtomicBool::new(false));
    // A stop and a restart are the worker's to carry out; the master only
    // hands them on, and leaves once the worker has.
    let (asked, stop) = (worker.clone(), leaving.clone());
    molf_platform::process::on_leave("daemon", move || {
        stop.store(true, Ordering::SeqCst);
        if let Some(pid) = running(&asked) {
            let _ = molf_platform::process::leave("daemon", pid);
        }
    })?;
    let (asked, stop) = (worker.clone(), leaving.clone());
    molf_platform::process::on_restart("daemon", move || {
        stop.store(true, Ordering::SeqCst);
        if let Some(pid) = running(&asked) {
            let _ = molf_platform::process::restart("daemon", pid);
        }
    })?;
    let exe = own_exe()?;
    let first = crate::Timing::from_env().worker_restart;
    let mut crashes = 0usize;
    while !leaving.load(Ordering::SeqCst) {
        let started = Instant::now();
        let mut child = match worker_command(&exe, &dirs).spawn() {
            Ok(child) => child,
            // On macOS a file removed under a running program cannot be
            // started again: the sessions wait in their holders for the
            // next window (holders.md, assumption 8).
            Err(error) => {
                tracing::error!("worker not started from {}: {error}", exe.display());
                break;
            }
        };
        worker.store(child.id(), Ordering::SeqCst);
        tracing::info!(worker = child.id(), "worker started");
        let status = child.wait()?;
        worker.store(0, Ordering::SeqCst);
        if status.success() {
            break;
        }
        if started.elapsed() >= STEADY {
            crashes = 0;
        }
        let pause = first * BACKOFF[crashes.min(BACKOFF.len() - 1)];
        crashes += 1;
        tracing::warn!(%status, crashes, "worker died; starting another in {pause:?}");
        let resume = Instant::now() + pause;
        while Instant::now() < resume && !leaving.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    lock.clear();
    tracing::info!("leaving");
    std::process::exit(0)
}

fn running(worker: &AtomicU32) -> Option<u32> {
    Some(worker.load(Ordering::SeqCst)).filter(|pid| *pid != 0)
}

/// This program, to start again as the worker. On Linux the kernel's own
/// name for it, which still starts after the file was replaced or removed
/// by an update.
fn own_exe() -> io::Result<PathBuf> {
    if cfg!(target_os = "linux") {
        return Ok(PathBuf::from("/proc/self/exe"));
    }
    std::env::current_exe()
}

/// The worker's standard input is a pipe the master never writes: its end
/// is how the worker learns the master is gone (`lib.rs`). Its output goes
/// where the master's does — the daemon's log.
fn worker_command(exe: &std::path::Path, dirs: &Dirs) -> Command {
    let mut command = Command::new(exe);
    // Named as the program it is, not as `/proc/self/exe`, in `ps` and to
    // whoever looks for it by name.
    #[cfg(unix)]
    if let Ok(path) = std::env::current_exe() {
        std::os::unix::process::CommandExt::arg0(&mut command, path);
    }
    command.arg(WORKER).args(dirs.as_args()).stdin(Stdio::piped());
    command
}
