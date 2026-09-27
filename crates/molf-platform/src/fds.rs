//! Descriptors above stderr that nobody meant to hand on.
//!
//! A library may open a descriptor without `CLOEXEC` — the window's GPU
//! driver does so with `/dev/dri/renderD*` — and then every process started
//! after it inherits one: the daemon, and under it every shell and agent.
//! Both functions here are async-signal-safe, so they may run between a
//! `fork` and its `exec` (`Command::pre_exec`).
//!
//! `close_range` is one call on Linux 5.9+ (`CLOSE_RANGE_CLOEXEC` from
//! 5.11), and it is what node-pty does before starting a shell. Elsewhere,
//! and on an older kernel, every number up to the descriptor limit is
//! tried: slower, but it needs neither a directory read nor memory, which a
//! child of a threaded process may not take.

/// Closes every descriptor above stderr. For a process that is becoming
/// something else — the daemon after `setsid` — and has nothing of its own
/// open yet.
pub fn close_above_stderr() {
    #[cfg(target_os = "linux")]
    if close_range(0) {
        return;
    }
    for fd in 3..limit() {
        // SAFETY: closing a number that is not open fails with EBADF.
        unsafe { libc::close(fd) };
    }
}

/// Marks every descriptor above stderr `CLOEXEC`: they are gone once the
/// child `exec`s, and not before. For `pre_exec`, where closing them would
/// also close the pipe `Command` reports a failed `exec` through.
pub fn cloexec_above_stderr() {
    #[cfg(target_os = "linux")]
    if close_range(libc::CLOSE_RANGE_CLOEXEC) {
        return;
    }
    for fd in 3..limit() {
        // SAFETY: fcntl on a number that is not open fails with EBADF.
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags >= 0 && flags & libc::FD_CLOEXEC == 0 {
                libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
            }
        }
    }
}

/// The raw syscall rather than glibc's wrapper: the wrapper is 2.34+, the
/// syscall only asks the kernel.
#[cfg(target_os = "linux")]
fn close_range(flags: libc::c_uint) -> bool {
    // SAFETY: no pointers; an unknown syscall or flag comes back as -1.
    unsafe { libc::syscall(libc::SYS_close_range, 3 as libc::c_uint, libc::c_uint::MAX, flags) == 0 }
}

/// The soft descriptor limit: beyond it nothing can be open. `sysconf`
/// rather than `getdtablesize`, which bionic does not have.
fn limit() -> libc::c_int {
    // SAFETY: no pointers; an unknown name comes back as -1.
    let limit = unsafe { libc::sysconf(libc::_SC_OPEN_MAX) };
    libc::c_int::try_from(limit).unwrap_or(libc::c_int::MAX)
}

#[cfg(test)]
mod tests {
    use std::{ffi::CString, os::unix::process::CommandExt, process::Command};

    /// Opened the way a GPU driver opens its node: plain `open`, where std
    /// would add `CLOEXEC`.
    fn leaked() -> libc::c_int {
        let path = CString::new("/dev/null").unwrap();
        let fd = unsafe { libc::open(path.as_ptr(), libc::O_RDONLY) };
        assert!(fd > 2);
        fd
    }

    fn reaches_child(fd: libc::c_int, pre_exec: Option<fn()>) -> bool {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", &format!("[ -e /dev/fd/{fd} ]")]);
        if let Some(pre_exec) = pre_exec {
            unsafe {
                command.pre_exec(move || {
                    pre_exec();
                    Ok(())
                });
            }
        }
        command.status().unwrap().success()
    }

    #[test]
    fn a_descriptor_marked_in_pre_exec_does_not_reach_the_program() {
        let fd = leaked();
        // Without it the probe itself would be proving nothing.
        assert!(reaches_child(fd, None), "the descriptor was not inherited");
        assert!(!reaches_child(fd, Some(super::cloexec_above_stderr)), "the descriptor reached the program");
        // The parent's copy is untouched: only the child's was marked.
        assert_ne!(unsafe { libc::fcntl(fd, libc::F_GETFD) }, -1);
        unsafe { libc::close(fd) };
    }

    /// In a child of its own, because it closes every descriptor of the
    /// process it runs in.
    #[test]
    fn closing_leaves_nothing_above_stderr() {
        let fd = leaked();
        let status = unsafe {
            Command::new("/bin/sh")
                .args(["-c", &format!("[ ! -e /dev/fd/{fd} ]")])
                .pre_exec(|| {
                    super::close_above_stderr();
                    Ok(())
                })
                .status()
                .unwrap()
        };
        unsafe { libc::close(fd) };
        assert!(status.success(), "the descriptor outlived close_above_stderr");
    }
}
