//! Processes the tasks start, and the promise that none of them outlives us.
//!
//! Three things make that promise hold:
//!
//! - every child leads **its own process group**, so killing it takes its
//!   descendants along (`cargo test` → the test binary → the application);
//! - every group and every temporary root is also written into a process-wide
//!   ledger, because `Drop` does not run when a signal ends the process. A
//!   watcher thread turns SIGINT/SIGTERM/SIGHUP into the same teardown;
//! - the daemon leaves its parent's group on purpose (`setsid`), so it is found
//!   the other way round: by the temporary root in its command line.

use std::{
    io::{BufRead, BufReader},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};

/// How often a wait looks again. Short next to anything a window does, long
/// next to the cost of a `try_wait`.
const POLL: Duration = Duration::from_millis(25);

struct Ledger {
    groups: Vec<i32>,
    roots: Vec<(PathBuf, bool)>,
}

static LEDGER: Mutex<Ledger> = Mutex::new(Ledger { groups: Vec::new(), roots: Vec::new() });
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// A panic elsewhere must not cost us the teardown.
fn ledger() -> MutexGuard<'static, Ledger> {
    LEDGER.lock().unwrap_or_else(PoisonError::into_inner)
}

extern "C" fn on_signal(_: libc::c_int) {
    // The only thing a handler may safely do. The work happens on a thread.
    INTERRUPTED.store(true, Ordering::SeqCst);
}

/// Ctrl-C reaches us but not the children (they are in groups of their own),
/// and it ends us before any `Drop`. So the signal only raises a flag, and a
/// thread that watches the flag does what `Drop` would have done.
pub fn watch_signals() {
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: `on_signal` is async-signal-safe — a single atomic store.
        unsafe { libc::signal(signal, on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t) };
    }
    thread::spawn(|| {
        loop {
            if INTERRUPTED.load(Ordering::SeqCst) {
                eprintln!("\nxtask: interrupted — stopping what was started");
                let ledger = ledger();
                for group in &ledger.groups {
                    kill_group(*group);
                }
                for (root, keep) in &ledger.roots {
                    sweep(root);
                    if !keep {
                        let _ = std::fs::remove_dir_all(root);
                    }
                }
                // 128 + SIGINT, what a shell reports for an interrupted command.
                std::process::exit(130);
            }
            thread::sleep(POLL * 2);
        }
    });
}

fn kill_group(group: i32) {
    // SAFETY: plain syscall; a group that is already gone is ESRCH, ignored.
    unsafe { libc::kill(-group, libc::SIGKILL) };
}

/// A child that leads its own process group and takes the group with it.
pub struct Group {
    child: Child,
    label: String,
}

impl Group {
    pub fn spawn(label: &str, command: &mut Command) -> Result<Group> {
        command.process_group(0);
        // The one ending no handler sees is our own SIGKILL (a cancelled CI
        // job). On Linux the kernel can be asked to pass it on. It is tied to
        // the spawning *thread*, which is fine: tasks spawn from `main`.
        #[cfg(target_os = "linux")]
        // SAFETY: `prctl` is async-signal-safe and touches nothing of ours.
        unsafe {
            command.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                Ok(())
            });
        }
        // The ledger is held across the spawn: an interrupt between the two
        // would otherwise leave a process that nobody knows about.
        let mut ledger = ledger();
        let child = command
            .spawn()
            .with_context(|| format!("could not start {label} ({:?})", command.get_program()))?;
        ledger.groups.push(child.id() as i32);
        Ok(Group { child, label: label.to_string() })
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn stdout(&mut self) -> Option<std::process::ChildStdout> {
        self.child.stdout.take()
    }

    /// `None` while it runs.
    pub fn exited(&mut self) -> Option<ExitStatus> {
        self.child.try_wait().ok().flatten()
    }

    pub fn wait_exit(&mut self, within: Duration) -> Option<ExitStatus> {
        let deadline = Instant::now() + within;
        loop {
            if let Some(status) = self.exited() {
                return Some(status);
            }
            if Instant::now() >= deadline {
                return None;
            }
            thread::sleep(POLL);
        }
    }

    /// No deadline: for the one child a task exists to wait for (a build, the
    /// test run). An interrupt still ends it, through the watcher.
    pub fn wait(&mut self) -> Result<ExitStatus> {
        self.child.wait().with_context(|| format!("could not wait for {}", self.label))
    }

    /// `kill -9` of the whole group, reaped. What is left of it afterwards is
    /// only what deliberately left the group.
    pub fn kill(&mut self) {
        kill_group(self.child.id() as i32);
        let _ = self.child.wait();
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.kill();
        let group = self.child.id() as i32;
        ledger().groups.retain(|known| *known != group);
    }
}

