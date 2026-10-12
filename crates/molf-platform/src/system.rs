//! This machine's name, its user's home, login shell and listed shells, and
//! whether a host named in an address is this machine. A shell over ssh
//! and `ls --hyperlink` its files, as `file://host/path`: a path on another
//! host is not a path here, whatever lies at the same path on this machine.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The name `gethostname(2)` gives, asked once: it does not change under a
/// running process in any way molf could act on. Empty if the call fails —
/// then only an empty host and `localhost` are this machine.
pub fn hostname() -> &'static str {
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

/// The shells `/etc/shells` lists, one entry per program; none if the file
/// cannot be read.
pub fn shells() -> Vec<String> {
    distinct_shells(&std::fs::read_to_string("/etc/shells").unwrap_or_default(), |path| {
        std::fs::canonicalize(path).ok()
    })
}

/// The listed shells, one entry per program. NixOS lists every shell twice,
/// once under `/run/current-system` and once by its store path, and the
/// store paths are too long for the menu. Two entries are one program when
/// they lead to the same file under the same name: the name counts because
/// `sh` and `bash` are one binary that behaves differently by `argv[0]`.
/// The shortest path of a program wins, whatever the order of the file: it
/// fits the menu, and on NixOS it is the one that outlives a garbage
/// collection. Programs keep the order of their first line.
fn distinct_shells(text: &str, resolve: impl Fn(&str) -> Option<PathBuf>) -> Vec<String> {
    let mut programs: Vec<((PathBuf, std::ffi::OsString), &str)> = Vec::new();
    for line in text.lines().map(str::trim).filter(|line| line.starts_with('/')) {
        let Some(target) = resolve(line) else { continue };
        let Some(name) = Path::new(line).file_name() else { continue };
        let key = (target, name.to_os_string());
        match programs.iter_mut().find(|(seen, _)| *seen == key) {
            Some((_, path)) if line.len() < path.len() => *path = line,
            Some(_) => {}
            None => programs.push((key, line)),
        }
    }
    programs.into_iter().map(|(_, path)| path.to_string()).collect()
}

/// The home of this process, canonical as a session's folder is: what `~`
/// stands for when a folder is shown. `None` without `HOME`, or with one
/// that is not there.
pub fn home() -> Option<PathBuf> {
    std::fs::canonicalize(std::env::var_os("HOME")?).ok()
}

/// Whether `host`, as written in an address, is this machine.
pub fn is_this_machine(host: &str) -> bool {
    names(host, hostname())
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
        assert!(is_this_machine(hostname()));
    }

    fn resolve(path: &str) -> Option<PathBuf> {
        match path {
            "/gone/fish" => None,
            p if p.ends_with("zsh") => Some("/nix/store/npyxhaz89j3cj2lqnh01c36m1i3amahp-zsh-5.9.1/bin/zsh".into()),
            _ => Some("/nix/store/bp3vb652rrh4jnxpnzy33pgwhv6ihr7i-bash-interactive-5.3p9/bin/bash".into()),
        }
    }

    #[test]
    fn a_shell_listed_twice_under_two_paths_is_offered_once() {
        let text = "\
# comment
/run/current-system/sw/bin/zsh
/nix/store/npyxhaz89j3cj2lqnh01c36m1i3amahp-zsh-5.9.1/bin/zsh
/run/current-system/sw/bin/bash
/run/current-system/sw/bin/sh
/nix/store/bp3vb652rrh4jnxpnzy33pgwhv6ihr7i-bash-interactive-5.3p9/bin/bash
/nix/store/bp3vb652rrh4jnxpnzy33pgwhv6ihr7i-bash-interactive-5.3p9/bin/sh
/bin/sh
/gone/fish
";
        assert_eq!(
            distinct_shells(text, resolve),
            ["/run/current-system/sw/bin/zsh", "/run/current-system/sw/bin/bash", "/bin/sh"],
        );
    }

    #[test]
    fn the_short_path_wins_even_when_the_store_path_comes_first() {
        let text = "/nix/store/npyxhaz89j3cj2lqnh01c36m1i3amahp-zsh-5.9.1/bin/zsh\n/run/current-system/sw/bin/zsh\n";
        assert_eq!(distinct_shells(text, resolve), ["/run/current-system/sw/bin/zsh"]);
    }
}
