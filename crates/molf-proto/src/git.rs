//! Git on the wire (PR18, PR19, G).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{error::CallError, path::WirePath, session::SessionId};

/// What the Source Control list follows (G10): the nearest worktree to a
/// session's cwd or to a document's path, plus explicit pins. Never a search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum GitContextSource {
    Session { session: SessionId },
    Path { path: WirePath },
    /// An empty window: only the pins.
    None,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GitRootState {
    Ready,
    Missing,
    Inaccessible,
    NotRepository,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitRootInfo {
    pub root: WirePath,
    /// Names this worktree of this repository. A folder that was deleted and
    /// recreated as another repository has another identity, and an action
    /// aimed at the old one is `stale` (G2).
    #[serde(default)]
    pub identity: String,
    #[serde(default)]
    pub branch: Option<String>,
    pub state: GitRootState,
    /// Came from the context source rather than from a pin.
    #[serde(default)]
    pub automatic: bool,
    #[serde(default)]
    pub pinned: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GitChange {
    #[default]
    Unmodified,
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Untracked,
    Ignored,
    Unmerged,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitEntry {
    pub path: WirePath,
    /// The name it had before, for a rename or a copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orig_path: Option<WirePath>,
    /// HEAD → index. Anything but `Unmodified` puts the file under Staged.
    #[serde(default)]
    pub index: GitChange,
    /// index → working tree. Anything but `Unmodified` puts it under Changes.
    #[serde(default)]
    pub worktree: GitChange,
    #[serde(default)]
    pub conflicted: bool,
}

impl GitEntry {
    pub fn is_staged(&self) -> bool {
        !self.conflicted && !matches!(self.index, GitChange::Unmodified | GitChange::Untracked | GitChange::Ignored)
    }

    pub fn is_changed(&self) -> bool {
        self.conflicted || !matches!(self.worktree, GitChange::Unmodified | GitChange::Ignored)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Freshness {
    /// Nothing has been read yet.
    #[default]
    Loading,
    Fresh,
    /// What is shown may be behind; a re-read is due or under way.
    Stale,
    /// The last read failed. What is shown is the last good answer, and an
    /// error never looks like a clean tree (G3).
    Error,
    #[serde(other)]
    Unknown,
}

/// How changes are noticed right now (A19, G3). Shown next to the refresh
/// state so polling is never mistaken for live.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Observation {
    #[default]
    Native,
    Polling {
        /// `configured`, `backend_unavailable`, `coverage_lost`.
        reason: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub struct GitStatusInfo {
    pub root: WirePath,
    #[serde(default)]
    pub identity: String,
    /// Grows whenever the entries, the branch or the versions below change.
    /// What `GitStage` from the list is checked against (G4).
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub freshness: Freshness,
    #[serde(default)]
    pub observation: Observation,
    #[serde(default)]
    pub branch: Option<String>,
    /// The commit HEAD resolves to; `None` on an unborn branch.
    #[serde(default)]
    pub head: Option<String>,
    #[serde(default)]
    pub detached: bool,
    /// A version of the index file: what `GitCommit` names as expected.
    #[serde(default)]
    pub index_version: String,
    /// A merge, rebase or cherry-pick is under way. Mutations are refused.
    #[serde(default)]
    pub in_progress: Option<String>,
    #[serde(default)]
    pub entries: Vec<GitEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<CallError>,
}

/// What a Stage or Unstage was pressed against (G4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "against", rename_all = "snake_case")]
pub enum GitStageExpectation {
    /// From the list: the status the person was looking at.
    Status { revision: u64 },
    /// From a diff tab: exactly the revision of the document on screen.
    Document { document: u64, revision: u64 },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum GitOutcome {
    Running,
    Succeeded {
        /// The commit that now exists, read back after hooks had their say.
        #[serde(default)]
        commit: Option<String>,
    },
    Failed { error: CallError },
    Cancelled,
    /// Whether it took effect cannot be established. Never retried by itself.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GitOperationKind {
    Stage,
    Unstage,
    Commit,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitOperation {
    pub operation_id: String,
    pub root: WirePath,
    pub kind: GitOperationKind,
    pub outcome: GitOutcome,
}