/// What a bounded command left behind. `status` is `None` when it had to be
/// killed at the deadline.
pub struct Finished {
    pub status: Option<ExitStatus>,
    pub stdout: String,
    pub stderr: String,
}

impl Finished {
    pub fn success(&self) -> bool {
        self.status.is_some_and(|status| status.success())
    }

    pub fn code(&self) -> Option<i32> {
        self.status.and_then(|status| status.code())
    }
}

/// Runs a helper to the end, but never past `within`: `xdotool` against a
/// display that died, or a CLI against a wedged daemon, would otherwise hang
/// the whole scenario without a word.
///
/// The output goes through files, not pipes. A pipe is read until its last
/// holder closes it, and a helper may start something that outlives it (the
/// CLI starts the daemon): the deadline would then hold for the process and
/// not for us.
pub fn run(label: &str, command: &mut Command, within: Duration) -> Result<Finished> {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
    let capture = |stream: &str| -> Result<(PathBuf, std::fs::File)> {
        let path = std::env::temp_dir().join(format!("xtask-{}-{serial}.{stream}", std::process::id()));
        let file = std::fs::File::create(&path).with_context(|| format!("could not create {}", path.display()))?;
        Ok((path, file))
    };
    let (stdout_path, stdout) = capture("out")?;
    let (stderr_path, stderr) = capture("err")?;
    command.stdin(Stdio::null()).stdout(stdout).stderr(stderr);

    let spawned = Group::spawn(label, command);
    let status = spawned.map(|mut group| {
        let status = group.wait_exit(within);
        if status.is_none() {
            group.kill();
        }
        status
    });
    let read = |path: &Path| {
        let text = std::fs::read(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
        let _ = std::fs::remove_file(path);
        text.unwrap_or_default()
    };
    let (stdout, stderr) = (read(&stdout_path), read(&stderr_path));
    Ok(Finished { status: status?, stdout, stderr })
}

/// The first line a server prints once it is ready (`Xvfb -displayfd`,
/// `dbus-daemon --print-address`). This is what replaces `sleep 1` after a
/// start: the line is written when the socket is already listening.
pub fn first_line(group: &mut Group, within: Duration) -> Result<String> {
    let stdout = group.stdout().ok_or_else(|| anyhow!("{}: stdout is not piped", group.label()))?;
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(stdout).read_line(&mut line);
        let _ = sender.send(line);
    });
    let line = receiver
        .recv_timeout(within)
        .map_err(|_| anyhow!("{} printed nothing within {within:?}", group.label()))?;
    let line = line.trim().to_string();
    if line.is_empty() {
        bail!("{} exited before it was ready", group.label());
    }
    Ok(line)
}

/// A private directory under `/tmp`, swept and removed at the end.
///
/// `/tmp` and not the platform's temporary directory: the runtime directory
/// lives in here, and a unix socket path is capped near 108 bytes (A9).
pub struct Root {
    path: PathBuf,
    keep: bool,
}

