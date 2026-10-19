//! Git worktrees made and removed by the daemon of their host (D315,
//! D317): what the window's "New worktree" sheet asks before it shows, what
//! it asks the daemon to make, and what "Remove worktree…" learns before it
//! asks the person and after it is done. All git and file work runs on the
//! host, where the repository is: the window a network away only says what
//! it wants.
//!
//! The two names below are shared on purpose: the sheet shows the folder
//! the daemon is going to make before it asks for it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{SessionId, WirePath};

/// What a new worktree of one repository can start from, and what comes
/// with it — the answer to `WorktreeBases`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeBases {
    /// The repository's main checkout: what every worktree of it names.
    pub repo: WirePath,
    /// What a new branch starts from unless the person picks another: the
    /// remote's default branch (`origin/main`) when the repository has
    /// one, else the branch of the main checkout.
    pub default: String,
    /// Branches to start from, `default` first, then the main checkout's,
    /// then the local ones last committed to. A handful, not all.
    pub branches: Vec<String>,
    /// Which file of the repository says how a new worktree is set up —
    /// `.flof/setup.sh` or Orca's `orca.yaml` — when one does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<String>,
    /// The `.env*` files of the main checkout git does not track: what
    /// "Copy .env files" copies, relative to the checkout.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env_files: Vec<String>,
}

/// `CreateWorktree`: a worktree of the repository `repo` is in, on
/// `branch` — checked out when it exists, made from `base` when it does
/// not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewWorktree {
    /// A folder of the repository: its main checkout or any worktree of it.
    pub repo: WirePath,
    pub branch: String,
    /// What a new branch starts from; `None` is the main checkout's `HEAD`.
    /// Not looked at when `branch` exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// Where it goes; `None` is beside the main checkout ([`folder_for`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<WirePath>,
    /// `git fetch` the remote `base` is on before branching from it, so a
    /// new branch starts from what the remote has now; a fetch that fails
    /// leaves what was fetched before.
    #[serde(default, skip_serializing_if = "is_false")]
    pub fetch: bool,
    /// Copy the untracked `.env*` files of the main checkout into it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub copy_env: bool,
    /// Prepare the repository's setup to run in it (`MadeWorktree::setup`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub setup: bool,
}

/// The answer to `CreateWorktree`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MadeWorktree {
    pub path: WirePath,
    pub branch: String,
    /// The main checkout it belongs to.
    pub repo: WirePath,
    /// The branch was made for it, rather than checked out.
    pub new_branch: bool,
    /// The `.env*` files copied into it, relative to it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub copied: Vec<String>,
    /// A script that runs the repository's setup in the worktree, with the
    /// variables Orca's setup has (`ORCA_ROOT_PATH`, …): what the window
    /// runs in the worktree's terminal before the agent. Kept in the
    /// worktree's own git directory, so it goes when the worktree goes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<WirePath>,
}

/// The answer to `WorktreeState`: what removing the worktree would lose
/// and stop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeState {
    pub path: WirePath,
    /// The main checkout it belongs to.
    pub repo: WirePath,
    /// Its branch; none when its `HEAD` is detached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The commit it is at.
    pub head: String,
    /// Paths with changes not committed, untracked ones included.
    pub changes: u32,
    /// Commits of it no remote has; `None` for a repository without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unpushed: Option<u32>,
    /// Its branch is in the repository's default branch: removing the
    /// worktree deletes the branch too. A branch that is not stays.
    pub merged: bool,
    /// The sessions of this daemon working in it: removing stops them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sessions: Vec<SessionId>,
    /// It is the main checkout, which is not removed.
    #[serde(default, skip_serializing_if = "is_false")]
    pub main: bool,
}

/// `RemoveWorktree`: its sessions stopped, the worktree removed, and its
/// branch deleted when it is merged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveWorktree {
    pub path: WirePath,
    /// Remove it although it has changes not committed: they are lost.
    /// Without it such a worktree is refused (`WorktreeFailure::Dirty`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub discard: bool,
}

/// The answer to `RemoveWorktree`: enough to make it again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovedWorktree {
    pub path: WirePath,
    pub repo: WirePath,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The commit it was at: what an undo makes it again from.
    pub head: String,
    /// The branch went with it, being merged; otherwise it is kept.
    pub branch_deleted: bool,
    /// The sessions stopped with it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stopped: Vec<SessionId>,
}

/// One worktree of a repository as `git worktree list` says it (D332):
/// what the list shows under its project, whether sessions work in it or
/// not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Worktree {
    pub path: WirePath,
    /// Its branch; none when its `HEAD` is detached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Locked against `git worktree prune` (`git worktree lock`): a tool's
    /// own, kept for it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub locked: bool,
    /// Its folder is gone: `git worktree prune` would forget it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub prunable: bool,
}

/// The worktrees of the repository one folder is in: an answer to
/// `Worktrees` per folder asked that is in one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoWorktrees {
    /// The folder as it was asked about.
    pub folder: WirePath,
    /// The repository's main checkout.
    pub repo: WirePath,
    /// Every worktree of it, the main checkout first, in git's order.
    pub worktrees: Vec<Worktree>,
}

