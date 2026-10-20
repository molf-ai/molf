//! Git for the Changes panel (D300): status, one file's diff, commit, push,
//! a pull request through `gh`, and a commit message from `claude -p` — on
//! this host, in a session's folder, with that session's environment. Every
//! function here blocks for as long as its programs run, and is called from
//! a thread of its own (`server::git`), never from a connection's.
//!
//! Plumbing where it exists, and `GIT_OPTIONAL_LOCKS=0` on everything: the
//! agent in the same worktree runs git of its own, and a status poll that
//! takes `index.lock` makes the agent's `git add` fail (as T3 Code learned).

mod parse;
pub mod run;
pub mod watch;

use std::{
    path::{Component, Path, PathBuf},
    time::Duration,
};

use molf_proto::{GitDiff, GitFailure, GitFile, GitState, GitStatus, MAX_DIFF_BYTES, SessionId, WirePath};

use self::run::{Env, Job, Ran, RunError};
use crate::hub::Hub;

/// How long each kind of run may take (D301). A status is a poll and must
/// be quick; a commit runs the repository's hooks, a push the network.
const QUICK: Duration = Duration::from_secs(15);
const COMMIT: Duration = Duration::from_secs(300);
const NETWORK: Duration = Duration::from_secs(120);
const SUGGEST: Duration = Duration::from_secs(120);

/// Untracked files whose lines are counted, and the largest counted: a
/// badge is not worth reading a dataset for.
const COUNT_FILES: usize = 300;
const COUNT_BYTES: u64 = 512 * 1024;

/// What `claude -p` is shown of a change to draft a message from (D303):
/// the stat whole up to this, and the start of the patch up to this.
const SUGGEST_STAT: usize = 6 * 1024;
const SUGGEST_PATCH: usize = 6 * 1024;

/// The environment a session's own `git` would have (DM11): the daemon's
/// base, and what a session started now would be given — its `PATH`, the
/// desk's variables, the ssh agent's socket — without what marks a process
/// as the session's (`MOLF_*`): `claude -p` must not report to the session
/// it drafts for. Then what keeps every program from asking a question
/// nobody can answer.
pub fn session_env(hub: &Hub, cwd: &Path) -> Env {
    let mut config = hub.config();
    // No shims on the PATH: an agent started from here is not a session's.
    config.agents.track = false;
    let launch = hub.launcher().launch(
        &config,
        crate::launch::Start {
            session: SessionId(0),
            incarnation: 0,
            cwd: cwd.to_path_buf(),
            program: Some("git".into()),
            args: Vec::new(),
            cols: 80,
            rows: 24,
            theme: None,
            env: Vec::new(),
        },
    );
    let mut env: Env = molf_session::base_environment();
    let mut set = |name: &str, value: &str| {
        env.retain(|(n, _)| n != name);
        env.push((name.into(), value.into()));
    };
    for (name, value) in &launch.env {
        if !name.starts_with("MOLF_") {
            set(name, value);
        }
    }
    for (name, value) in [
        ("GIT_TERMINAL_PROMPT", "0"),
        ("GIT_OPTIONAL_LOCKS", "0"),
        ("GCM_INTERACTIVE", "never"),
        ("GH_PROMPT_DISABLED", "1"),
        ("GH_NO_UPDATE_NOTIFIER", "1"),
        ("NO_COLOR", "1"),
        ("TERM", "dumb"),
        ("GIT_PAGER", "cat"),
        ("PAGER", "cat"),
    ] {
        set(name, value);
    }
    env.retain(|(name, _)| !launch.unset.iter().any(|unset| name == unset.as_str()));
    env.retain(|(name, _)| !name.to_string_lossy().starts_with("MOLF_"));
    // The Claude Code account chosen in the window (D295), as the shim
    // would give it — the shim is left out above: `claude -p` drafts on the
    // plan the person picked, unless they set their own directory.
    if !env.iter().any(|(name, _)| name == "CLAUDE_CONFIG_DIR") {
        let accounts = hub.accounts().claude.shown.lock().unwrap();
        let chosen = accounts.account_for(cwd);
        let default = accounts.list.iter().any(|a| a.dir == *chosen && a.default);
        if !default && !chosen.is_empty() && chosen.as_path().is_dir() {
            env.push(("CLAUDE_CONFIG_DIR".into(), chosen.as_path().as_os_str().into()));
        }
    }
    env
}