impl Root {
    pub fn create(prefix: &str, keep: bool) -> Result<Root> {
        let path = PathBuf::from(format!("/tmp/{prefix}-{}", std::process::id()));
        // A pid comes round again. Whatever an earlier run with this pid left
        // behind — a daemon above all — must not be what this run talks to.
        if path.exists() {
            sweep(&path);
            std::fs::remove_dir_all(&path).with_context(|| format!("could not clear {}", path.display()))?;
        }
        std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
            .create(&path)
            .with_context(|| format!("could not create {}", path.display()))?;
        ledger().roots.push((path.clone(), keep));
        Ok(Root { path, keep })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn kept(&self) -> bool {
        self.keep
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        for (pid, command) in sweep(&self.path) {
            eprintln!("xtask: killed a leftover process {pid} ({command})");
        }
        if !self.keep {
            let _ = std::fs::remove_dir_all(&self.path);
        }
        ledger().roots.retain(|(known, _)| known != &self.path);
    }
}

/// Every process whose command line satisfies `wanted`, with that command
/// line. Linux only (`/proc`), like everything that calls it.
pub fn processes(wanted: impl Fn(&[String]) -> bool) -> Vec<(u32, Vec<String>)> {
    let own = std::process::id();
    let Ok(entries) = std::fs::read_dir("/proc") else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| *pid != own)
        .filter_map(|pid| {
            let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
            let args: Vec<String> = raw
                .split(|byte| *byte == 0)
                .filter(|arg| !arg.is_empty())
                .map(|arg| String::from_utf8_lossy(arg).into_owned())
                .collect();
            wanted(&args).then_some((pid, args))
        })
        .collect()
}

/// Whether an argument names `root` or something inside it, in either spelling
/// of a flag (`--state-dir DIR`, `--state-dir=DIR`).
pub fn mentions(arg: &str, root: &Path) -> bool {
    let root = root.to_string_lossy();
    let value = arg.split_once('=').map_or(arg, |(_, value)| value);
    value == root || value.strip_prefix(root.as_ref()).is_some_and(|rest| rest.starts_with('/'))
}

/// Kills whatever still runs out of `root`. The daemon detaches from the
/// window that started it, so no process group reaches it; its directories in
/// its command line do.
pub fn sweep(root: &Path) -> Vec<(u32, String)> {
    processes(|args| args.iter().any(|arg| mentions(arg, root)))
        .into_iter()
        .map(|(pid, args)| {
            // SAFETY: plain syscall on a pid we have just read from /proc.
            unsafe { libc::kill(pid as i32, libc::SIGKILL) };
            (pid, args.join(" "))
        })
        .collect()
}

/// `kill -9` of one process that is not our child (the daemon).
pub fn kill_pid(pid: u32) {
    // SAFETY: plain syscall.
    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
}

pub fn pid_alive(pid: u32) -> bool {
    // A zombie still has a /proc entry, and a killed daemon is a zombie until
    // init reaps it: read the state, not the existence.
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat.rsplit_once(") ").is_some_and(|(_, rest)| !rest.starts_with('Z')),
        Err(_) => false,
    }
}

/// The first directory of `PATH` that has `program`, for a preflight that
/// says "run inside `nix develop`" instead of failing in the middle.
pub fn on_path(program: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_root_is_not_confused_with_its_longer_namesake() {
        let root = Path::new("/tmp/molf-x-12");
        assert!(mentions("/tmp/molf-x-12", root));
        assert!(mentions("/tmp/molf-x-12/runtime", root));
        assert!(mentions("--runtime-dir=/tmp/molf-x-12/runtime", root));
        assert!(!mentions("/tmp/molf-x-123/runtime", root));
        assert!(!mentions("--daemon", root));
    }

    #[test]
    fn a_bounded_command_is_killed_at_its_deadline() {
        let started = Instant::now();
        let finished = run("sleep", Command::new("sleep").arg("30"), Duration::from_millis(200)).unwrap();
        assert!(finished.status.is_none());
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_bounded_command_hands_back_its_output() {
        let finished = run("echo", Command::new("sh").args(["-c", "echo out; echo err >&2"]), Duration::from_secs(5))
            .unwrap();
        assert!(finished.success());
        assert_eq!(finished.stdout.trim(), "out");
        assert_eq!(finished.stderr.trim(), "err");
    }
}
