//! What this machine is, as a client is told of it in the daemon's hello
//! (spec/remote.md RM7, D231): read in one place, by the daemon for its hello
//! and by the window for the moment before any daemon has answered (D231).
//! A window used to read these from its own machine, which was right only
//! while the daemon was always beside it.

use std::path::{Path, PathBuf};

use molf_platform::{Dirs, Platform, host};
use molf_proto::{Machine, Os, WirePath};

/// This machine. Read once by the daemon as it starts: neither the host
/// name nor the list of shells changes under a running daemon in a way
/// worth a reread. `name` is the host's; the daemon puts the configured one
/// in each hello (D218).
pub fn local(dirs: &Dirs) -> Machine {
    Machine {
        host: host::name().to_string(),
        name: host::name().to_string(),
        os: os(Platform::current()),
        home: host::home().map(WirePath::new),
        daemon_file: WirePath::new(dirs.daemon_file()),
        shells: distinct_shells(&std::fs::read_to_string("/etc/shells").unwrap_or_default(), |path| {
            std::fs::canonicalize(path).ok()
        }),
        login_shell: host::login_shell(),
    }
}

/// What people call a system, for a sentence such as "Needs molf for
/// macOS". Proper names, the same in every language: written here, once,
/// and not in a catalogue.
pub fn os_name(os: Os) -> &'static str {
    match os {
        Os::Linux => "Linux",
        Os::Macos => "macOS",
    }
}

/// The system in what `uname -sm` says, as people call it: a system the
/// wire knows by its name, any other as it calls itself ("FreeBSD").
pub fn system_name(uname: &str) -> String {
    match uname.split_whitespace().next().unwrap_or_default() {
        "Darwin" => os_name(Os::Macos).to_string(),
        "Linux" => os_name(Os::Linux).to_string(),
        other => other.to_string(),
    }
}

/// The wire's name for a platform: the one place the two meet.
pub fn os(platform: Platform) -> Os {
    match platform {
        Platform::Linux => Os::Linux,
        Platform::MacOs => Os::Macos,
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

    #[test]
    fn a_system_is_named_as_people_call_it() {
        assert_eq!(system_name("Darwin arm64"), "macOS");
        assert_eq!(system_name("Linux x86_64"), "Linux");
        assert_eq!(system_name("FreeBSD amd64"), "FreeBSD");
        assert_eq!(os_name(Os::Macos), "macOS");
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