/// A repository: its top folder, and the environment git runs in there.
pub struct Repo {
    pub root: PathBuf,
    env: Env,
}

fn failed(program: &str, ran: &Ran) -> GitFailure {
    // A hook's complaint may be on stdout; git's own on stderr.
    let said = if ran.stderr.trim().is_empty() { ran.text() } else { ran.stderr.clone() };
    GitFailure::Command { program: program.into(), code: ran.code, message: parse::tail(&said, 2000) }
}

fn ran_out(timeout: Duration) -> GitFailure {
    GitFailure::TimedOut { seconds: timeout.as_secs() as u32 }
}

impl Repo {
    /// The repository `cwd` is in.
    pub fn open(cwd: &Path, env: Env) -> Result<Self, GitFailure> {
        let ran = Job::new("git", cwd, &env).args(["rev-parse", "--show-toplevel"]).timeout(QUICK).run();
        match ran {
            Ok(ran) if ran.ok() => {
                let root = PathBuf::from(ran.text().trim_end_matches(['\n', '\r']));
                Ok(Self { root, env })
            }
            // 128 is git's fatal: outside a repository, nearly always. Read
            // by the code, not the words, which follow the host's language;
            // a folder git refuses to trust (`safe.directory`) is the one
            // fatal worth its own words, in English.
            Ok(ran) if ran.code == Some(128) && !ran.stderr.contains("dubious ownership") => {
                Err(GitFailure::NotARepository)
            }
            Ok(ran) => Err(failed("git", &ran)),
            Err(RunError::Missing) => Err(GitFailure::NoGit),
            Err(RunError::TimedOut) => Err(ran_out(QUICK)),
            // The folder is gone: there is no repository there now.
            Err(RunError::Io(_)) => Err(GitFailure::NotARepository),
        }
    }

    fn job<'a>(&'a self, program: &'a str) -> Job<'a> {
        Job::new(program, &self.root, &self.env)
    }

