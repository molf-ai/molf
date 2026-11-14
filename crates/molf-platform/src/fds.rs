//! Descriptors above stderr that nobody meant to hand on.
//!
//! A library may open a descriptor without `CLOEXEC` — the window's GPU
//! driver does so with `/dev/dri/renderD*` — and then every process started
//! after it inherits one: the daemon, the tray, and under the daemon every
//! shell and agent. What is here is async-signal-safe, so it may run
//! between a `fork` and its `exec` (`Command::pre_exec`).
//!
//! `close_range` is one call on Linux 5.9+, and it is what node-pty does
//! before starting a shell. Elsewhere, and on an older kernel, every number
//! up to the descriptor limit is tried: slower, but it needs neither a
//! directory read nor memory, which a child of a threaded process may not
//! take.

/// Closes every descriptor above stderr. For a process that is becoming
/// something else — the daemon after `setsid`, the tray at its start — and
/// has nothing of its own open yet.
pub fn close_above_stderr() {
    #[cfg(target_os = "linux")]
    if close_range() {
        return;
    }
    for fd in 3..limit() {
        // SAFETY: closing a number that is not open fails with EBADF.
        unsafe { libc::close(fd) };
    }
}

/// The raw syscall rather than glibc's wrapper: the wrapper is 2.34+, the
/// syscall only asks the kernel.
#[cfg(target_os = "linux")]
fn close_range() -> bool {
    // SAFETY: no pointers; an unknown syscall or flag comes back as -1.
    unsafe { libc::syscall(libc::SYS_close_range, 3 as libc::c_uint, libc::c_uint::MAX, 0 as libc::c_uint) == 0 }
}

/// The soft descriptor limit: beyond it nothing can be open. `sysconf`
/// rather than `getdtablesize`, which bionic does not have.
#[cfg(not(target_vendor = "apple"))]
fn limit() -> libc::c_int {
    // SAFETY: no pointers; an unknown name comes back as -1.
    let limit = unsafe { libc::sysconf(libc::_SC_OPEN_MAX) };
    libc::c_int::try_from(limit).unwrap_or(libc::c_int::MAX)
}

/// On macOS the soft limit may be unlimited — whatever started us raised it
/// to an unlimited hard one — and `sysconf` then answers
/// `i64::MAX`: two billion `close` calls, minutes of a daemon that never
/// starts. `getdtablesize` is the same limit capped by the kernel's
/// `kern.maxfilesperproc`, past which no descriptor can be open.
#[cfg(target_vendor = "apple")]
fn limit() -> libc::c_int {
    // SAFETY: no pointers.
    unsafe { libc::getdtablesize() }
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
