//! Exit observation independent of PTY traffic. A pidfd stays attached to the
//! opened process even if its numeric PID is later reused (Linux 5.3+).
use molf_platform::wake::Waker;
use std::sync::Arc;

pub struct Watch {
    cancel: Arc<Waker>,
}

impl std::fmt::Debug for Watch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessWatch").finish_non_exhaustive()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.cancel.wake();
    }
}

#[cfg(target_os = "linux")]
pub fn watch(pid: u32, exited: impl FnOnce() + Send + 'static) -> std::io::Result<Arc<Watch>> {
    use molf_platform::wake::{self, Ready};
    use std::{
        fs::File,
        os::fd::{AsRawFd, FromRawFd},
    };
    let pid = libc::pid_t::try_from(pid)
        .ok()
        .filter(|pid| *pid > 0)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid agent PID"))?;
    // The kernel supplies CLOEXEC atomically. No /proc descriptor can replace
    // this: those descriptors do not become readable when a process exits.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0u32) };
    let process = if fd >= 0 {
        Some(unsafe { File::from_raw_fd(fd as _) })
    } else {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ESRCH) {
            return Err(error);
        }
        None
    };
    let (cancel, mut reader) = wake::pair()?;
    let cancel = Arc::new(cancel);
    let worker_cancel = cancel.clone();
    std::thread::Builder::new().name("molf-agent-exit".into()).stack_size(128 * 1024).spawn(move || {
        if let Some(process) = process {
            loop {
                match reader.wait(process.as_raw_fd(), &worker_cancel, None) {
                    Ok(Ready::Socket) => break,
                    Ok(Ready::Woken) | Err(_) => return,
                    Ok(Ready::Timeout) => continue,
                }
            }
        }
        exited();
    })?;
    Ok(Arc::new(Watch { cancel }))
}

#[cfg(not(target_os = "linux"))]
pub fn watch(_pid: u32, _exited: impl FnOnce() + Send + 'static) -> std::io::Result<Arc<Watch>> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "native agent exit observation is unavailable"))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::{process::Command, sync::mpsc, time::Duration};

    #[test]
    fn cancellation_releases_the_worker_without_reporting_exit() {
        let (sent, received) = mpsc::channel();
        let watch = watch(std::process::id(), move || {
            let _ = sent.send(());
        })
        .unwrap();
        drop(watch);
        // Disconnection proves the worker released the callback, not merely
        // that it has not yet reported a false exit.
        assert_eq!(received.recv_timeout(Duration::from_secs(5)), Err(mpsc::RecvTimeoutError::Disconnected));
    }

    #[test]
    fn exit_is_observed_before_the_parent_reaps_the_child() {
        let mut child = Command::new("sleep").arg("60").spawn().unwrap();
        let (sent, received) = mpsc::channel();
        let _watch = watch(child.id(), move || {
            let _ = sent.send(());
        })
        .unwrap();
        child.kill().unwrap();
        let result = received.recv_timeout(Duration::from_secs(5));
        child.wait().unwrap();
        assert_eq!(result, Ok(()));
    }
}