    /// `git` with `args`, in the top folder, quick.
    fn git<'a>(&'a self, args: &[&str]) -> Job<'a> {
        self.job("git").args(["-c", "core.quotepath=off"]).args(args).timeout(QUICK)
    }

    /// Runs `job`, whose failure is git's to explain.
    fn ok(&self, job: Job<'_>) -> Result<Ran, GitFailure> {
        let timeout = job.timeout;
        match job.run() {
            Ok(ran) if ran.ok() => Ok(ran),
            Ok(ran) => Err(failed("git", &ran)),
            Err(RunError::Missing) => Err(GitFailure::NoGit),
            Err(RunError::TimedOut) => Err(ran_out(timeout)),
            Err(RunError::Io(error)) => {
                Err(GitFailure::Command { program: "git".into(), code: None, message: error.to_string() })
            }
        }
    }

    fn porcelain(&self, untracked: bool) -> Result<parse::Porcelain, GitFailure> {
        let untracked = if untracked { "--untracked-files=all" } else { "--untracked-files=no" };
        let ran = self.ok(self.git(&["status", "--porcelain=v2", "--branch", "-z", untracked]))?;
        Ok(parse::porcelain(&ran.stdout))
    }

    /// What a diff against HEAD starts from: HEAD, or before the first
    /// commit the empty tree — asked of git, since its name differs with
    /// the hash a repository uses.
    fn base(&self, oid: Option<&str>) -> Result<String, GitFailure> {
        match oid {
            Some(_) => Ok("HEAD".into()),
            None => {
                let ran = self.ok(self.git(&["hash-object", "-t", "tree", "--stdin"]).input(&[]))?;
                Ok(ran.text().trim().to_string())
            }
        }
    }

    pub fn status(&self) -> Result<GitStatus, GitFailure> {
        let porcelain = self.porcelain(true)?;
        let mut files = porcelain.files;
        if files.iter().any(|file| file.unstaged != Some(molf_proto::GitChange::Untracked)) {
            let base = self.base(porcelain.oid.as_deref())?;
            // Plumbing: `diff` would refresh the index to tell. The status
            // above already did, in memory.
            let ran = self.ok(self.git(&["diff-index", "-M", "--numstat", "-z", &base, "--"]))?;
            let counts = parse::numstat(&ran.stdout);
            for file in files.iter_mut() {
                if let Some(lines) = counts.get(&file.path) {
                    file.lines = *lines;
                }
            }
        }
        self.count_untracked(&mut files);
        let remote = !self.ok(self.git(&["remote"]))?.text().trim().is_empty();
        Ok(GitStatus {
            root: WirePath::new(self.root.clone()),
            branch: porcelain.branch,
            head: porcelain.oid.map(|oid| oid.chars().take(7).collect()),
            upstream: porcelain.upstream,
            ahead: porcelain.ahead,
            behind: porcelain.behind,
            remote,
            files,
            truncated: porcelain.truncated,
        })
    }

    /// An untracked file is all added lines, read here rather than diffed:
    /// git would diff each against `/dev/null` in a process of its own.
    fn count_untracked(&self, files: &mut [GitFile]) {
        let untracked = files.iter_mut().filter(|file| file.unstaged == Some(molf_proto::GitChange::Untracked));
        for file in untracked.take(COUNT_FILES) {
            let path = self.root.join(&file.path);
            let small = std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file() && meta.len() <= COUNT_BYTES);
            if small && let Ok(bytes) = std::fs::read(&path) {
                file.lines = parse::count_lines(&bytes).map(|added| (added, 0));
            }
        }
    }

    pub fn diff(&self, path: &str, from: Option<&str>) -> Result<GitDiff, GitFailure> {
        let path = inside(path)?;
        let from = from.map(inside).transpose()?;
        let porcelain = self.porcelain(false)?;
        let base = self.base(porcelain.oid.as_deref())?;
        // Prefixes forced: `diff.noprefix` of the person's would change
        // what the window reads.
        let flags =
            ["--no-color", "--no-ext-diff", "--no-textconv", "--find-renames", "--src-prefix=a/", "--dst-prefix=b/"];
        let mut args = vec!["diff"];
        args.extend(flags);
        args.extend([base.as_str(), "--"]);
        args.extend(from.iter().copied());
        args.push(path);
        let ran = self.ok(self.git(&args).cap(MAX_DIFF_BYTES + 1))?;
        let ran = if ran.stdout.is_empty() && self.untracked(path)? {
            // Not in the index: against nothing. `--no-index` exits 1 when
            // the two differ, which they do.
            let mut args = vec!["diff", "--no-index"];
            args.extend(flags);
            args.extend(["--", "/dev/null", path]);
            match self.git(&args).cap(MAX_DIFF_BYTES + 1).run() {
                Ok(ran) if ran.code == Some(0) || ran.code == Some(1) => ran,
                Ok(ran) => return Err(failed("git", &ran)),
                Err(RunError::TimedOut) => return Err(ran_out(QUICK)),
                Err(RunError::Missing) => return Err(GitFailure::NoGit),
                Err(RunError::Io(error)) => {
                    return Err(GitFailure::Command { program: "git".into(), code: None, message: error.to_string() });
                }
            }
        } else {
            ran
        };
        let (text, truncated) = cut(&ran.stdout, MAX_DIFF_BYTES);
        let binary = text.lines().any(|line| line.starts_with("Binary files ") || line == "GIT binary patch");
        Ok(GitDiff { path: path.to_string(), text, truncated: truncated || ran.cut, binary })
    }

    /// Every change against HEAD as one patch — what the Changes panel's
    /// "Share diff" publishes (D405): the tracked files' diff, then each
    /// untracked file against nothing. At most `max` bytes; `true` with the
    /// text when there was more.
    pub fn diff_all(&self, max: usize) -> Result<(String, bool), GitFailure> {
        let porcelain = self.porcelain(true)?;
        let base = self.base(porcelain.oid.as_deref())?;
        let flags =
            ["--no-color", "--no-ext-diff", "--no-textconv", "--find-renames", "--src-prefix=a/", "--dst-prefix=b/"];
        let mut args = vec!["diff"];
        args.extend(flags);
        args.extend([base.as_str(), "--"]);
        let ran = self.ok(self.git(&args).cap(max + 1))?;
        let mut patch = ran.stdout;
        let mut cut_short = ran.cut;
        let untracked = porcelain.files.iter().filter(|file| file.unstaged == Some(molf_proto::GitChange::Untracked));
        for file in untracked {
            if patch.len() > max || cut_short {
                cut_short = true;
                break;
            }
            let mut args = vec!["diff", "--no-index"];
            args.extend(flags);
            args.extend(["--", "/dev/null", file.path.as_str()]);
            match self.git(&args).cap(max + 1 - patch.len()).run() {
                // `--no-index` exits 1 when the two differ, which they do.
                Ok(ran) if ran.code == Some(0) || ran.code == Some(1) => {
                    patch.extend_from_slice(&ran.stdout);
                    cut_short |= ran.cut;
                }
                Ok(ran) => return Err(failed("git", &ran)),
                Err(RunError::TimedOut) => return Err(ran_out(QUICK)),
                Err(RunError::Missing) => return Err(GitFailure::NoGit),
                Err(RunError::Io(error)) => {
                    return Err(GitFailure::Command { program: "git".into(), code: None, message: error.to_string() });
                }
            }
        }
        let (text, truncated) = cut(&patch, max);
        Ok((text, truncated || cut_short))
    }

    fn untracked(&self, path: &str) -> Result<bool, GitFailure> {
        let ran = self.ok(self.git(&["ls-files", "--others", "--exclude-standard", "-z", "--", path]))?;
        Ok(!ran.stdout.is_empty())
    }

    /// Returns the commit made, abbreviated.
    pub fn commit(&self, message: &str, all: bool) -> Result<String, GitFailure> {
        if message.trim().is_empty() {
            return Err(GitFailure::EmptyMessage);
        }
        if all {
            self.ok(self.git(&["add", "-A"]).timeout(COMMIT))?;
        }
        // `--quiet` exits 1 when something is staged: here that is the
        // good news, and 0 is "nothing to commit".
        let staged = self.git(&["diff", "--cached", "--quiet", "--no-ext-diff"]).run();
        match staged {
            Ok(ran) if ran.code == Some(0) => return Err(GitFailure::NothingToCommit),
            Ok(ran) if ran.code == Some(1) => {}
            Ok(ran) => return Err(failed("git", &ran)),
            Err(RunError::Missing) => return Err(GitFailure::NoGit),
            Err(RunError::TimedOut) => return Err(ran_out(QUICK)),
            Err(RunError::Io(error)) => {
                return Err(GitFailure::Command { program: "git".into(), code: None, message: error.to_string() });
            }
        }
        // From stdin: a message of several lines, or one that starts with
        // a dash, goes as written.
        self.ok(self.git(&["commit", "--file=-"]).input(message.as_bytes()).timeout(COMMIT))?;
        let ran = self.ok(self.git(&["rev-parse", "--short", "HEAD"]))?;
        Ok(ran.text().trim().to_string())
    }

    /// The remote a branch goes to, by git's own order: its `pushRemote`,
    /// `remote.pushDefault`, the remote it tracks; then `origin`, or the
    /// only one there is.
    fn push_target(&self, branch: &str) -> Result<(String, Option<String>), GitFailure> {
        let format = "%(push:remotename)%00%(upstream:remotename)%00%(upstream:lstrip=3)";
        let reference = format!("refs/heads/{branch}");
        let ran = self.ok(self.git(&["for-each-ref", &format!("--format={format}"), &reference]))?;
        let line = ran.text();
        let mut fields = line.trim_end().split('\0');
        let (push, upstream_remote, upstream_branch) = (
            fields.next().unwrap_or("").to_string(),
            fields.next().unwrap_or("").to_string(),
            fields.next().unwrap_or("").to_string(),
        );
        let remotes: Vec<String> = self.ok(self.git(&["remote"]))?.text().lines().map(str::to_string).collect();
        if remotes.is_empty() {
            return Err(GitFailure::NoRemote);
        }
        let remote = [push, upstream_remote.clone()]
            .into_iter()
            .find(|name| !name.is_empty() && remotes.contains(name))
            .or_else(|| remotes.iter().find(|name| *name == "origin").cloned())
            .unwrap_or_else(|| remotes[0].clone());
        // The branch it tracks, when that is its own name on this remote.
        let tracks = (upstream_remote == remote && !upstream_branch.is_empty()).then_some(upstream_branch);
        Ok((remote, tracks))
    }

    /// Returns where the branch went: `origin/feature`.
    pub fn push(&self) -> Result<String, GitFailure> {
        let porcelain = self.porcelain(false)?;
        let Some(branch) = porcelain.branch else { return Err(GitFailure::Detached) };
        let (remote, tracks) = self.push_target(&branch)?;
        let refspec = format!("HEAD:refs/heads/{branch}");
        // A branch cut from `origin/dev` tracks `dev`: a plain push would
        // put the feature's commits on `dev` (T3 Code's trap). It goes to
        // its own name, and tracks that from now on.
        let mut args = vec!["push", "--porcelain"];
        if tracks.as_deref() != Some(branch.as_str()) {
            args.push("--set-upstream");
        }
        args.extend([remote.as_str(), refspec.as_str()]);
        match self.git(&args).timeout(NETWORK).run() {
            Ok(ran) if ran.ok() => Ok(format!("{remote}/{branch}")),
            Ok(ran) => Err(match parse::push_rejection(&ran.text()) {
                Some(why) => GitFailure::Rejected { message: parse::tail(&format!("{why}\n{}", ran.stderr), 2000) },
                None => failed("git", &ran),
            }),
            Err(RunError::Missing) => Err(GitFailure::NoGit),
            Err(RunError::TimedOut) => Err(ran_out(NETWORK)),
            Err(RunError::Io(error)) => {
                Err(GitFailure::Command { program: "git".into(), code: None, message: error.to_string() })
            }
        }
    }

    /// The branch a pull request goes into: the remote's default branch as
    /// this clone knows it (`origin/HEAD`), else `main` or `master` if the
    /// remote has one.
    fn default_branch(&self) -> Option<String> {
        let head = self.git(&["rev-parse", "--abbrev-ref", "origin/HEAD"]).run().ok().filter(Ran::ok);
        if let Some(head) = head.map(|ran| ran.text().trim().to_string()).filter(|h| h != "origin/HEAD") {
            return Some(head);
        }
        ["origin/main", "origin/master"].into_iter().map(str::to_string).find(|candidate| {
            self.git(&["rev-parse", "--verify", "--quiet", candidate]).run().is_ok_and(|ran| ran.ok())
        })
    }

    /// A title and a body out of the branch's own commits: one commit gives
    /// its subject and body; several, the branch's name and their subjects.
    pub fn pr_draft(&self) -> Result<(String, String), GitFailure> {
        let porcelain = self.porcelain(false)?;
        let Some(branch) = porcelain.branch else { return Err(GitFailure::Detached) };
        let range = match self.default_branch() {
            Some(base) => format!("{base}..HEAD"),
            None => "-1".into(),
        };
        let ran = self.ok(self.git(&["log", "--no-merges", "--reverse", "-50", "--format=%s%x00%b%x1e", &range]))?;
        let text = ran.text();
        let commits: Vec<(&str, &str)> = text
            .split('\x1e')
            .map(|record| record.trim_start_matches('\n'))
            .filter(|record| !record.is_empty())
            .map(|record| record.split_once('\0').unwrap_or((record, "")))
            .collect();
        Ok(match commits.as_slice() {
            [] => (title_from_branch(&branch), String::new()),
            [(subject, body)] => (subject.trim().to_string(), body.trim().to_string()),
            several => (
                title_from_branch(&branch),
                several.iter().map(|(subject, _)| format!("- {}", subject.trim())).collect::<Vec<_>>().join("\n"),
            ),
        })
    }

    /// Returns the pull request's page, and whether it was open already.
    pub fn pr(&self, title: &str, body: &str, draft: bool) -> Result<(String, bool), GitFailure> {
        if title.trim().is_empty() {
            return Err(GitFailure::EmptyMessage);
        }
        let porcelain = self.porcelain(false)?;
        let Some(branch) = porcelain.branch else { return Err(GitFailure::Detached) };
        if porcelain.upstream.is_none() {
            return Err(GitFailure::NotPushed);
        }
        let mut job = self
            .job("gh")
            .args(["pr", "create", "--title", title, "--body-file", "-", "--head", branch.as_str()])
            .input(body.as_bytes())
            .timeout(NETWORK);
        if draft {
            job = job.args(["--draft"]);
        }
        let ran = match job.run() {
            Ok(ran) => ran,
            Err(RunError::Missing) => return Err(GitFailure::NoGh),
            Err(RunError::TimedOut) => return Err(ran_out(NETWORK)),
            Err(RunError::Io(error)) => {
                return Err(GitFailure::Command { program: "gh".into(), code: None, message: error.to_string() });
            }
        };
        let said = format!("{}\n{}", ran.text(), ran.stderr);
        let url = said.split_whitespace().rev().find(|word| word.starts_with("https://") && word.contains("/pull/"));
        match (ran.ok(), url) {
            (true, Some(url)) => Ok((url.to_string(), false)),
            // "a pull request for branch … already exists:" and its page.
            (false, Some(url)) if said.contains("already exists") => Ok((url.to_string(), true)),
            // 4 is gh's "authentication required".
            (false, _) if ran.code == Some(4) || said.contains("gh auth login") => {
                Err(GitFailure::GhNotAuthenticated { message: parse::tail(&ran.stderr, 1000) })
            }
            _ => Err(failed("gh", &ran)),
        }
    }

    /// A commit message drafted by `claude -p` from the change (D303): its
    /// stat, the start of its patch, the new files' names and the last
    /// subjects for the repository's style. No tools, no MCP, no session
    /// kept, the smallest model; run outside the repository, so no project
    /// memory is read into the request.
    pub fn suggest(&self) -> Result<String, GitFailure> {
        let porcelain = self.porcelain(true)?;
        if porcelain.files.is_empty() {
            return Err(GitFailure::NothingToCommit);
        }
        let base = self.base(porcelain.oid.as_deref())?;
        let stat =
            self.ok(self.git(&["diff", "--no-color", "--no-ext-diff", "--stat=100", &base]).cap(SUGGEST_STAT))?;
        let patch = self.ok(self
            .git(&["diff", "--no-color", "--no-ext-diff", "--no-textconv", "--minimal", &base])
            .cap(SUGGEST_PATCH))?;
        let new_files: Vec<&str> = porcelain
            .files
            .iter()
            .filter(|file| file.unstaged == Some(molf_proto::GitChange::Untracked))
            .map(|file| file.path.as_str())
            .take(40)
            .collect();
        let recent = self.git(&["log", "--no-merges", "-10", "--format=%s"]).run().ok().filter(Ran::ok);
        let recent = recent.map(|ran| ran.text()).unwrap_or_default();
        let prompt = suggest_prompt(
            porcelain.branch.as_deref(),
            &stat.text(),
            &String::from_utf8_lossy(&patch.stdout),
            patch.cut,
            &new_files,
            &recent,
        );
        let outside = std::env::temp_dir();
        let job = Job::new("claude", &outside, &self.env)
            .args([
                "-p",
                "--model",
                "haiku",
                "--output-format",
                "text",
                "--tools",
                "",
                "--disable-slash-commands",
                "--strict-mcp-config",
                "--no-session-persistence",
            ])
            .input(prompt.as_bytes())
            .timeout(SUGGEST)
            .cap(64 * 1024);
        match job.run() {
            Ok(ran) if ran.ok() => {
                let message = clean_message(&ran.text());
                if message.is_empty() { Err(failed("claude", &ran)) } else { Ok(message) }
            }
            Ok(ran) => Err(failed("claude", &ran)),
            Err(RunError::Missing) => Err(GitFailure::NoClaude),
            Err(RunError::TimedOut) => Err(ran_out(SUGGEST)),
            Err(RunError::Io(error)) => {
                Err(GitFailure::Command { program: "claude".into(), code: None, message: error.to_string() })
            }
        }
    }
}

