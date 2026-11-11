//! Processes a test starts, and the promise that none of them outlives it.
//!
//! Three things keep that promise:
//!
//! - every child leads **its own process group**, so killing it takes its
//!   descendants along;
//! - every child asks the kernel for `SIGKILL` when the thread that started it
//!   ends (`PR_SET_PDEATHSIG`): a test binary killed by Ctrl-C or a CI timeout
//!   runs no `Drop`, and this is the one ending that still reaches the
//!   children. It is tied to the spawning *thread*, which here is the test's
//!   own — the processes of a test live exactly as long as the test;
//! - the daemon leaves every group on purpose (`setsid`, and a fork clears the
//!   death signal), so it is found the other way round: by the test's root
//!   directory in its command line or its environment (`sweep`).

use std::{
    io::{BufRead, BufReader},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use crate::POLL;

/// A child that leads its own process group and takes the group with it.
pub struct Proc {
    child: Child,
    label: String,
}

impl Proc {
    pub fn spawn(label: &str, command: &mut Command) -> Proc {
        command.process_group(0);
        // SAFETY: `prctl` is async-signal-safe and touches no memory of ours.
        unsafe {
            command.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                Ok(())
            });
        }
        let child = command
            .spawn()
            .unwrap_or_else(|err| panic!("could not start {label} ({:?}): {err}", command.get_program()));
        Proc { child, label: label.to_string() }
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Its standard input, when it was piped: what a daemon that reads a
    /// password there is given.
    pub fn take_stdin(&mut self) -> Option<std::process::ChildStdin> {
        self.child.stdin.take()
    }

    pub fn label(&self) -> &str {
        &self.label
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

    /// `kill -9` of the whole group, reaped. What is left afterwards is only
    /// what left the group on purpose.
    pub fn kill(&mut self) {
        // SAFETY: plain syscall; a group that is already gone is ESRCH.
        unsafe { libc::kill(-(self.child.id() as i32), libc::SIGKILL) };
        let _ = self.child.wait();
    }

    /// The first line the process prints once it is ready (`Xvfb -displayfd`,
    /// `dbus-daemon --print-address`): written when the socket already
    /// listens, which is what replaces a `sleep` after the start.
    pub fn first_line(&mut self, within: Duration) -> String {
        let stdout = self.child.stdout.take().unwrap_or_else(|| panic!("{}: stdout is not piped", self.label));
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(stdout).read_line(&mut line);
            let _ = sender.send(line);
        });
        let line = receiver
            .recv_timeout(within)
            .unwrap_or_else(|_| panic!("{} printed nothing within {within:?}", self.label));
        let line = line.trim().to_string();
        assert!(!line.is_empty(), "{} exited before it was ready", self.label);
        line
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        self.kill();
    }
}

/// What a bounded helper left behind; `status` is `None` when it was killed
/// at its deadline.
pub struct Finished {
    pub status: Option<ExitStatus>,
    pub stdout: String,
    pub stderr: String,
}

impl Finished {
    pub fn success(&self) -> bool {
        self.status.is_some_and(|status| status.success())
    }
}

/// Runs a helper to the end, but never past `within`: `xdotool` against a
/// display that died would otherwise hang the test without a word.
///
/// Output goes through files, not pipes: a pipe is read until its last holder
/// closes it, and `xclip -i` leaves a child behind that serves the selection
/// and holds whatever it inherited.
pub fn run(label: &str, command: &mut Command, within: Duration) -> Finished {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
    let capture = |stream: &str| -> (PathBuf, std::fs::File) {
        let path = std::env::temp_dir().join(format!("molf-live-{}-{serial}.{stream}", std::process::id()));
        let file =
            std::fs::File::create(&path).unwrap_or_else(|err| panic!("could not create {}: {err}", path.display()));
        (path, file)
    };
    let (stdout_path, stdout) = capture("out");
    let (stderr_path, stderr) = capture("err");
    command.stdin(Stdio::null()).stdout(stdout).stderr(stderr);
    let mut proc = Proc::spawn(label, command);
    let status = proc.wait_exit(within);
    // A helper that ended on its own is not killed: `xclip -i` forks the half
    // that serves the selection into the same group, and killing the group
    // would take the clipboard with it. That half ends with the display.
    if status.is_some() {
        std::mem::forget(proc);
    }
    let read = |path: &Path| {
        let text = std::fs::read(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
        let _ = std::fs::remove_file(path);
        text.unwrap_or_default()
    };
    Finished { status, stdout: read(&stdout_path), stderr: read(&stderr_path) }
}

/// Whether an argument or an environment entry names `root` or something
/// inside it, in any spelling of a flag (`--state-dir DIR`, `--state-dir=DIR`,
/// `PATH=/root/runtime/bin:…`).
pub fn mentions(text: &str, root: &Path) -> bool {
    let root = root.to_string_lossy();
    let value = text.split_once('=').map_or(text, |(_, value)| value);
    value
        .split(':')
        .any(|part| part == root || part.strip_prefix(root.as_ref()).is_some_and(|rest| rest.starts_with('/')))
}

/// Every live process whose command line or environment satisfies `wanted`.
fn processes(wanted: impl Fn(&[String]) -> bool) -> Vec<u32> {
    let own = std::process::id();
    let Ok(entries) = std::fs::read_dir("/proc") else { return Vec::new() };
    let split = |raw: Vec<u8>| -> Vec<String> {
        raw.split(|byte| *byte == 0)
            .filter(|part| !part.is_empty())
            .map(|part| String::from_utf8_lossy(part).into_owned())
            .collect()
    };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| *pid != own)
        .filter(|pid| {
            let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).map(split).unwrap_or_default();
            let environ = std::fs::read(format!("/proc/{pid}/environ")).map(split).unwrap_or_default();
            wanted(&cmdline) || wanted(&environ)
        })
        .collect()
}

