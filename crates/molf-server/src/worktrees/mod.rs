//! Git worktrees made and removed on the host (D315, D317): what the
//! window's "New worktree" sheet offers, the worktree itself with the
//! `.env*` files and the setup's script, and a removal that loses nothing
//! the person did not agree to lose. `ctl worktree new` makes its
//! worktrees here too, through the same call.
//!
//! Every function runs `git` and waits for it: the connection calls them on
//! a thread of their own (`server/worktrees.rs`), never on the one that
//! carries keystrokes.

pub mod facts;
mod git;
pub mod setup;
#[cfg(test)]
mod tests;

use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use molf_proto::{
    MadeWorktree, NewWorktree, RemovedWorktree, RepoWorktrees, SessionId, SessionInfo, WirePath, Worktree,
    WorktreeBases, WorktreeFailure, WorktreeState, worktree::folder_for,
};

use git::{git, line, run, run_for, succeeds};

/// How many branches the sheet is offered to start from.
const BRANCHES: usize = 12;

/// How long a `git fetch` before a new branch may take: a remote that does
/// not answer leaves the branch on what was fetched before.
const FETCH: Duration = Duration::from_secs(30);

/// Git refused, in its words. Every refusal of these calls is a
/// [`WorktreeFailure`]: the connection sends it as `WorktreeRefused`.
fn git_failure(said: String) -> WorktreeFailure {
    WorktreeFailure::Git { said }
}