/// A path the window names, as one inside the repository: relative, and
/// never up out of it.
fn inside(path: &str) -> Result<&str, GitFailure> {
    let ok = !path.is_empty()
        && Path::new(path)
            .components()
            .all(|component| matches!(component, Component::Normal(_)) || component == Component::CurDir);
    if ok { Ok(path) } else { Err(GitFailure::BadPath) }
}

/// At most `max` bytes, cut at a line's end.
fn cut(bytes: &[u8], max: usize) -> (String, bool) {
    if bytes.len() <= max {
        return (String::from_utf8_lossy(bytes).into_owned(), false);
    }
    let end = bytes[..max].iter().rposition(|b| *b == b'\n').map_or(max, |at| at + 1);
    (String::from_utf8_lossy(&bytes[..end]).into_owned(), true)
}

/// `feature/changes-panel` → `Changes panel`: what `gh pr create --fill`
/// gives a branch of several commits, a little friendlier.
fn title_from_branch(branch: &str) -> String {
    let last = branch.rsplit('/').next().unwrap_or(branch);
    let words = last.replace(['-', '_'], " ");
    let mut chars = words.trim().chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => branch.to_string(),
    }
}

fn suggest_prompt(
    branch: Option<&str>,
    stat: &str,
    patch: &str,
    patch_cut: bool,
    new_files: &[&str],
    recent: &str,
) -> String {
    let mut prompt = String::from(
        "Write a git commit message for the change below.\n\
         Rules: a subject line in the imperative mood, at most 72 characters, no trailing period; \
         then, only if the change needs it, a blank line and a short body of plain bullet points. \
         Follow the style of the recent subjects if they share one. \
         Reply with the message only: no preamble, no quotes, no code fences.\n\n",
    );
    if let Some(branch) = branch {
        prompt.push_str(&format!("Branch: {branch}\n\n"));
    }
    if !recent.trim().is_empty() {
        prompt.push_str(&format!("Recent subjects:\n{}\n\n", recent.trim()));
    }
    prompt.push_str(&format!("Stat:\n{}\n\n", stat.trim()));
    if !new_files.is_empty() {
        prompt.push_str(&format!("New files:\n{}\n\n", new_files.join("\n")));
    }
    let cut = if patch_cut { " (cut)" } else { "" };
    prompt.push_str(&format!("Start of the patch{cut}:\n{}\n", patch.trim_end()));
    prompt
}

