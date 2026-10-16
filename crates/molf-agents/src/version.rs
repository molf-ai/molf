//! Reading a version out of `<cli> --version`.
//!
//! The two outputs this was written against:
//! `2.1.278 (Claude Code)` and `codex-cli 0.155.0-alpha.9.2`.

use std::{
    io::{self, Read},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

/// The numeric core of a version. A pre-release tail is dropped on purpose:
/// what is being asked is "does this build have the mechanism", and an alpha of
/// the release that introduced it does.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Version(pub(crate) [u64; 3]);

impl Version {
    /// The first `N.N.N` in the text, wherever it stands.
    pub(crate) fn find(text: &str) -> Option<(Version, String)> {
        text.split(|c: char| c.is_whitespace()).find_map(|word| {
            let core = word.split(['-', '+']).next()?;
            let mut parts = core.split('.');
            let numbers = [parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?];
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

/// A CLI that hangs on `--version` must not leave its adapter undecided for
/// long: until the answer, a CLI too old for it is given its hooks anyway.
const VERSION_DEADLINE: Duration = Duration::from_secs(3);

/// Runs `<executable> --version` and returns its stdout, or `None` if it
/// failed, printed nothing or did not finish in time.
pub(crate) fn ask(executable: &Path) -> Option<String> {
    ask_within(executable, VERSION_DEADLINE)
}

fn ask_within(executable: &Path, deadline: Duration) -> Option<String> {
    let started = Instant::now();
    let mut child = loop {
        let mut command = Command::new(executable);
        command.arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        // A group of its own, so that what it started goes with it.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        // No console of its own flashing up for a moment: the daemon has
        // none to share.
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(
            &mut command,
            windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
        );
        match command.spawn() {
            Ok(child) => break child,
            // Somebody has the file open for writing: an updater replacing the
            // CLI as the daemon starts. It is a matter of moments; "too old to
            // support" is not the answer to give for it.
            Err(error) if error.kind() == io::ErrorKind::ExecutableFileBusy && started.elapsed() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return None,
        }
    };
    // Read while it runs: a CLI that prints more than a pipe holds would
    // otherwise wait for a reader that is waiting for it to exit. The reader
    // is left behind if the deadline passes; killing the group below closes
    // the pipe under it.
    // On Windows the group is a job that ends everything in it when its last
    // handle goes. Assigned right after the start: a `--version` starts
    // nothing in the microseconds before.
    #[cfg(windows)]
    let _job = tree::Job::around(&child);
    let mut stdout = child.stdout.take()?;
    let (sender, output) = mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        let _ = sender.send(stdout.read_to_string(&mut text).ok().map(|_| text));
    });
    let text = output.recv_timeout(deadline.saturating_sub(started.elapsed())).ok().flatten();
    // Answered or not, the question is over, and nothing it started has any
    // business going on: a node CLI's helper, a shell script's `sleep`. The
    // group is still ours to signal, because its leader is not reaped yet.
    // SAFETY: kill(2) with a negative pid signals that process group; no
    // memory is involved.
    #[cfg(unix)]
    unsafe {
        libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL)
    };
    #[cfg(windows)]
    let _ = child.kill();
    let _ = child.wait();
    text.filter(|text| !text.trim().is_empty())
}

#[cfg(windows)]
mod tree {
    use std::os::windows::io::AsRawHandle;

    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
    };

    /// A job that kills what is in it when dropped.
    pub(super) struct Job(windows_sys::Win32::Foundation::HANDLE);

    impl Job {
        pub(super) fn around(child: &std::process::Child) -> Option<Self> {
            // SAFETY: plain calls on a handle we create and own.
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return None;
                }
                let job = Job(job);
                let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let set = SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                (set != 0 && AssignProcessToJobObject(job.0, child.as_raw_handle()) != 0).then_some(job)
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the job's handle, closed once; closing it ends the job.
            unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
        }
    }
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

    #[cfg(unix)]
    fn script(dir: &Path, body: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("cli");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn more_output_than_a_pipe_holds_is_still_read() {
        let dir = tempfile::tempdir().unwrap();
        let cli = script(
            dir.path(),
            "i=0; while [ $i -lt 5000 ]; do echo 'padding padding padding padding padding'; i=$((i+1)); done; echo 1.2.3",
        );
        let text = ask_within(&cli, Duration::from_secs(30)).expect("an answer");
        assert_eq!(Version::find(&text).map(|(version, _)| version), Some(Version([1, 2, 3])));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_cli_that_hangs_is_given_up_on_with_everything_it_started() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        // The helper keeps stdout open, as a daemonising child would.
        let cli = script(dir.path(), &format!("sleep 600 & echo $! > '{}'; wait", pid_file.display()));
        assert_eq!(ask_within(&cli, Duration::from_secs(1)), None);

        // On a machine slow enough the helper was never started, and then
        // nothing can outlive the question either.
        let Ok(helper) = std::fs::read_to_string(&pid_file).unwrap_or_default().trim().parse::<u32>() else {
            return;
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        // Gone, or a zombie waiting for whoever inherited it.
        while std::fs::read_to_string(format!("/proc/{helper}/stat"))
            .is_ok_and(|stat| stat.rsplit(") ").next().is_some_and(|rest| !rest.starts_with('Z')))
        {
            assert!(Instant::now() < deadline, "the helper outlived the question");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn nothing_version_like_is_nothing() {
        assert!(Version::find("command not found").is_none());
        assert!(Version::find("v2 build 17").is_none());
        assert!(Version::find("1.2.3.4").is_none());
    }
}
