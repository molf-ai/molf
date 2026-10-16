//! What this machine is, as a client is told of it in the daemon's hello
//! (spec/remote.md RM7, D231): read in one place, by the daemon for its hello
//! and by the window for the moment before any daemon has answered (D231).
//! A window used to read these from its own machine, which was right only
//! while the daemon was always beside it.

use molf_platform::{Dirs, Platform, system};
use molf_proto::{Machine, Os, WirePath};

/// This machine. Read once by the daemon as it starts: neither the host
/// name nor the list of shells changes under a running daemon in a way
/// worth a reread. `name` is the host's; the daemon puts the configured one
/// in each hello (D218).
pub fn local(dirs: &Dirs) -> Machine {
    Machine {
        hostname: system::hostname().to_string(),
        name: system::hostname().to_string(),
        os: os(Platform::current()),
        home: system::home().map(WirePath::new),
        daemon_file: WirePath::new(dirs.daemon_file()),
        shells: system::shells(),
        login_shell: system::login_shell(),
    }
}

/// What people call a system, for a sentence such as "Needs molf for
/// macOS". Proper names, the same in every language: written here, once,
/// and not in a catalogue.
pub fn os_name(os: Os) -> &'static str {
    match os {
        Os::Linux => "Linux",
        Os::Macos => "macOS",
        Os::Windows => "Windows",
    }
}

/// The system in what `uname -sm` says, as people call it: a system the
/// wire knows by its name, any other as it calls itself ("FreeBSD").
pub fn system_name(uname: &str) -> String {
    match uname.split_whitespace().next().unwrap_or_default() {
        "Darwin" => os_name(Os::Macos).to_string(),
        "Linux" => os_name(Os::Linux).to_string(),
        // `uname` on Windows is Git Bash's or MSYS2's: `MINGW64_NT-10.0-26100`.
        other if other.starts_with("MINGW") || other.starts_with("MSYS") || other.starts_with("CYGWIN") => {
            os_name(Os::Windows).to_string()
        }
        other => other.to_string(),
    }
}

/// The wire's name for a platform: the one place the two meet.
pub fn os(platform: Platform) -> Os {
    match platform {
        Platform::Linux => Os::Linux,
        Platform::MacOs => Os::Macos,
        Platform::Windows => Os::Windows,
    }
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
}