/// What a host knows of the worktrees of one repository (D351): the
/// answer to `WorktreeFacts`, for the window's card on a worktree's line
/// and its sheet of old worktrees to clean up. Every fact git did not give
/// in time is `None`, and nothing unknown is taken as good news.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoFacts {
    /// The repository's main checkout.
    pub repo: WirePath,
    /// What a branch is merged into to count as merged: the remote's
    /// default branch (`origin/main`), else the main checkout's.
    pub default: String,
    /// The repository has a remote: without one, `unpushed` says nothing.
    pub remotes: bool,
    /// Those asked for, or every one, in git's order.
    pub worktrees: Vec<WorktreeFacts>,
}

/// One worktree as its host sees it now (D351).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeFacts {
    pub path: WirePath,
    /// Its branch; none when its `HEAD` is detached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The main checkout, which is never cleaned up.
    #[serde(default, skip_serializing_if = "is_false")]
    pub main: bool,
    /// When its last commit was made, in seconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committed: Option<u64>,
    /// That commit's subject: the person's words, data, not ours to
    /// translate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// Its branch is in `default` or in the main checkout's branch: the
    /// rule `WorktreeState::merged` has.
    #[serde(default, skip_serializing_if = "is_false")]
    pub merged: bool,
    /// The branch it tracks, when it tracks one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<Upstream>,
    /// Commits of it no remote has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unpushed: Option<u32>,
    /// Paths with changes not committed, untracked ones included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<u32>,
    /// Sessions of this daemon working in it now.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub sessions: u32,
    /// When anything last touched it — a commit, a checkout, the index, a
    /// conversation of Claude Code there — in seconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<u64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub locked: bool,
    /// Its folder is gone: `git worktree prune` would forget it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub prunable: bool,
}

/// The branch a worktree's branch tracks, and how the two stand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Upstream {
    /// `origin/feed-sound`.
    pub name: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ahead: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub behind: u32,
    /// It is gone from the remote: often a branch merged by squash and
    /// deleted there.
    #[serde(default, skip_serializing_if = "is_false")]
    pub gone: bool,
}

/// Why a worktree call did nothing, typed so the window picks its own
/// words (PR8) — the answer `WorktreeRefused`. A result of its own rather
/// than a field of `ErrorDetails`: every call's error would carry its room.
/// What git said is quoted data, not ours to translate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum WorktreeFailure {
    /// The folder is in no git repository.
    NotARepository { path: WirePath },
    /// The folder a new worktree would go to is taken.
    Exists { path: WirePath },
    /// Not a name git takes for a branch.
    BadBranch { branch: String },
    /// It is the repository's main checkout.
    Main,
    /// Changes not committed, and `discard` was not given.
    Dirty { changes: u32 },
    /// Git refused, in its own words.
    Git { said: String },
}

/// The folder a worktree of `branch` gets: beside the main checkout, named
/// after it and the branch — `golove-frontend-feed-sound` — as the owner's
/// own worktrees are. A `/` in a branch would make a folder in a folder.
pub fn folder_for(repo: &Path, branch: &str) -> PathBuf {
    let name = repo.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let branch: String = branch.chars().map(|c| if c == '/' || c == '\\' { '-' } else { c }).collect();
    repo.with_file_name(format!("{name}-{branch}"))
}

/// A task's name as a branch: lower case, words joined by `-`, a `/` kept
/// for `feat/…`. "Fix feed sound" is `fix-feed-sound`. Letters of any
/// script stay: git and the file systems take them. Empty when nothing of
/// the name is a letter or a digit.
pub fn slug(name: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    for part in name.split('/') {
        let mut word = String::new();
        for c in part.trim().chars() {
            if c.is_alphanumeric() || c == '.' || c == '_' {
                word.extend(c.to_lowercase());
            } else if !word.is_empty() && !word.ends_with('-') {
                word.push('-');
            }
        }
        // Git refuses a component that starts with `.` or ends in `.lock`.
        let word = word.trim_matches(['-', '.']).trim_end_matches(".lock").to_string();
        if !word.is_empty() {
            parts.push(word);
        }
    }
    parts.join("/")
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worktree_lies_beside_its_repository() {
        let repo = Path::new("/home/u/Git/golove-frontend");
        assert_eq!(folder_for(repo, "feed-sound"), Path::new("/home/u/Git/golove-frontend-feed-sound"));
        assert_eq!(folder_for(repo, "feat/x"), Path::new("/home/u/Git/golove-frontend-feat-x"));
    }

    #[test]
    fn a_task_name_becomes_a_branch() {
        assert_eq!(slug("Fix feed sound"), "fix-feed-sound");
        assert_eq!(slug("  feat/Feed  Sound!! "), "feat/feed-sound");
        assert_eq!(slug("i18n: import, revert"), "i18n-import-revert");
        assert_eq!(slug("Починить звук"), "починить-звук", "any script");
        assert_eq!(slug("v1.2 hotfix"), "v1.2-hotfix");
        assert_eq!(slug(".hidden.lock"), "hidden");
        assert_eq!(slug("//"), "");
        assert_eq!(slug("!!!"), "");
    }
}
