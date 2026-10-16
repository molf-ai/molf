//! Exit observation independent of PTY traffic. A pidfd stays attached to the
//! opened process even if its numeric PID is later reused (Linux 5.3+); a
//! kqueue `EVFILT_PROC` filter is the same thing on macOS; a process handle
//! is the same thing on Windows.
#[cfg(unix)]
use molf_platform::wake::{self, Waker};
use std::sync::Arc;

pub struct Watch {
    #[cfg(unix)]
    cancel: Arc<Waker>,
    #[cfg(windows)]
    cancel: molf_platform::windows::Handle,
}

impl std::fmt::Debug for Watch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessWatch").finish_non_exhaustive()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        #[cfg(unix)]
        self.cancel.wake();
        // SAFETY: the event this watch made and holds.
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::System::Threading::SetEvent(self.cancel.raw());
        }
    }
}

#[cfg(windows)]
pub fn watch(pid: u32, exited: impl FnOnce() + Send + 'static) -> std::io::Result<Arc<Watch>> {
    use molf_platform::windows::Handle;
    use windows_sys::Win32::{
        Foundation::{DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE, WAIT_OBJECT_0},
        System::Threading::{
            CreateEventW, GetCurrentProcess, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForMultipleObjects,
        },
    };
    if pid == 0 {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid agent PID"));
    }
    // SAFETY: plain calls; each handle is owned right after.
    let process = Handle::checked(unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) }).ok();
    let cancel = Handle::checked(unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) })?;
    // The thread waits on its own copy: the watch's is closed when dropped.
    let mut copy: HANDLE = std::ptr::null_mut();
    // SAFETY: duplicating a handle of ours within this process.
    let duplicated = unsafe {
        DuplicateHandle(GetCurrentProcess(), cancel.raw(), GetCurrentProcess(), &mut copy, 0, 0, DUPLICATE_SAME_ACCESS)
    };
    if duplicated == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let cancelled = Handle(copy);
    std::thread::Builder::new().name("molf-agent-exit".into()).stack_size(128 * 1024).spawn(move || {
        // A pid that cannot be opened is a process already gone.
        if let Some(process) = process {
            let both = [process.raw(), cancelled.raw()];
            // SAFETY: two handles we own, for as long as the wait.
            let woke = unsafe { WaitForMultipleObjects(2, both.as_ptr(), 0, INFINITE) };
            if woke != WAIT_OBJECT_0 {
                return;
            }
        }
        exited();
    })?;
    Ok(Arc::new(Watch { cancel }))
}

#[cfg(target_os = "linux")]
pub fn watch(pid: u32, exited: impl FnOnce() + Send + 'static) -> std::io::Result<Arc<Watch>> {
    use molf_platform::wake::Ready;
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

#[cfg(target_os = "macos")]
pub fn watch(pid: u32, exited: impl FnOnce() + Send + 'static) -> std::io::Result<Arc<Watch>> {
    use std::{
        fs::File,
        os::fd::{AsRawFd, FromRawFd},
    };
    let pid = libc::pid_t::try_from(pid)
        .ok()
        .filter(|pid| *pid > 0)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid agent PID"))?;
    // A kqueue is not inherited by a fork, so no race with the shells the
    // daemon starts. The cancel pipe is registered in the same queue: a
    // kqueue descriptor is not something `poll` is promised to work on.
    let queue = unsafe { libc::kqueue() };
    if queue < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let queue = unsafe { File::from_raw_fd(queue) };
    let (cancel, reader) = wake::pair()?;
    let event = |ident: libc::uintptr_t, filter: i16, flags: u16, fflags: u32| libc::kevent {
        ident,
        filter,
        flags,
        fflags,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    // EV_RECEIPT: the call reports each registration and returns at once.
    // Without it a call given room for events waits for one — which is
    // the agent's exit, hours away, on the hub's thread.
    let flags = libc::EV_ADD | libc::EV_RECEIPT;
    let changes = [
        event(pid as libc::uintptr_t, libc::EVFILT_PROC, flags | libc::EV_ONESHOT, libc::NOTE_EXIT),
        event(reader.raw_fd() as libc::uintptr_t, libc::EVFILT_READ, flags, 0),
    ];
    let mut receipts = [event(0, 0, 0, 0); 2];
    // SAFETY: the arrays are as long as the counts say; no timeout pointer.
    let count =
        unsafe { libc::kevent(queue.as_raw_fd(), changes.as_ptr(), 2, receipts.as_mut_ptr(), 2, std::ptr::null()) };
    if count < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // A receipt is an event with EV_ERROR set and the errno in `data`, zero
    // for success; a process that is already gone (ESRCH) is an exit that
    // happened.
    let mut already_exited = false;
    for receipt in &receipts[..count as usize] {
        if receipt.flags & libc::EV_ERROR == 0 || receipt.data == 0 {
            continue;
        }
        if receipt.filter == libc::EVFILT_PROC && receipt.data == libc::ESRCH as isize {
            already_exited = true;
        } else {
            return Err(std::io::Error::from_raw_os_error(receipt.data as i32));
        }
    }
    let cancel = Arc::new(cancel);
    std::thread::Builder::new().name("molf-agent-exit".into()).stack_size(128 * 1024).spawn(move || {
        let _reader = reader;
        if !already_exited {
            let mut fired = event(0, 0, 0, 0);
            loop {
                // SAFETY: one event's room, no changes, no timeout.
                let count =
                    unsafe { libc::kevent(queue.as_raw_fd(), std::ptr::null(), 0, &mut fired, 1, std::ptr::null()) };
                if count < 0 {
                    if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    return;
                }
                if count == 0 {
                    continue;
                }
                match fired.filter {
                    libc::EVFILT_PROC => break,
                    // Woken: the watch was dropped, nothing to report.
                    _ => return,
                }
            }
        }
        exited();
    })?;
    Ok(Arc::new(Watch { cancel }))
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn watch(_pid: u32, _exited: impl FnOnce() + Send + 'static) -> std::io::Result<Arc<Watch>> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "native agent exit observation is unavailable"))
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos", windows)))]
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
        #[cfg(unix)]
        let mut child = Command::new("sleep").arg("60").spawn().unwrap();
        #[cfg(windows)]
        let mut child = Command::new("ping").args(["-n", "60", "127.0.0.1"]).spawn().unwrap();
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