/// A path as the daemon names folders: canonical, as a session's is, so
/// that the window compares like with like.
fn canonical(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The main checkout of the repository `folder` is in: the first entry of
/// `git worktree list`, whichever worktree `folder` is.
pub fn main_checkout(folder: &Path) -> Result<PathBuf, WorktreeFailure> {
    let not_one = || WorktreeFailure::NotARepository { path: WirePath::new(folder) };
    let listed = run(git(folder).args(["worktree", "list", "--porcelain"])).map_err(|_| not_one())?;
    listed
        .lines()
        .find_map(|line| line.strip_prefix("worktree "))
        .map(|path| canonical(Path::new(path)))
        .ok_or_else(not_one)
}

/// `git worktree list --porcelain` read (D332): every worktree but a bare
/// repository's own entry, which is no checkout to work in. A record ends
/// at a blank line; `locked` and `prunable` may carry a reason after them.
pub(crate) fn parse_list(porcelain: &str) -> Vec<Worktree> {
    let mut worktrees = Vec::new();
    for record in porcelain.split("\n\n") {
        let mut path = None;
        let (mut branch, mut bare, mut locked, mut prunable) = (None, false, false, false);
        for line in record.lines() {
            let (key, value) = line.split_once(' ').unwrap_or((line, ""));
            match key {
                "worktree" => path = Some(value.to_string()),
                "branch" => branch = Some(value.strip_prefix("refs/heads/").unwrap_or(value).to_string()),
                "bare" => bare = true,
                "locked" => locked = true,
                "prunable" => prunable = true,
                _ => {}
            }
        }
        if let (Some(path), false) = (path, bare) {
            worktrees.push(Worktree { path: WirePath::new(path), branch, locked, prunable });
        }
    }
    worktrees
}

/// The worktrees of the repository `folder` is in, their folders canonical
/// as sessions' are; `None` outside a repository.
fn list(folder: &Path) -> Option<RepoWorktrees> {
    let listed = run(git(folder).args(["worktree", "list", "--porcelain"])).ok()?;
    let repo = listed.lines().find_map(|line| line.strip_prefix("worktree "))?;
    let mut worktrees = parse_list(&listed);
    for worktree in &mut worktrees {
        // A prunable one's folder is gone, and stays as git wrote it.
        if !worktree.prunable {
            worktree.path = WirePath::new(canonical(worktree.path.as_path()));
        }
    }
    Some(RepoWorktrees { folder: WirePath::new(folder), repo: WirePath::new(canonical(Path::new(repo))), worktrees })
}

/// `Worktrees`: the worktrees of the repository each folder is in. A
/// folder in none is left out; two folders of one repository each get
/// their answer.
pub fn lists(folders: &[WirePath]) -> Vec<RepoWorktrees> {
    folders.iter().filter_map(|folder| list(folder.as_path())).collect()
}

/// The branch the main checkout is on; `None` when detached.
fn checked_out(dir: &Path) -> Option<String> {
    line(git(dir).args(["symbolic-ref", "--quiet", "--short", "HEAD"]))
}

fn has_ref(main: &Path, name: &str) -> bool {
    succeeds(git(main).args(["show-ref", "--verify", "--quiet", name]))
}

/// What a new branch starts from by default: `origin/HEAD`'s branch; else
/// the remote's copy of the main checkout's branch; else that branch.
fn default_base(main: &Path) -> String {
    if let Some(remote_head) = line(git(main).args(["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"]))
    {
        return remote_head;
    }
    match checked_out(main) {
        Some(branch) if has_ref(main, &format!("refs/remotes/origin/{branch}")) => format!("origin/{branch}"),
        Some(branch) => branch,
        None => "HEAD".to_string(),
    }
}

/// The untracked `.env*` files of the main checkout, relative to it: what
/// a new worktree lacks and an app in it needs. Untracked folders are named
/// whole by git and never looked into — `node_modules` costs nothing.
fn env_files(main: &Path) -> Vec<String> {
    let Ok(listed) = run(git(main).args(["ls-files", "--others", "--directory", "-z"])) else { return Vec::new() };
    let mut files: Vec<String> = listed
        .split('\0')
        .filter(|path| !path.is_empty() && !path.ends_with('/'))
        .filter(|path| Path::new(path).file_name().is_some_and(|name| is_env_file(&name.to_string_lossy())))
        .filter(|path| main.join(path).is_file())
        .map(str::to_string)
        .collect();
    files.sort();
    files
}

/// A `.env*` file a new worktree wants: not a copy kept by hand
/// (`.env.bak-2026-08-26`, `.env.pre-x.bak`, `.env~`, `.env.orig`) — those
/// pile up in a main checkout and would only clutter every worktree (flof).
fn is_env_file(name: &str) -> bool {
    let kept = name.contains(".bak") || name.contains("backup") || name.ends_with('~') || name.ends_with(".orig");
    name.starts_with(".env") && !kept
}

/// `WorktreeBases`: what the sheet offers for the repository `folder` is in.
pub fn bases(folder: &Path) -> Result<WorktreeBases, WorktreeFailure> {
    let main = main_checkout(folder)?;
    let default = default_base(&main);
    let mut branches = vec![default.clone()];
    branches.extend(checked_out(&main));
    let recent = run(git(&main).args([
        "for-each-ref",
        "--sort=-committerdate",
        &format!("--count={BRANCHES}"),
        "--format=%(refname:short)",
        "refs/heads",
    ]))
    .unwrap_or_default();
    branches.extend(recent.lines().map(str::trim).filter(|b| !b.is_empty()).map(str::to_string));
    let mut seen = std::collections::HashSet::new();
    branches.retain(|branch| seen.insert(branch.clone()));
    branches.truncate(BRANCHES);
    Ok(WorktreeBases {
        setup: setup::find(&main).map(|(file, _)| file.to_string()),
        env_files: env_files(&main),
        repo: WirePath::new(main),
        default,
        branches,
    })
}

/// A remote-tracking `base` fetched from its remote, so a branch starts
/// from the remote's latest; a failure leaves what was fetched before and
/// only says so in the log.
fn fetch(main: &Path, base: &str) {
    let remotes = run(git(main).arg("remote")).unwrap_or_default();
    let Some((remote, branch)) =
        remotes.lines().map(str::trim).find_map(|remote| Some((remote, base.strip_prefix(remote)?.strip_prefix('/')?)))
    else {
        return;
    };
    if let Err(said) = run_for(git(main).args(["fetch", "--quiet", "--no-tags", remote, branch]), FETCH) {
        tracing::warn!(base, "fetch before a new worktree: {said}");
    }
}

/// `CreateWorktree`: `git worktree add`, the `.env*` files copied, the
/// setup's script written.
pub fn create(new: &NewWorktree) -> Result<MadeWorktree, WorktreeFailure> {
    let main = main_checkout(new.repo.as_path())?;
    let branch = new.branch.trim();
    if branch.is_empty() || !succeeds(git(&main).args(["check-ref-format", "--branch", branch])) {
        return Err(WorktreeFailure::BadBranch { branch: branch.to_string() });
    }
    let path = new.path.as_ref().map_or_else(|| folder_for(&main, branch), |path| path.as_path().to_path_buf());
    if path.exists() {
        return Err(WorktreeFailure::Exists { path: WirePath::new(path) });
    }
    let exists = has_ref(&main, &format!("refs/heads/{branch}"));
    let mut add = git(&main);
    add.args(["worktree", "add"]);
    if exists {
        add.arg(&path).arg(branch);
    } else {
        if let (true, Some(base)) = (new.fetch, &new.base) {
            fetch(&main, base);
        }
        // Not tracking its base: `origin/main` is where it starts, not
        // where it goes, and "commits not pushed" should not count against
        // it.
        add.args(["--no-track", "-b", branch]).arg(&path);
        add.args(new.base.as_deref());
    }
    run(&mut add).map_err(git_failure)?;
    let path = canonical(&path);
    let copied = if new.copy_env { copy_env(&main, &path) } else { Vec::new() };
    let setup = new
        .setup
        .then(|| line(git(&path).args(["rev-parse", "--absolute-git-dir"])))
        .flatten()
        .and_then(|git_dir| setup::write(&main, &path, Path::new(&git_dir)));
    tracing::info!(path = %path.display(), branch, new_branch = !exists, copied = copied.len(), "worktree made");
    Ok(MadeWorktree {
        path: WirePath::new(path),
        branch: branch.to_string(),
        repo: WirePath::new(main),
        new_branch: !exists,
        copied,
        setup: setup.map(WirePath::new),
    })
}

/// The main checkout's `.env*` files into `worktree`, none over a file it
/// has. A file that cannot be copied is left out and logged: the worktree
/// is there already, and the person sees which came.
fn copy_env(main: &Path, worktree: &Path) -> Vec<String> {
    let mut copied = Vec::new();
    for file in env_files(main) {
        let to = worktree.join(&file);
        if to.exists() {
            continue;
        }
        let made = to.parent().map_or(Ok(()), fs::create_dir_all).and_then(|()| fs::copy(main.join(&file), &to));
        match made {
            Ok(_) => copied.push(file),
            Err(error) => tracing::warn!(file, "not copied into the worktree: {error}"),
        }
    }
    copied
}

/// The sessions of `sessions` working in the worktree at `path`: their
/// folder inside it.
pub fn sessions_in<'a>(path: &Path, sessions: impl IntoIterator<Item = &'a SessionInfo>) -> Vec<(SessionId, u32)> {
    sessions
        .into_iter()
        .filter(|info| {
            let in_repo = info.repo.as_ref().is_some_and(|repo| repo.worktree.as_path() == path);
            in_repo || info.cwd.as_path().starts_with(path)
        })
        .map(|info| (info.id, info.incarnation))
        .collect()
}

