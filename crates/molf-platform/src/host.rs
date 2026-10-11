//! This machine's name, its user's home and login shell, and whether a host
//! named in an address is this machine. A shell over ssh reports its folder,
//! and `ls --hyperlink` its files, as `file://host/path`: a path on another
//! host is not a path here, whatever lies at the same path on this machine.

use std::sync::OnceLock;

/// The name `gethostname(2)` gives, asked once: it does not change under a
/// running process in any way molf could act on. Empty if the call fails —
/// then only an empty host and `localhost` are this machine.
pub fn name() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| {
        let mut buffer = [0u8; 256];
        let rc = unsafe { libc::gethostname(buffer.as_mut_ptr() as *mut libc::c_char, buffer.len()) };
        if rc != 0 {
            return String::new();
        }
        let end = buffer.iter().position(|&b| b == 0).unwrap_or(buffer.len());
        String::from_utf8_lossy(&buffer[..end]).into_owned()
    })
}

/// The login shell from the password database, then `$SHELL`, then `/bin/sh`.
///
/// Not `$SHELL` first, the way most terminals do it: `nix develop` exports
/// `SHELL` pointing at nixpkgs' plain `bash`, which is built **without
/// readline** — the prompt shows `\[` `\]` literally, `^L` does nothing and
/// input runs in canonical mode. The password entry is what the user chose.
pub fn login_shell() -> String {
    let mut buffer = vec![0u8; 16 * 1024];
    let mut passwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    let rc = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut passwd,
            buffer.as_mut_ptr() as *mut libc::c_char,
            buffer.len(),
            &mut result,
        )
    };
    if rc == 0 && !result.is_null() && !passwd.pw_shell.is_null() {
        let shell = unsafe { std::ffi::CStr::from_ptr(passwd.pw_shell) }.to_string_lossy().into_owned();
        if !shell.is_empty() && std::path::Path::new(&shell).exists() {
            return shell;
        }
    }
    std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".to_string())
}

/// The home of this process, canonical as a session's folder is: what `~`
/// stands for when a folder is shown. `None` without `HOME`, or with one
/// that is not there.
pub fn home() -> Option<std::path::PathBuf> {
    std::fs::canonicalize(std::env::var_os("HOME")?).ok()
}

/// Whether `host`, as written in an address, is this machine.
pub fn is_this_machine(host: &str) -> bool {
    names(host, name())
}

/// The rule, apart from the name it is checked against: no host, `localhost`
/// or the machine's own name, in any case.
pub fn names(host: &str, machine: &str) -> bool {
    host.is_empty()
        || host.eq_ignore_ascii_case("localhost")
        || (!machine.is_empty() && host.eq_ignore_ascii_case(machine))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_no_host_localhost_and_the_own_name_are_this_machine() {
        assert!(names("", "desk"));
        assert!(names("localhost", "desk"));
        assert!(names("LocalHost", "desk"));
        assert!(names("DESK", "desk"));
        assert!(!names("server", "desk"));
        assert!(!names("server", ""), "an unknown own name matches nothing");
    }

    #[test]
    fn the_own_name_is_this_machine() {
        assert!(is_this_machine(name()));
    }
}
