//! `git` as the worktree calls run it: in one folder, with nobody to answer
//! a question, its error output taken as its own words.

use std::{
    io::Read as _,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// `git -C dir`, with no terminal behind it.
pub(super) fn git(dir: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        // A credential prompt would wait for a person who is not there and
        // hold the call with it; refused, it fails and says so.
        .env("GIT_TERMINAL_PROMPT", "0")
        // `status` refreshes the index when it may; an agent committing in
        // the same worktree would then meet our lock.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null());
    command
}

/// Its output, or its error output as git said it.
pub(super) fn run(command: &mut Command) -> Result<String, String> {
    let output = command.output().map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(said(&output.stderr))
    }
}

/// The first line of its output, trimmed; `None` when it failed or said
/// nothing.
pub(super) fn line(command: &mut Command) -> Option<String> {
    let out = run(command).ok()?;
    let line = out.lines().next()?.trim();
    (!line.is_empty()).then(|| line.to_string())
}

/// Whether it ran and succeeded.
pub(super) fn succeeds(command: &mut Command) -> bool {
    command.stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|status| status.success())
}

/// [`run`] for a command that talks to a network: given up after `limit`,
/// so a remote that never answers costs a few seconds and not the call.
pub(super) fn run_for(command: &mut Command, limit: Duration) -> Result<(), String> {
    let mut child = command.stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|error| error.to_string())?;
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut stderr = Vec::new();
                if let Some(mut pipe) = child.stderr.take() {
                    let _ = pipe.read_to_end(&mut stderr);
                }
                return if status.success() { Ok(()) } else { Err(said(&stderr)) };
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("no answer in {} s", limit.as_secs()));
            }
            Err(error) => return Err(error.to_string()),
        }
    }
}

/// Git's words without its `fatal: ` and the blank lines around them.
fn said(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let lines: Vec<&str> = text
        .lines()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty())
        .map(|line| line.strip_prefix("fatal: ").or_else(|| line.strip_prefix("error: ")).unwrap_or(line))
        .collect();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_s_words_lose_its_prefixes() {
        assert_eq!(said(b"fatal: 'x' is not a valid branch name\n"), "'x' is not a valid branch name");
        assert_eq!(said(b"\nerror: one\nhint: two\n\n"), "one\nhint: two");
    }
}
