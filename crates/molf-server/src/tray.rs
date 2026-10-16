//! The tray icon's process (TR1, TR2): the daemon starts it and it leaves
//! when the daemon's socket closes, so an icon on screen always means a daemon
//! that runs.
//!
//! How to start it — which executable, which arguments — is the caller's: this
//! crate knows no binary, the same as the client knows none (DM1). The helper
//! is a separate process rather than a thread here so that the daemon loads
//! neither D-Bus nor AppKit (A2).

use std::{
    io,
    process::Child,
    sync::{Arc, Mutex},
};

pub type StartTray = Box<dyn Fn() -> io::Result<Child> + Send + Sync>;

pub struct Tray {
    start: Option<StartTray>,
    /// The helper's pid while it has not been reaped. Cleared under this lock
    /// before the pid is released, so a signal sent under it never reaches a
    /// process that merely inherited the number.
    running: Mutex<Option<u32>>,
}

impl Tray {
    /// `None` runs no tray at all: tests, and platforms without one yet.
    pub fn new(start: Option<StartTray>) -> Arc<Self> {
        Arc::new(Self { start, running: Mutex::new(None) })
    }

    /// Brings the helper in line with `tray` in daemon.json. Called on every
    /// change of the file: a helper that died on its own is not restarted by
    /// the daemon (TR2), but the next save of the file does start it again.
    pub fn want(self: &Arc<Self>, on: bool) {
        let Some(start) = &self.start else { return };
        let mut running = self.running.lock().unwrap();
        match (on, *running) {
            (true, None) => match start() {
                Ok(child) => {
                    let pid = child.id();
                    *running = Some(pid);
                    let tray = self.clone();
                    let spawned = std::thread::Builder::new().name("tray".into()).spawn(move || tray.reap(child));
                    if let Err(error) = spawned {
                        tracing::warn!("tray not watched: {error}");
                    }
                }
                Err(error) => tracing::warn!("tray not started: {error}"),
            },
            (false, Some(pid)) => {
                *running = None;
                leave(pid);
            }
            _ => {}
        }
    }

    /// Waits for the helper without reaping it, forgets its pid, and only then
    /// reaps: between the two the pid still names our zombie, so `want` can
    /// never signal a stranger. On Windows the `Child`'s handle is what
    /// keeps the number its own.
    fn reap(&self, mut child: Child) {
        let pid = child.id();
        wait_without_reaping(&child);
        let expected = {
            let mut running = self.running.lock().unwrap();
            let ours = *running == Some(pid);
            if ours {
                *running = None;
            }
            !ours
        };
        let status = child.wait();
        if !expected {
            match status {
                Ok(status) if status.success() => {}
                Ok(status) => tracing::warn!("tray left: {status}"),
                Err(error) => tracing::warn!("tray not reaped: {error}"),
            }
        }
    }
}

/// SIGTERM: the helper takes its icon away and leaves.
#[cfg(unix)]
fn leave(pid: u32) {
    // SAFETY: the pid is ours and not yet reaped (see `running`).
    unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
}

/// Its leave event on Windows; without one, ended outright — its icon then
/// stays until the pointer passes over it.
#[cfg(windows)]
fn leave(pid: u32) {
    match molf_platform::windows::LeaveEvent::set("tray", pid) {
        Ok(true) => {}
        _ => {
            let _ = molf_platform::windows::terminate(pid);
        }
    }
}

#[cfg(unix)]
fn wait_without_reaping(child: &Child) {
    let pid = child.id();
    loop {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: a plain syscall on our own child.
        let rc = unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT) };
        if rc == 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            break;
        }
    }
}

#[cfg(windows)]
fn wait_without_reaping(child: &Child) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};
    // SAFETY: the child's own handle, open while `child` lives.
    unsafe { WaitForSingleObject(child.as_raw_handle(), INFINITE) };
}

#[cfg(test)]
mod tests {
    use std::{process::Command, time::Duration};

    use super::*;

    fn sleeper() -> StartTray {
        #[cfg(unix)]
        return Box::new(|| Command::new("sleep").arg("30").spawn());
        #[cfg(windows)]
        Box::new(|| Command::new("ping").args(["-n", "30", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn())
    }

    fn alive(pid: u32) -> bool {
        #[cfg(unix)]
        return unsafe { libc::kill(pid as libc::pid_t, 0) } == 0;
        #[cfg(windows)]
        molf_platform::windows::process_alive(pid)
    }

    fn kill(pid: u32) {
        #[cfg(unix)]
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGKILL)
        };
        #[cfg(windows)]
        molf_platform::windows::terminate(pid).unwrap();
    }

    fn pid(tray: &Tray) -> Option<u32> {
        *tray.running.lock().unwrap()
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
        let tray = Tray::new(Some(sleeper()));
        tray.want(true);
        let first = pid(&tray).expect("started");
        tray.want(true);
        assert_eq!(pid(&tray), Some(first), "a second `on` starts nothing");
        tray.want(false);
        assert_eq!(pid(&tray), None);
        // Reaped by its thread: no zombie keeps the number.
        wait_until(|| !alive(first));
    }

    #[test]
    fn a_helper_that_died_is_forgotten_and_the_next_on_starts_another() {
        let tray = Tray::new(Some(sleeper()));
        tray.want(true);
        let first = pid(&tray).unwrap();
        kill(first);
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