/// Set to the test's root in the environment of every `molf` a test starts,
/// and so inherited by every session's processes.
pub const ROOT_VAR: &str = "MOLF_LIVE_ROOT";

/// Kills whatever still runs out of `root`: the daemon by its directories in
/// its command line, the shells it started by [`ROOT_VAR`] in their
/// environment. Returns how many it found.
pub fn sweep(root: &Path) -> usize {
    let found = processes(|parts| parts.iter().any(|part| mentions(part, root)));
    for pid in &found {
        kill(*pid);
    }
    found.len()
}

/// `molf-server daemon …`, by the program's name and its command.
pub fn is_daemon(args: &[String]) -> bool {
    args.first().is_some_and(|program| program.ends_with("molf-server")) && args.get(1).is_some_and(|a| a == "daemon")
}

/// `molf-server worker …`: the daemon proper, under its master (D308).
pub fn is_worker(args: &[String]) -> bool {
    args.first().is_some_and(|program| program.ends_with("molf-server")) && args.get(1).is_some_and(|a| a == "worker")
}

/// `molf-hold …`: one session's holder.
pub fn is_holder(args: &[String]) -> bool {
    args.first().is_some_and(|program| program.ends_with("molf-hold"))
}

/// The pids whose command line satisfies `wanted`, this process aside.
pub fn with_cmdline(wanted: impl Fn(&[String]) -> bool) -> Vec<u32> {
    let own = std::process::id();
    let Ok(entries) = std::fs::read_dir("/proc") else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| *pid != own && alive(*pid))
        .filter(|pid| {
            let raw = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            let args: Vec<String> = raw
                .split(|b| *b == 0)
                .filter(|a| !a.is_empty())
                .map(|a| String::from_utf8_lossy(a).into_owned())
                .collect();
            !args.is_empty() && wanted(&args)
        })
        .collect()
}

/// Processes started out of `root` (by [`ROOT_VAR`] in their environment)
/// whose command line is exactly `args` — to find the `sleep` a test left
/// running in a session.
pub fn started_in(root: &Path, args: &[&str]) -> Vec<u32> {
    let var = format!("{ROOT_VAR}=");
    processes(|parts| parts.iter().any(|part| part.starts_with(&var) && mentions(part, root)))
        .into_iter()
        .filter(|pid| {
            let raw = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            let own: Vec<String> = raw
                .split(|b| *b == 0)
                .filter(|a| !a.is_empty())
                .map(|a| String::from_utf8_lossy(a).into_owned())
                .collect();
            alive(*pid) && own.iter().map(String::as_str).eq(args.iter().copied())
        })
        .collect()
}

/// `kill -9` of a process that is not our child.
pub fn kill(pid: u32) {
    // SAFETY: plain syscall on a pid read from /proc.
    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
}

/// A zombie still has a /proc entry, and a killed daemon is one until init
/// reaps it: the state is read, not the existence.
pub fn alive(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat.rsplit_once(") ").is_some_and(|(_, rest)| !rest.starts_with('Z')),
        Err(_) => false,
    }
}

/// The session id of a process (`setsid` makes a daemon the leader of one).
pub fn session_of(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // Fields after the command: state, ppid, pgrp, session.
    stat.rsplit_once(") ")?.1.split(' ').nth(3)?.parse().ok()
}

pub fn parent_of(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit_once(") ")?.1.split(' ').nth(1)?.parse().ok()
}

pub fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_root_is_not_confused_with_its_longer_namesake() {
        let root = Path::new("/tmp/molf-live-12-0");
        assert!(mentions("/tmp/molf-live-12-0", root));
        assert!(mentions("/tmp/molf-live-12-0/runtime", root));
        assert!(mentions("--runtime-dir=/tmp/molf-live-12-0/runtime", root));
        assert!(mentions("PATH=/tmp/molf-live-12-0/runtime/bin:/usr/bin", root));
        assert!(!mentions("/tmp/molf-live-12-00/runtime", root));
        assert!(!mentions("--daemon", root));
    }

    #[test]
    fn a_bounded_command_is_killed_at_its_deadline() {
        let started = Instant::now();
        let finished = run("sleep", Command::new("sleep").arg("30"), Duration::from_millis(200));
        assert!(finished.status.is_none());
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_bounded_command_hands_back_its_output() {
        let finished = run("sh", Command::new("sh").args(["-c", "echo out; echo err >&2"]), Duration::from_secs(5));
        assert!(finished.success());
        assert_eq!(finished.stdout.trim(), "out");
        assert_eq!(finished.stderr.trim(), "err");
    }
}
