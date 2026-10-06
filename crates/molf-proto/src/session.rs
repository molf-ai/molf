//! Sessions and what the list shows of them (DM6, S1).

use serde::{Deserialize, Serialize};

use crate::path::WirePath;

/// A session's lasting identity (ST3). Random, so a state file rolled back
/// from a backup cannot hand a new session the id an old tab still points at;
/// below 2^53, so a JSON client keeps every bit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SessionId(pub u64);

impl std::fmt::Display for SessionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:x}", self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Lifecycle {
    #[default]
    Running,
    /// The folder is gone; nothing is started anywhere else (DM13). Waits
    /// for Retry or another folder (`RestartSession`).
    MissingCwd,
    /// The process could not be started at all.
    Failed { reason: String },
}

impl Lifecycle {
    pub fn is_running(&self) -> bool {
        matches!(self, Lifecycle::Running)
    }
}

/// P21. `Unknown` is the honest answer when the adapter gives no signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    Present,
    Working,
    Waiting,
    Done,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentInfo {
    /// `claude`, `codex`.
    pub name: String,
    pub state: AgentState,
    /// What it waits for, as the adapter put it. Data, not a label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<String>,
    /// Whether the person has looked since the state last changed (P36).
    pub seen: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<Ask>,
    /// Seconds since the Unix epoch, on the daemon's clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
    /// The run reports through molf's plugin, so it can be shown as a chat
    /// (D200).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chat: bool,
}

/// What the agent sent: never log it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ask {
    Edit(String),
    Run(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: SessionId,
    /// Grows with every new pty in this session.
    pub incarnation: u32,
    /// The name the ladder chose (S4): person > first prompt > folder.
    pub name: String,
    #[serde(default)]
    pub user_name: Option<String>,
    pub cwd: WirePath,
    pub title: String,
    pub cols: u16,
    pub rows: u16,
    pub lifecycle: Lifecycle,
    #[serde(default)]
    pub agent: Option<AgentInfo>,
    /// The daemon brought this session back from its state file: what was
    /// on the screen before went with the daemon that held it, and the clean
    /// shell says so rather than pass for the same terminal (DM13). It holds
    /// for the whole run of this daemon — nothing the new shell prints brings
    /// the old output back — so nothing clears it.
    pub history_lost: bool,
    /// Pinned by the person (D115): at the top of the list, and closing its
    /// tab hides it instead of ending it.
    #[serde(default)]
    pub pinned: bool,
    /// What resumes the agent conversation that ran here before the machine
    /// restarted: its command line, offered while no agent runs here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<String>,
    /// What the program says of its own progress (OSC 9;4), as Ghostty shows
    /// it under the title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<Progress>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    pub state: ProgressState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgressState {
    Normal,
    Error,
    Indeterminate,
    Paused,
}

/// Total rows of scrollable area, where the viewport starts, and how tall it
/// is. Zeroes mean "nothing to scroll".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SessionMeta {
    pub session: SessionId,
    pub incarnation: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub bell: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}
