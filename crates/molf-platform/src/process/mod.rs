//! Other processes: whether one is there, asking it to leave, ending it and
//! what it started, watching it exit, and the daemon's own start apart from
//! whoever started it.
//!
//! One vocabulary for both systems, so the code above says what it wants of
//! a process and never which call gets it. Unix has signals, process groups
//! and `fork`; Windows has handles, named events, jobs and creation flags.
//! Where the two differ in what they can promise, the difference is said
//! here, at the function, rather than at every caller.

use std::{
    io,
    path::Path,
    process::{Child, Command, ExitStatus},
};

#[cfg(unix)]
mod unix;
mod watch;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
use unix as imp;
pub use watch::{Watch, watch};
#[cfg(windows)]
use windows as imp;
#[cfg(windows)]
pub use windows::spawn_detached;

/// Whether process `pid` exists, ours to signal or not. `0` and a number no
/// process can have are not alive.
pub fn alive(pid: u32) -> bool {
    imp::alive(pid)
}

/// Ends `pid` at once: `SIGKILL`, `TerminateProcess`. The last resort.
pub fn kill(pid: u32) -> io::Result<()> {
    imp::kill(pid)
}

/// Asks `pid`, a molf process in `role` ("daemon", "tray"), to leave the way
/// it leaves on its own: `SIGTERM` on Unix, its leave event on Windows
/// (`on_leave`). One that cannot be asked — on Windows a process killed
/// half-way through its start, before it made its event — is ended outright.
pub fn leave(role: &str, pid: u32) -> io::Result<()> {
    imp::leave(role, pid)
}

/// Calls `asked` on a thread of its own when somebody asks this process to
/// leave (`leave`). On Unix it is the process's one `SIGTERM` handler, and
/// `role` is not needed; on Windows the event is named by `role` and this
/// process's pid — whoever knows the pid can ask, whatever its build (D242).
pub fn on_leave(role: &str, asked: impl FnOnce() + Send + 'static) -> io::Result<()> {
    imp::on_leave(role, asked)
}

/// Asks `pid`, a daemon of a build with holders, to leave and keep its
/// sessions for the next one (docs/plan/holders.md): `SIGUSR1` on Unix, its
/// restart event on Windows. A signal and not a call: it means the same to
/// every build, whichever protocol it speaks.
pub fn restart(role: &str, pid: u32) -> io::Result<()> {
    imp::restart(role, pid)
}

/// Calls `asked` on a thread of its own when somebody asks this process to
/// restart (`restart`).
pub fn on_restart(role: &str, asked: impl FnOnce() + Send + 'static) -> io::Result<()> {
    imp::on_restart(role, asked)
}

/// The soft limit on open files up to the hard one: launchd gives 256 on
/// macOS, and a daemon holds two per session — the socket to its holder and
/// the pty's master (herdr ran out at about forty panes). Nothing to raise
/// on Windows.
pub fn raise_file_limit() {
    imp::raise_file_limit()
}

/// Calls `closed` on a thread of its own once this process's standard input
/// hangs up — the word that whoever started it over a pipe is gone, for a
/// process with no terminal to send it `SIGHUP`. Watched for the hang-up
/// alone, never read: what comes in stays for its reader. On Windows only a
/// pipe can say so, peeked twice a second.
pub fn on_input_closed(closed: impl FnOnce() + Send + 'static) {
    imp::on_input_closed(closed)
}

/// Blocks until `child` exits, leaving it unreaped: until `Child::wait`, its
/// pid still names it and no other process, so a signal sent meanwhile
/// cannot reach a stranger. On Windows the `Child`'s handle is what keeps
/// the number its own.
pub fn wait_without_reaping(child: &Child) {
    imp::wait_without_reaping(child)
}

/// `command` starts without a console of its own. On Windows a console
/// program started by one that has none — the window, the daemon — gets a
/// new one, which Windows Terminal shows and brings to the front. Nothing to
/// do on Unix.
pub fn no_console(command: &mut Command) {
    imp::no_console(command)
}

