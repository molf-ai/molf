//! Sessions and what the list shows of them (DM6, S1).

use serde::{Deserialize, Serialize};

use crate::path::WirePath;

/// A session's identity for the life of its daemon. Random, so a tab in
/// `windows.json` left from an earlier daemon cannot bind to a new session
/// that happens to get its number (D216); below 2^53, so a JSON client keeps
/// every bit.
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
    /// The process could not be started at all.
    Failed { reason: String },
    /// The process ended, but queued messages keep the session visible.
    Ended,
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
    /// Background shells reported by the agent's live footer (D455).
    #[serde(default)]
    pub background: u16,
    /// What it waits for, as the adapter put it. Data, not a label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<String>,
    /// Whether the person has looked since the state last changed (P36).
    pub seen: bool,
}

impl AgentInfo {
    pub fn working_in_background(&self) -> bool {
        self.background > 0 && matches!(self.state, AgentState::Done | AgentState::Present)
    }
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
    /// Pinned by the person (D115): closing its tab hides it instead of
    /// ending it. The window's list no longer shows it apart (D290).
    #[serde(default)]
    pub pinned: bool,
    /// The repository its folder is in, if any (spec/sessions.md S12): what
    /// the list files it under when no project of the person's holds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<Box<Repo>>,
    /// The TCP ports its processes listen on, lowest first (D330): what a
    /// window opens in a browser, forwarded over its `ssh` from another
    /// host (D331). Ports the kernel picked — a server bound to port 0 —
    /// are left out: nobody types them into a browser. `None` for none;
    /// boxed as `repo` is, since every message carrying a `SessionInfo`
    /// grows with it ([`ports`](Self::ports) reads it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ports: Option<Box<Vec<u16>>>,
    /// Attribution of the same ports (D420). Kept separate so older windows
    /// can still read the numeric `ports` list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_details: Option<Box<Vec<ListeningPort>>>,
    /// Messages waiting for a hook-confirmed idle turn (D421), in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queued: Vec<QueuedMessage>,
    /// First meaningful line of Claude Code's last assistant text (D423).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reply: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListeningPort {
    pub port: u16,
    /// Found by cwd after ancestry and kernel session found no owner.
    #[serde(default)]
    pub detached: bool,
}

/// Why `StopPort` stopped nothing, or not all of it (D432). Typed, so the
/// window picks its own words; what the system said is quoted as it said
/// it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum PortFailure {
    /// Nothing of the session listens on the port now: it stopped
    /// meanwhile, or what listens is another session's or nobody's.
    NotListening,
    /// What listens is the session's own program, its agent, the daemon or
    /// something they run under: stopping it is stopping the session.
    OwnProcess,
    /// The system refused the signal: its words.
    Signal { message: String },
    /// Still listening after SIGKILL.
    Survived,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedMessage {
    pub id: u64,
    pub preview: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub delivery_failed: bool,
}

impl SessionInfo {
    /// The ports it listens on, lowest first; empty for none.
    pub fn ports(&self) -> &[u16] {
        self.ports.as_deref().map_or(&[], Vec::as_slice)
    }
}

/// A repository as the daemon found it from a folder, by its files alone
/// (S12, D290).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repo {
    /// The repository's own folder — its main checkout's. Every worktree of
    /// one repository names the same one.
    pub root: WirePath,
    /// The checkout the folder is in: `root`, or a linked worktree.
    pub worktree: WirePath,
    /// The branch that checkout is on; none when it is detached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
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