/// What a model wraps a message in, taken off.
fn clean_message(text: &str) -> String {
    let text = text.trim();
    let text = text.strip_prefix("```").map_or(text, |rest| rest.split_once('\n').map_or("", |(_, body)| body));
    let text = text.strip_suffix("```").unwrap_or(text).trim();
    let text = text.strip_prefix('"').and_then(|t| t.strip_suffix('"')).unwrap_or(text);
    text.trim().to_string()
}

/// What the repository at `cwd` looks like now.
pub fn state(cwd: &Path, env: Env) -> GitState {
    match Repo::open(cwd, env).and_then(|repo| repo.status()) {
        Ok(status) => GitState::Repository(status),
        Err(GitFailure::NotARepository) => GitState::NotARepository,
        Err(failure) => GitState::Failed { failure },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_paths_inside_are_taken() {
        assert!(inside("src/a.rs").is_ok());
        assert!(inside("./a.rs").is_ok());
        for bad in ["", "/etc/passwd", "../x", "src/../../x"] {
            assert_eq!(inside(bad), Err(GitFailure::BadPath), "{bad}");
        }
    }

    #[test]
    fn a_long_diff_is_cut_at_a_line() {
        let (text, cut_off) = cut(b"one\ntwo\nthree\n", 10);
        assert_eq!((text.as_str(), cut_off), ("one\ntwo\n", true));
        assert_eq!(cut(b"one\n", 10), ("one\n".to_string(), false));
    }

    #[test]
    fn a_branch_name_reads_as_a_title() {
        assert_eq!(title_from_branch("feature/changes-panel"), "Changes panel");
        assert_eq!(title_from_branch("fix_typo"), "Fix typo");
        assert_eq!(title_from_branch("main"), "Main");
    }

    /// A host without `gh` or `claude` says which is missing, rather than
    /// that something failed.
    #[cfg(unix)]
    #[test]
    fn a_missing_gh_and_a_missing_claude_are_named() {
        use std::process::Command;
        let temp = tempfile::tempdir().unwrap();
        let sh = |dir: &Path, script: &str| {
            let ran = Command::new("sh").args(["-c", script]).current_dir(dir).output().unwrap();
            assert!(ran.status.success(), "{script}: {}", String::from_utf8_lossy(&ran.stderr));
            String::from_utf8_lossy(&ran.stdout).trim().to_string()
        };
        let root = temp.path();
        sh(root, "git init -q --bare -b main remote.git && git init -q -b main work");
        let work = root.join("work");
        sh(
            &work,
            "git config user.name T && git config user.email t@e.com && git config commit.gpgsign false \
             && echo a > a && git add a && git commit -q -m a && git remote add origin ../remote.git \
             && git push -q -u origin main && echo b > b",
        );
        // Only `git` on the PATH.
        let bin = root.join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::os::unix::fs::symlink(sh(root, "command -v git"), bin.join("git")).unwrap();
        let mut env: Env = std::env::vars_os().filter(|(name, _)| name != "PATH").collect();
        env.push(("PATH".into(), bin.into_os_string()));
        let repo = Repo::open(&work, env).unwrap();
        assert_eq!(repo.pr("Title", "", false), Err(GitFailure::NoGh));
        assert_eq!(repo.suggest(), Err(GitFailure::NoClaude));
    }

    #[test]
    fn a_wrapped_message_is_unwrapped() {
        assert_eq!(clean_message("```\nAdd x\n\n- y\n```\n"), "Add x\n\n- y");
        assert_eq!(clean_message("\"Add x\""), "Add x");
        assert_eq!(clean_message("  Add x  "), "Add x");
    }
}
