//! Which program owns a terminal right now, asked of the kernel. Each system
//! names a process its own way, so every function here comes twice.

use std::path::PathBuf;

/// The process group that owns the terminal right now, from the kernel: the
/// shell at a prompt, or whatever it is running. This is how the daemon
/// knows what a close or a Stop would end (D289, D302), and whether the
/// program that reported its state is still there (D301).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Foreground {
    pub pid: i32,
    pub comm: String,
    pub cwd: Option<PathBuf>,
    /// The group is the session's own leader's: the program the session was
    /// started with, not something it started.
    pub leader: bool,
}

#[cfg(target_os = "linux")]
pub(crate) fn foreground_process(pid: libc::pid_t) -> Option<Foreground> {
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    let cwd = std::fs::read_link(format!("/proc/{pid}/cwd")).ok();
    Some(Foreground { pid, comm: comm.trim().to_string(), cwd, leader: false })
}

#[cfg(target_os = "macos")]
pub(crate) fn foreground_process(pid: libc::pid_t) -> Option<Foreground> {
    use std::{ffi::CStr, os::unix::ffi::OsStrExt};
    let mut name = [0u8; 1024];
    let count = unsafe { libc::proc_name(pid, name.as_mut_ptr().cast(), name.len() as u32) };
    if count <= 0 {
        return None;
    }
    let comm = CStr::from_bytes_until_nul(&name).ok()?.to_string_lossy().into_owned();
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of_val(&info) as i32;
    let count = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            (&mut info as *mut libc::proc_vnodepathinfo).cast(),
            size,
        )
    };
    let cwd = if count == size {
        // The kernel ABI uses a fixed NUL-terminated byte path; non-UTF-8 names
        // must stay bytes until the UI boundary.
        let bytes = unsafe { std::slice::from_raw_parts(info.pvi_cdir.vip_path.as_ptr().cast::<u8>(), 1024) };
        CStr::from_bytes_until_nul(bytes).ok().map(|p| PathBuf::from(std::ffi::OsStr::from_bytes(p.to_bytes())))
    } else {
        None
    };
    Some(Foreground { pid, comm, cwd, leader: false })
}
