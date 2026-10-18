//! A session's repository, for the Changes panel (D300).
//!
//! Git runs on the session's host, in the session's folder, with the
//! session's environment: a repository never travels to the window. What
//! travels is what it looks like (`GitStatus`), one file's diff at a time,
//! and the outcome of a commit, a push or a pull request.

use serde::{Deserialize, Serialize};

use crate::path::WirePath;

/// The most a diff carries; the rest is cut at a line's end (D301). A file
/// this large is read in an editor, not in a panel beside a terminal.
pub const MAX_DIFF_BYTES: usize = 512 * 1024;

/// The most files a status lists; `GitStatus::truncated` says there were
/// more. An unignored build folder must not make every poll megabytes.
pub const MAX_STATUS_FILES: usize = 1000;

/// What a session's folder is to git, as of one look.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum GitState {
    Repository(GitStatus),
    /// The folder is in no repository: nothing to show, nothing to do.
    NotARepository,
    /// Git could not be asked: missing on the host, too slow, broken.
    Failed {
        failure: GitFailure,
    },
}

impl GitState {
    pub fn status(&self) -> Option<&GitStatus> {
        match self {
            GitState::Repository(status) => Some(status),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitStatus {
    /// The repository's top folder — of its worktree, for a linked one — on
    /// the session's host.
    pub root: WirePath,
    /// The branch checked out; `None` when HEAD is detached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// HEAD's commit, abbreviated; `None` before the first commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// What the branch tracks, `origin/main`; `None` when nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    /// Commits HEAD has that the upstream lacks, and the other way round;
    /// both 0 without an upstream.
    pub ahead: u32,
    pub behind: u32,
    /// Whether the repository has a remote at all: without one nothing is
    /// pushed and no pull request is opened.
    pub remote: bool,
    /// Every changed file, in git's order (by path), at most
    /// [`MAX_STATUS_FILES`].
    pub files: Vec<GitFile>,
    /// More files changed than `files` lists.
    pub truncated: bool,
}

impl GitStatus {
    /// Lines added and removed over every listed file whose lines are
    /// counted. Held at the most a `u32` says: a repository of generated
    /// files adds up past it, and a sum that overflows panics in a debug
    /// build — in a frame of the window, which then aborts.
    pub fn totals(&self) -> (u32, u32) {
        self.files
            .iter()
            .filter_map(|file| file.lines)
            .fold((0, 0), |(a, r), (fa, fr): (u32, u32)| (a.saturating_add(fa), r.saturating_add(fr)))
    }

    pub fn is_clean(&self) -> bool {
        self.files.is_empty()
    }

    /// Whether anything is staged: a commit of only what is staged would
    /// not be empty.
    pub fn has_staged(&self) -> bool {
        self.files.iter().any(|file| file.staged.is_some() && file.staged != Some(GitChange::Conflicted))
    }

    /// Whether anything is changed and not staged, untracked files included.
    pub fn has_unstaged(&self) -> bool {
        self.files.iter().any(|file| file.unstaged.is_some())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitFile {
    /// From the repository's top, `/`-separated, as git names it.
    pub path: String,
    /// Where a renamed or copied file came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// The index against HEAD: `X` of `git status`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged: Option<GitChange>,
    /// The working tree against the index: `Y` of `git status`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unstaged: Option<GitChange>,
    /// Lines added and removed against HEAD, staged and not together — what
    /// a commit of everything would carry. `None` for a binary file, or an
    /// untracked one too large to count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<(u32, u32)>,
}

impl GitFile {
    /// The change a list shows for the file: a conflict over anything, the
    /// working tree's over the index's.
    pub fn change(&self) -> GitChange {
        match (self.staged, self.unstaged) {
            (Some(GitChange::Conflicted), _) | (_, Some(GitChange::Conflicted)) => GitChange::Conflicted,
            (Some(GitChange::Added), _) => GitChange::Added,
            (Some(GitChange::Renamed), _) => GitChange::Renamed,
            (Some(GitChange::Copied), _) => GitChange::Copied,
            (_, Some(change)) => change,
            (Some(change), None) => change,
            (None, None) => GitChange::Modified,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitChange {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    /// A file became a link or the other way round.
    TypeChanged,
    Untracked,
    /// Unmerged: a merge, rebase or cherry-pick stopped on it.
    Conflicted,
}

/// One file's diff against HEAD.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitDiff {
    pub path: String,
    /// Unified, as git prints it with `a/` and `b/` prefixes and three lines
    /// of context; empty when the file no longer differs.
    pub text: String,
    /// Cut at [`MAX_DIFF_BYTES`], at a line's end.
    pub truncated: bool,
    /// Git calls the file binary: there are no lines to show.
    pub binary: bool,
}

/// Why a git call did nothing, or not all of it (D302). Typed, so the window
/// picks its own words; what a program said is quoted as it said it, with
/// credentials in URLs blanked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum GitFailure {
    /// `git` is not on the host's `PATH`.
    NoGit,
    /// The folder is in no repository.
    NotARepository,
    /// Nothing to commit: no change at all, or none staged for a commit of
    /// what is staged.
    NothingToCommit,
    /// A commit or a pull request without words.
    EmptyMessage,
    /// HEAD is on no branch: nothing to push, no pull request to open.
    Detached,
    /// The repository has no remote to push to.
    NoRemote,
    /// A pull request for a branch that has not been pushed.
    NotPushed,
    /// The remote turned the push away — behind it, a protected branch, a
    /// hook: its words.
    Rejected { message: String },
    /// `gh` is not on the host's `PATH`.
    NoGh,
    /// `gh` is there and not logged in to the repository's host.
    GhNotAuthenticated { message: String },
    /// `claude` is not on the host's `PATH`.
    NoClaude,
    /// A path outside the repository, or not a relative one.
    BadPath,
    /// Ran longer than `seconds` and was stopped, with everything it started.
    TimedOut { seconds: u32 },
    /// The program ran and failed: its exit code (`None`: killed by a
    /// signal) and the end of what it printed.
    Command {
        program: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<i32>,
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(staged: Option<GitChange>, unstaged: Option<GitChange>) -> GitFile {
        GitFile { path: "a".into(), staged, unstaged, ..GitFile::default() }
    }

    #[test]
    fn a_file_shows_its_most_telling_change() {
        use GitChange::*;
        assert_eq!(file(Some(Added), Some(Modified)).change(), Added, "new, then edited: still new");
        assert_eq!(file(Some(Modified), Some(Deleted)).change(), Deleted);
        assert_eq!(file(None, Some(Untracked)).change(), Untracked);
        assert_eq!(file(Some(Conflicted), Some(Conflicted)).change(), Conflicted);
        assert_eq!(file(Some(Renamed), None).change(), Renamed);
    }

    #[test]
    fn totals_skip_what_has_no_lines() {
        let status = GitStatus {
            files: vec![
                GitFile { lines: Some((3, 1)), ..file(None, Some(GitChange::Modified)) },
                GitFile { lines: None, ..file(None, Some(GitChange::Modified)) },
                GitFile { lines: Some((10, 0)), ..file(None, Some(GitChange::Untracked)) },
            ],
            ..GitStatus::default()
        };
        assert_eq!(status.totals(), (13, 1));
        assert!(status.has_unstaged() && !status.has_staged());
    }

    #[test]
    fn totals_past_what_a_u32_holds_stay_at_its_most() {
        let huge = GitFile { lines: Some((u32::MAX - 1, 3)), ..file(None, Some(GitChange::Untracked)) };
        let status = GitStatus { files: vec![huge.clone(), huge], ..GitStatus::default() };
        assert_eq!(status.totals(), (u32::MAX, 6));
    }
}
