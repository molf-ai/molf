//! Sessions and the map they sit on (DM8, DM17, P29).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::path::WirePath;

/// A session's lasting identity (ST3). Random, so a state file rolled back
/// from a backup cannot hand a new session the id an old tab still points at;
/// below 2^53, so a JSON client keeps every bit. The number a person types at
/// the command line is `SessionInfo::ordinal`.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct SessionId(pub u64);

impl std::fmt::Display for SessionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:x}", self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Lifecycle {
    #[default]
    Running,
    /// The process ended on its own; its output is still in memory.
    Exited { code: i32 },
    /// The daemon went away under it. No process, no earlier output (D62).
    Interrupted,
    /// Stopped on purpose by `Shutdown`; does not come back by itself.
    Stopped,
    /// The folder is gone; nothing is started anywhere else (ST10).
    MissingCwd,
    Failed { reason: String },
    #[serde(other)]
    Unknown,
}

impl Lifecycle {
    pub fn is_running(&self) -> bool {
        matches!(self, Lifecycle::Running)
    }
}

/// P21. `Unknown` is the honest answer when the adapter gives no signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    Present,
    Working,
    Waiting,
    Done,
    #[default]
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AgentInfo {
    /// `claude`, `codex`.
    pub name: String,
    #[serde(default)]
    pub state: AgentState,
    /// What it waits for, as the adapter put it. Data, not a label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<String>,
    /// Whether the person has looked since the state last changed (P36).
    #[serde(default)]
    pub seen: bool,
}

/// "↗ project · branch": the session stands in another registered project
/// than the one it lives under (P7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Elsewhere {
    pub project: WirePath,
    pub project_name: String,
    #[serde(default)]
    pub branch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SessionInfo {
    pub id: SessionId,
    /// Small, per-run, for people and the command line. Not an identity.
    #[serde(default)]
    pub ordinal: u32,
    /// Grows with every new pty in this session.
    #[serde(default)]
    pub incarnation: u32,
    /// The name the ladder chose (P10): person > first prompt > folder.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub user_name: Option<String>,
    #[serde(default)]
    pub cwd: WirePath,
    /// Root of the project the session lives under on the map.
    #[serde(default)]
    pub home: Option<WirePath>,
    #[serde(default)]
    pub title: String,
    pub cols: u16,
    pub rows: u16,
    #[serde(default)]
    pub lifecycle: Lifecycle,
    /// Name of the process holding the terminal, when the daemon can see it.
    #[serde(default)]
    pub foreground: Option<String>,
    #[serde(default)]
    pub agent: Option<AgentInfo>,
    #[serde(default)]
    pub elsewhere: Option<Elsewhere>,
    /// Branch of the worktree the cwd stands in, from its metadata (G9).
    #[serde(default)]
    pub branch: Option<String>,
    /// True until the first screen of a process started after a daemon
    /// restart: what was here before is gone, and that is said, not hidden.
    #[serde(default)]
    pub history_lost: bool,
    /// Whether any interactive client shows it right now.
    #[serde(default)]
    pub attached: bool,
    /// Bytes the program has written into the pty. Diagnostic only.
    #[serde(default)]
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProjectInfo {
    pub root: WirePath,
    pub name: String,
    /// Index into the window's project palette; the daemon deals them out so
    /// every window agrees.
    #[serde(default)]
    pub color: u8,
    /// The folder is not there right now. The project stays (P2).
    #[serde(default)]
    pub missing: bool,
    #[serde(default)]
    pub branch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub struct MapSnapshot {
    /// In the order the person sees them.
    #[serde(default)]
    pub projects: Vec<ProjectInfo>,
}

/// Total rows of scrollable area, where the viewport starts, and how tall it
/// is. Zeroes mean "nothing to scroll".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Scrollbar {
    pub total: u64,
    pub offset: u64,
    pub len: u64,
}

impl Scrollbar {
    pub fn at_bottom(&self) -> bool {
        self.offset + self.len >= self.total
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
pub struct SessionMeta {
    pub session: SessionId,
    #[serde(default)]
    pub incarnation: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub bell: bool,
    /// The program turned mouse reporting on or off (T5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mouse: Option<bool>,
    /// Changes when absolute rows stop meaning what they meant: a resize, a
    /// clear, history pushed out at the top (T6). Legacy metadata form; new
    /// producers carry this with the cells in ScreenDelta.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_revision: Option<u64>,
}

fn is_false(value: &bool) -> bool {
    !*value
}
