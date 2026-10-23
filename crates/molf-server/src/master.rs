//! The daemon as two processes (D308, D312): the master holds the lock and
//! nothing else, and keeps a worker — the daemon proper — running. It knows
//! no session, no holder and no socket; all it reads of the worker is how
//! it ended, and all it says to it is a byte in its standard input.
//!
//! - exit code 0: the worker left on purpose (a stop, a restart, idle with
//!   nothing to keep, DM3) — the master follows it;
//! - [`PERMANENT`]: the worker cannot run here at all — its socket refused,
//!   its directories unusable, no `molf-hold` beside it. Another one would
//!   fail the same way: the master says so in the log and leaves;
//! - anything else — a panic, `abort`, `kill -9`, the OOM killer — and the
//!   worker is started again: after 1 s, then 10 s, then once a minute, for
//!   as long as it takes; a worker that lived a minute starts the count
//!   anew. A worker that could not be started counts as one that crashed;
//!   five such starts in a row and the master leaves. Nothing runs unseen
//!   (D307): sessions live in their holders, and a worker is what shows
//!   them.
//!
//! One loop on one thread, so that nothing is lost between threads: the
//! asks (`SIGTERM`, `SIGUSR1`; the two events on Windows) and the worker's
//! end are waited for together (`process::Asks`). A wish is handed on as a
//! byte in the worker's stdin — [`STOP`], [`RESTART`] — never as a signal
//! to its pid, which the worker may have given back already; a byte waits
//! in the pipe for a worker still starting. Its stdin closing is how the
//! worker learns the master is gone (`lib.rs`).

use std::{
    io::{self, Write as _},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    time::{Duration, Instant},
};

use molf_platform::{Dirs, process::Asks};

use crate::lifecycle;

/// The hidden command that runs the worker.
pub const WORKER: &str = "worker";

/// The flag that tells the worker the master's build (D312): a worker of
/// another one — the program file replaced under a running master — hands
/// the sessions to a daemon of its own build instead of serving them.
pub const BUILD_FLAG: &str = "--build";

/// The worker's exit code for "this cannot work here", after `EX_CONFIG`
/// of `sysexits.h`: the master does not start another.
pub const PERMANENT: i32 = 78;

/// The bytes the master writes into the worker's standard input.
pub const STOP: u8 = b'S';
pub const RESTART: u8 = b'R';

/// The pauses before a crashed worker is started again, in multiples of
/// the first (`Timing::worker_restart`, a second); the last one for good.
const BACKOFF: [u32; 3] = [1, 10, 60];

/// A worker that lived this long crashed for a reason of its own: the
/// pauses start again from the first.
const STEADY: Duration = Duration::from_secs(60);

/// Starts in a row that fail before the leaving: the program cannot be
/// run, and trying once a minute for ever helps nobody.
const FAILED_STARTS: usize = 5;

/// How long a new master tries for the lock. A look at the lock — a window
/// or a command asking whether a daemon runs (`running::lock_held`) — holds
/// it shared for an instant, and a single try took that look for a daemon.
/// And a worker of another build hands over to a daemon of its own while its
/// master still holds the lock, for the moment it takes to see the worker
/// leave.
const LOCK_WAIT: Duration = Duration::from_secs(2);