/// What a branch is merged into when it is merged (D317): the repository's
/// default branch and the main checkout's. The one rule behind
/// `WorktreeState::merged` and `WorktreeFacts::merged` (D351).
struct Targets {
    default: String,
    ours: Option<String>,
}

impl Targets {
    fn of(main: &Path) -> Self {
        Self { default: default_base(main), ours: checked_out(main) }
    }

    /// The default branch itself is what others are merged into, not a
    /// branch to clean up.
    fn is_one(&self, branch: &str) -> bool {
        Some(branch) == self.default.strip_prefix("origin/")
            || Some(branch) == self.ours.as_deref()
            || branch == self.default
    }

    fn all(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.default.as_str()).chain(self.ours.as_deref())
    }
}

/// Whether `branch` is in the repository's default branch or in the main
/// checkout's: its commits are not lost with it.
fn merged(main: &Path, branch: &str) -> bool {
    let targets = Targets::of(main);
    !targets.is_one(branch)
        && targets.all().any(|target| succeeds(git(main).args(["merge-base", "--is-ancestor", branch, target])))
}

/// `WorktreeState`: what removing the worktree at `path` would lose.
pub fn state(path: &Path, sessions: Vec<SessionId>) -> Result<WorktreeState, WorktreeFailure> {
    let main = main_checkout(path)?;
    let top = run(git(path).args(["rev-parse", "--show-toplevel"])).map_err(git_failure)?;
    let path = canonical(Path::new(top.trim()));
    let branch = checked_out(&path);
    let head = line(git(&path).args(["rev-parse", "HEAD"])).unwrap_or_default();
    let status = run(git(&path).args(["status", "--porcelain"])).map_err(git_failure)?;
    let changes = status.lines().filter(|line| !line.is_empty()).count() as u32;
    let remotes = run(git(&main).arg("remote")).unwrap_or_default();
    let unpushed = (!remotes.trim().is_empty())
        .then(|| line(git(&path).args(["rev-list", "--count", "HEAD", "--not", "--remotes"])))
        .flatten()
        .and_then(|count| count.parse().ok());
    let is_main = path == main;
    let merged = !is_main && branch.as_deref().is_some_and(|branch| merged(&main, branch));
    Ok(WorktreeState {
        path: WirePath::new(path),
        repo: WirePath::new(main),
        branch,
        head,
        changes,
        unpushed,
        merged,
        sessions,
        main: is_main,
    })
}

/// `RemoveWorktree`: `stop` ends the worktree's sessions — after every
/// refusal that can be known beforehand, so a refused removal stops
/// nothing — then `git worktree remove`, then the branch when merged.
pub fn remove(
    path: &Path,
    discard: bool,
    sessions: Vec<(SessionId, u32)>,
    stop: impl FnOnce(&[(SessionId, u32)]),
) -> Result<RemovedWorktree, WorktreeFailure> {
    let state = state(path, sessions.iter().map(|(id, _)| *id).collect())?;
    if state.main {
        return Err(WorktreeFailure::Main);
    }
    if state.changes > 0 && !discard {
        return Err(WorktreeFailure::Dirty { changes: state.changes });
    }
    let main = state.repo.as_path().to_path_buf();
    stop(&sessions);
    let mut remove = git(&main);
    remove.args(["worktree", "remove"]);
    if discard {
        remove.arg("--force");
    }
    run(remove.arg(state.path.as_path())).map_err(git_failure)?;
    // Deleted only when merged, and never a branch another checkout is on:
    // git refuses that, and the refusal means "kept".
    let branch_deleted = state.merged
        && state.branch.as_deref().is_some_and(|branch| succeeds(git(&main).args(["branch", "-D", branch])));
    tracing::info!(path = %state.path.display(), branch_deleted, stopped = sessions.len(), "worktree removed");
    Ok(RemovedWorktree {
        path: state.path,
        repo: state.repo,
        branch: state.branch,
        head: state.head,
        branch_deleted,
        stopped: sessions.into_iter().map(|(id, _)| id).collect(),
    })
}
