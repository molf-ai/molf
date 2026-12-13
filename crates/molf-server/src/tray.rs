//! The tray icon's process: the daemon starts it and it leaves
//! when the daemon's socket closes, so an icon on screen always means a daemon
//! that runs.
//!
//! How to start it — which executable, which arguments — is the caller's: this
//! crate knows no binary, the same as the client knows none. The helper
//! is a separate process rather than a thread here so that the daemon loads
//! neither D-Bus nor AppKit.
//!
//! Told to leave while the daemon stays (`tray: false`), it is told the way
//! a worker hears its master is gone: its standard input closes. No
//! signal, no event, no pid — nothing that could reach another process.

use std::{
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

/// The helper's command line, environment and all; its standard input is
/// this crate's.
pub type StartTray = Box<dyn Fn() -> Command + Send + Sync>;

pub struct Tray {
    start: Option<StartTray>,
    /// The helper running now: closing its input is how it is told to leave.
    running: Mutex<Option<Running>>,
    /// Which start a helper is: one that ended is forgotten only if it is
    /// still the one running.
    starts: AtomicU64,
}

struct Running {
    start: u64,
    /// For the log; nothing is sent to it.
    pid: u32,
    _input: ChildStdin,
}

impl Tray {
    /// `None` runs no tray at all: tests, and platforms without one yet.
    pub fn new(start: Option<StartTray>) -> Arc<Self> {
        Arc::new(Self { start, running: Mutex::new(None), starts: AtomicU64::new(0) })
    }

    /// Brings the helper in line with `tray` in daemon.json. Called on every
    /// change of the file: a helper that died on its own is not restarted by
    /// the daemon, but the next save of the file does start it again.
    pub fn want(self: &Arc<Self>, on: bool) {
        let Some(start) = &self.start else { return };
        let mut running = self.running.lock().unwrap();
        match (on, running.is_some()) {
            (true, false) => match Self::spawn(start().stdin(Stdio::piped())) {
                Ok(mut child) => {
                    let input = child.stdin.take().expect("a piped input is the parent's to take");
                    let start = self.starts.fetch_add(1, Ordering::Relaxed);
                    *running = Some(Running { start, pid: child.id(), _input: input });
                    let tray = self.clone();
                    let spawned =
                        std::thread::Builder::new().name("tray".into()).spawn(move || tray.reap(child, start));
                    if let Err(error) = spawned {
                        tracing::warn!("tray not watched: {error}");
                    }
                }
                Err(error) => tracing::warn!("tray not started: {error}"),
            },
            // Its input closes as it is dropped.
            (false, true) => {
                if let Some(told) = running.take() {
                    tracing::debug!(tray = told.pid, "tray told to leave");
                }
            }
            _ => {}
        }
    }

    /// Starts the helper's process. Not while a session's holder is being
    /// started (`molf_session::spawn_guard`): on Windows the helper would
    /// inherit the pipe that holder answers on and, living as long as the
    /// daemon, keep it open — the session waited for its holder's line for
    /// ever. Held for the start alone.
    fn spawn(command: &mut Command) -> std::io::Result<Child> {
        let _no_holder_starts = molf_session::spawn_guard();
        command.spawn()
    }

    /// Waits for the helper and forgets it if it is still the one running:
    /// one that left on its own is said, one that was told is not.
    fn reap(&self, mut child: Child, start: u64) {
        let status = child.wait();
        let told = {
            let mut running = self.running.lock().unwrap();
            let ours = running.as_ref().is_some_and(|running| running.start == start);
            if ours {
                *running = None;
            }
            !ours
        };
        if !told {
            match status {
                Ok(status) if status.success() => {}
                Ok(status) => tracing::warn!("tray left: {status}"),
                Err(error) => tracing::warn!("tray not reaped: {error}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use molf_platform::process;

    use super::*;

    /// A helper that leaves as the tray does, when its input closes:
    /// `cat` on Unix, `sort` on Windows — both read to the end first.
    fn reader() -> StartTray {
        Box::new(|| {
            let mut command = Command::new(if cfg!(windows) { "sort" } else { "cat" });
            command.stdout(Stdio::null());
            command
        })
    }

    fn pid(tray: &Tray) -> Option<u32> {
        tray.running.lock().unwrap().as_ref().map(|running| running.pid)
    }

    fn wait_until(what: impl Fn() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !what() {
            assert!(std::time::Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn on_starts_once_and_off_stops() {
        let tray = Tray::new(Some(reader()));
        tray.want(true);
        let first = pid(&tray).expect("started");
        tray.want(true);
        assert_eq!(pid(&tray), Some(first), "a second `on` starts nothing");
        tray.want(false);
        assert_eq!(pid(&tray), None);
        // Told by its input closing, and reaped by its thread.
        wait_until(|| !process::alive(first));
    }

    #[test]
    fn a_helper_that_died_is_forgotten_and_the_next_on_starts_another() {
        let tray = Tray::new(Some(reader()));
        tray.want(true);
        let first = pid(&tray).unwrap();
        process::kill(first).unwrap();
        wait_until(|| pid(&tray).is_none());
        tray.want(true);
        assert!(pid(&tray).is_some_and(|second| second != first));
        tray.want(false);
    }

    #[test]
    fn without_a_way_to_start_nothing_runs() {
        let tray = Tray::new(None);
        tray.want(true);
        assert_eq!(pid(&tray), None);
    }
}