/// The status of a process that ended in failure without saying how: one
/// that was no longer ours to wait for.
pub fn failure() -> ExitStatus {
    imp::failure()
}

/// A child and everything it starts, ended together: a process group on
/// Unix (prepared before the start), a job on Windows (assigned right after
/// it — what the child starts in those microseconds escapes). Dropping a
/// group ends nothing on Unix and everything on Windows, where a job's last
/// handle takes it down: call `kill` to mean it on both.
pub struct Group(imp::Group);

impl Group {
    /// Before the start: the child leads a group of its own.
    pub fn prepare(command: &mut Command) {
        imp::Group::prepare(command)
    }

    /// Before the start, on Unix: the child leads a session of its own as
    /// well as a group — no terminal to take, for an interactive shell
    /// started without one.
    #[cfg(unix)]
    pub fn prepare_session(command: &mut Command) {
        imp::Group::prepare_session(command)
    }

    /// Right after the start. `None` when the system would not give one;
    /// then `kill` ends the child alone.
    pub fn of(child: &Child) -> Self {
        Self(imp::Group::of(child))
    }

    /// Ends every process in the group. The child must not be reaped yet:
    /// on Unix its pid is the group's name.
    pub fn kill(&self) {
        self.0.kill()
    }
}

/// Starts the daemon `program` with `args` so that it outlives its starter.
/// On Unix the daemon detaches itself (`daemonise`) and this waits for the
/// half that returns at once; on Windows, which has no `fork`, it is started
/// apart from the outset — no console, out of the starter's job, no handle
/// of the starter's.
pub fn spawn_daemon(program: &Path, args: &[String]) -> io::Result<()> {
    imp::spawn_daemon(program, args)
}

/// The daemon's side of `spawn_daemon`: detaches from whoever started it and
/// makes `log` its standard output and error. On Unix a `fork` and a new
/// session, so it does not die with the terminal that launched the app, and
/// nothing inherited stays open. Only before any thread exists.
pub fn daemonise(log: &Path) -> io::Result<()> {
    if let Some(parent) = log.parent() {
        std::fs::create_dir_all(parent)?;
    }
    imp::daemonise(log)
}

/// This process becomes `command`: its exit code and its terminal are the
/// command's. `exec` on Unix; Windows has none, so the command is waited for
/// and its code is this process's. Returns only the error of a command that
/// could not be started.
pub fn exec(command: &mut Command) -> io::Error {
    imp::exec(command)
}

/// A harmless process that lives for `seconds`, for tests across the
/// workspace: `sleep` on Unix, `ping` of the loopback on Windows, which has
/// no `sleep` a program can start.
#[doc(hidden)]
pub fn sleeper(seconds: u32) -> Command {
    imp::sleeper(seconds)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn within(what: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !what() {
            if Instant::now() > deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        true
    }

    #[test]
    fn a_child_is_alive_until_killed() {
        let mut child = sleeper(30).spawn().unwrap();
        let pid = child.id();
        assert!(alive(pid));
        kill(pid).unwrap();
        child.wait().unwrap();
        assert!(within(|| !alive(pid)));
        assert!(!alive(0));
        #[cfg(unix)]
        assert!(!alive(u32::MAX), "a negative group is no process");
    }

    #[test]
    fn waiting_without_reaping_keeps_the_pid() {
        let mut child = sleeper(30).spawn().unwrap();
        kill(child.id()).unwrap();
        wait_without_reaping(&child);
        // Exited, and still ours to reap.
        assert!(child.try_wait().unwrap().is_some());
    }

    #[test]
    fn a_group_ends_with_its_leader() {
        let mut command = sleeper(30);
        Group::prepare(&mut command);
        let mut child = command.spawn().unwrap();
        let group = Group::of(&child);
        group.kill();
        child.wait().unwrap();
    }
}