/// Runs as the master: detach, take the lock, keep a worker, leave with it.
/// Returns only when another daemon already holds the lock.
pub fn run(dirs: Dirs, build: &str) -> io::Result<()> {
    lifecycle::daemonise(&dirs)?;
    // Before the lock: its record says this process can be asked, which
    // with no handler yet would end it on `SIGUSR1`'s default action.
    let asks = Asks::install("daemon")?;
    let Some(lock) = take_lock(&dirs, build)? else {
        return Ok(());
    };
    let exe = own_exe()?;
    let first = crate::Timing::from_env().worker_restart;
    let mut wish: Option<u8> = None;
    let mut worker: Option<Worker> = None;
    let mut crashes = 0usize;
    let mut failed = 0usize;
    let mut resume = Instant::now();
    loop {
        if worker.is_none() {
            // A restart with no worker hands nothing over: the sessions are
            // in their holders, and the next daemon takes them.
            if wish == Some(RESTART) {
                tracing::info!("asked to restart with no worker running");
                break;
            }
            // A stop does not wait out a pause: the worker it starts takes
            // the holders over and hangs every one up (DM4).
            if wish.is_some() || Instant::now() >= resume {
                match Worker::start(&exe, &dirs, build) {
                    Ok(mut started) => {
                        failed = 0;
                        if let Some(byte) = wish {
                            started.tell(byte);
                        }
                        worker = Some(started);
                    }
                    // On macOS a file removed under a running program cannot
                    // be started again: the sessions wait in their holders
                    // for the next window (holders.md, assumption 2).
                    Err(error) => {
                        failed += 1;
                        tracing::error!(failed, "worker not started from {}: {error}", exe.display());
                        if failed >= FAILED_STARTS {
                            break;
                        }
                        resume = Instant::now() + pause(first, &mut crashes);
                        continue;
                    }
                }
            }
        }
        let timeout = match worker {
            Some(_) => None,
            None => Some(resume.saturating_duration_since(Instant::now())),
        };
        let asked = asks.wait(worker.as_ref().map(|worker| &worker.child), timeout);
        // A stop outranks a restart: whoever asked for it wants the
        // programs ended, whatever else was asked.
        let now = match (asked.leave, asked.restart) {
            (true, _) if wish != Some(STOP) => Some(STOP),
            (false, true) if wish.is_none() => Some(RESTART),
            _ => None,
        };
        if let Some(byte) = now {
            tracing::info!(wish = %char::from(byte), "asked to leave; telling the worker");
            wish = Some(byte);
            if let Some(worker) = &mut worker {
                worker.tell(byte);
            }
        }
        let Some(running) = &mut worker else { continue };
        let status = match running.child.try_wait() {
            Ok(Some(status)) => status,
            Ok(None) => continue,
            Err(error) => {
                tracing::error!("the worker could not be waited for: {error}");
                break;
            }
        };
        let lived = running.started.elapsed();
        worker = None;
        match status.code() {
            Some(0) => break,
            Some(PERMANENT) => {
                tracing::error!("the worker cannot run here; leaving");
                break;
            }
            // Died before it carried the wish out: the next one carries it,
            // at once — a stop must not wait out a pause. Not for ever:
            // a worker that dies of the wish itself would be started in a
            // loop.
            _ if wish.is_some() => {
                failed += 1;
                tracing::warn!(%status, failed, "worker died before it was done; starting another");
                if failed >= FAILED_STARTS {
                    break;
                }
            }
            _ => {
                if lived >= STEADY {
                    crashes = 0;
                }
                let pause = pause(first, &mut crashes);
                tracing::warn!(%status, crashes, "worker died; starting another in {pause:?}");
                resume = Instant::now() + pause;
            }
        }
    }
    lock.clear();
    tracing::info!("leaving");
    std::process::exit(0)
}

/// The next pause, counted.
fn pause(first: Duration, crashes: &mut usize) -> Duration {
    let pause = first * BACKOFF[(*crashes).min(BACKOFF.len() - 1)];
    *crashes += 1;
    pause
}

/// The lock, tried for a moment (`LOCK_WAIT`).
fn take_lock(dirs: &Dirs, build: &str) -> io::Result<Option<lifecycle::DaemonLock>> {
    let deadline = Instant::now() + LOCK_WAIT;
    loop {
        match lifecycle::try_lock(dirs, build)? {
            Some(lock) => return Ok(Some(lock)),
            None if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            None => return Ok(None),
        }
    }
}

/// The worker of the moment, and the master's end of its standard input.
struct Worker {
    child: Child,
    stdin: Option<ChildStdin>,
    started: Instant,
}

impl Worker {
    fn start(exe: &Path, dirs: &Dirs, build: &str) -> io::Result<Self> {
        let mut command = own_command(exe);
        command.arg(WORKER).args([BUILD_FLAG, build]).args(dirs.as_args()).stdin(Stdio::piped());
        let mut child = command.spawn()?;
        tracing::info!(worker = child.id(), "worker started");
        let stdin = child.stdin.take();
        Ok(Self { child, stdin, started: Instant::now() })
    }

    /// A worker that is gone cannot read it: its end is found by the wait,
    /// and the wish goes to the next one.
    fn tell(&mut self, byte: u8) {
        if let Some(stdin) = &mut self.stdin
            && let Err(error) = stdin.write_all(&[byte])
        {
            tracing::debug!("the worker was not told: {error}");
        }
    }
}

/// This program, to start again as the worker or, from the worker, as the
/// next daemon. On Linux the kernel's own name for it, which still starts
/// after the file was replaced or removed by an update.
pub(crate) fn own_exe() -> io::Result<PathBuf> {
    if cfg!(target_os = "linux") {
        return Ok(PathBuf::from("/proc/self/exe"));
    }
    std::env::current_exe()
}

/// `exe` named as the program it is, not as `/proc/self/exe`, in `ps` and
/// to whoever looks for it by name. Its output goes where this process's
/// does — the daemon's log.
pub(crate) fn own_command(exe: &Path) -> Command {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut command = Command::new(exe);
    #[cfg(unix)]
    if let Ok(path) = std::env::current_exe() {
        std::os::unix::process::CommandExt::arg0(&mut command, path);
    }
    command
}
