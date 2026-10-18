//! Which program owns a terminal right now, asked of the kernel. Each system
//! names a process its own way, so every function here comes twice.

use std::path::PathBuf;

/// The process group that owns the terminal right now, from the kernel: the
/// shell at a prompt, or whatever it is running. This is how a session knows
/// an agent is present without the agent saying anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Foreground {
    pub pid: i32,
    pub comm: String,
    pub cwd: Option<PathBuf>,
    /// The group is the session's own leader's: the program the session was
    /// started with, not something it started.
    pub leader: bool,
}

impl Foreground {
    /// The command line as the person typed it, near enough: `npm run dev`
    /// says more in a question than `node`. The name where the system does
    /// not tell.
    pub fn command(&self) -> String {
        command_line(self.pid).filter(|line| !line.is_empty()).unwrap_or_else(|| self.comm.clone())
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn command_line(pid: i32) -> Option<String> {
    arguments(pid).map(|words| words.join(" "))
}

/// The words a process of ours was started with, its program first: what
/// an agent is started again with elsewhere (D295). `None` where the system
/// does not say.
#[cfg(target_os = "linux")]
pub fn arguments(pid: i32) -> Option<Vec<String>> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let words: Vec<String> =
        raw.split(|b| *b == 0).filter(|w| !w.is_empty()).map(|w| String::from_utf8_lossy(w).into_owned()).collect();
    Some(words)
}

/// `KERN_PROCARGS2`: the kernel's copy of what the process was started
/// with. Own processes only, which every program in a pty of ours is.
#[cfg(target_os = "macos")]
pub fn arguments(pid: i32) -> Option<Vec<String>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut size: libc::size_t = 0;
    // SAFETY: a three-int name, a size the kernel fills, no old value asked.
    if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, std::ptr::null_mut(), &mut size, std::ptr::null_mut(), 0) } != 0 {
        return None;
    }
    let mut raw = vec![0u8; size];
    // SAFETY: `raw` holds `size` bytes, which is what the kernel asked for.
    if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, raw.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0) } != 0 {
        return None;
    }
    raw.truncate(size);
    // argc, the executable path, then the arguments, each NUL-terminated;
    // the path may be padded with more NULs than one.
    let argc = i32::from_ne_bytes(raw.get(..4)?.try_into().ok()?).max(0) as usize;
    let mut rest = &raw[4..];
    rest = &rest[rest.iter().position(|b| *b == 0)?..];
    rest = &rest[rest.iter().position(|b| *b != 0)?..];
    let words: Vec<String> = rest
        .split(|b| *b == 0)
        .take(argc)
        .filter(|w| !w.is_empty())
        .map(|w| String::from_utf8_lossy(w).into_owned())
        .collect();
    Some(words)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn arguments(_: i32) -> Option<Vec<String>> {
    None
}

#[cfg(windows)]
fn command_line(pid: i32) -> Option<String> {
    molf_platform::windows::inspect::command_line(pid as u32)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn command_line(_: i32) -> Option<String> {
    None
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
