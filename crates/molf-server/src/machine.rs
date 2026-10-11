//! What a client is told of this machine in the hello (plan/remote.md,
//! step 4). A window used to read these from its own machine, which was
//! right only while the daemon was always beside it.

use std::path::{Path, PathBuf};

use molf_platform::{Dirs, Platform};
use molf_proto::{Machine, Os, WirePath};

/// Read when the daemon starts: neither the host name nor the list of
/// shells changes under a running daemon in a way worth a reread.
pub fn read(dirs: &Dirs) -> Machine {
    Machine {
        host: molf_platform::host::name().to_string(),
        // The hub puts the configured name in each hello.
        name: molf_platform::host::name().to_string(),
        os: match Platform::current() {
            Platform::Linux => Os::Linux,
            Platform::MacOs => Os::Macos,
        },
        daemon_file: WirePath::new(dirs.daemon_file()),
        shells: distinct_shells(&std::fs::read_to_string("/etc/shells").unwrap_or_default(), |path| {
            std::fs::canonicalize(path).ok()
        }),
        login_shell: molf_session::login_shell(),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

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
