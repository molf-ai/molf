//! Reading a version out of `<cli> --version`.
//!
//! The two outputs this was written against:
//! `2.1.278 (Claude Code)` and `codex-cli 0.155.0-alpha.9.2`.

use std::{
    io::{self, Read},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// The numeric core of a version. A pre-release tail is dropped on purpose:
/// what is being asked is "does this build have the mechanism", and an alpha of
/// the release that introduced it does.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub [u64; 3]);

impl Version {
    /// The first `N.N.N` in the text, wherever it stands.
    pub fn find(text: &str) -> Option<(Version, String)> {
        text.split(|c: char| c.is_whitespace()).find_map(|word| {
            let core = word.split(['-', '+']).next()?;
            let mut parts = core.split('.');
            let numbers = [
                parts.next()?.parse().ok()?,
                parts.next()?.parse().ok()?,
                parts.next()?.parse().ok()?,
            ];
            parts.next().is_none().then(|| (Version(numbers), word.to_string()))
        })
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [major, minor, patch] = self.0;
        write!(f, "{major}.{minor}.{patch}")
    }
}

/// A CLI that hangs on `--version` must not hang the daemon's start with it.
const VERSION_DEADLINE: Duration = Duration::from_secs(3);

/// Runs `<executable> --version` and returns its stdout, or `None` if it
/// failed, printed nothing or did not finish in time.
pub fn ask(executable: &Path) -> Option<String> {
    let started = Instant::now();
    let mut child = loop {
        match Command::new(executable)
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => break child,
            // Somebody has the file open for writing: an updater replacing the
            // CLI as the daemon starts. It is a matter of moments; "too old to
            // support" is not the answer to give for it.
            Err(error) if error.kind() == io::ErrorKind::ExecutableFileBusy && started.elapsed() < VERSION_DEADLINE => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return None,
        }
    };
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < VERSION_DEADLINE => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut text = String::new();
    child.stdout.take()?.read_to_string(&mut text).ok()?;
    (!text.trim().is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_real_outputs() {
        let (version, shown) = Version::find("2.1.278 (Claude Code)\n").unwrap();
        assert_eq!((version, shown.as_str()), (Version([2, 1, 278]), "2.1.278"));
        let (version, shown) = Version::find("codex-cli 0.155.0-alpha.9.2\n").unwrap();
        assert_eq!((version, shown.as_str()), (Version([0, 155, 0]), "0.155.0-alpha.9.2"));
    }

    #[test]
    fn compares_by_number_not_by_text() {
        assert!(Version([2, 1, 139]) > Version([2, 1, 99]));
        assert!(Version([0, 155, 0]) < Version([0, 155, 1]));
        assert!(Version([1, 0, 0]) > Version([0, 999, 999]));
    }

    #[test]
    fn nothing_version_like_is_nothing() {
        assert!(Version::find("command not found").is_none());
        assert!(Version::find("v2 build 17").is_none());
        assert!(Version::find("1.2.3.4").is_none());
    }
}
