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

/// The environment `git` runs in for [`output_for`]: the daemon's, with no
/// prompt, no lock taken for a refresh and git's own words in English —
/// `for-each-ref` translates "ahead", "behind" and "gone".
pub(super) fn quiet_env() -> crate::git::run::Env {
    let mut env: crate::git::run::Env = std::env::vars_os()
        .filter(|(name, _)| {
            !["LC_ALL", "LANGUAGE", "GIT_TERMINAL_PROMPT", "GIT_OPTIONAL_LOCKS"].contains(&&*name.to_string_lossy())
        })
        .collect();
    for (name, value) in [("GIT_TERMINAL_PROMPT", "0"), ("GIT_OPTIONAL_LOCKS", "0"), ("LC_ALL", "C")] {
        env.push((name.into(), value.into()));
    }
    env
}

/// `git args` in `dir`, its output, given up after `limit` (D351): one
/// worktree on a slow disk or a huge one costs its own facts, not the
/// call. Run as the Changes panel runs git (`git::run::Job`): its own
/// process group, so a hook or `ssh` it started goes with it.
pub(super) fn output_for(dir: &Path, args: &[&str], env: &crate::git::run::Env, limit: Duration) -> Option<String> {
    use crate::git::run::{Job, RunError};
    match Job::new("git", dir, env).args(args).timeout(limit).cap(16 * 1024 * 1024).run() {
        Ok(ran) if ran.ok() => Some(ran.text()),
        Ok(ran) => {
            tracing::debug!(dir = %dir.display(), ?args, "git refused: {}", ran.stderr.trim());
            None
        }
        Err(RunError::TimedOut) => {
            tracing::warn!(dir = %dir.display(), ?args, "git gave no answer in {} ms", limit.as_millis());
            None
        }
        Err(error) => {
            tracing::debug!(dir = %dir.display(), ?args, "git not run: {error:?}");
            None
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
