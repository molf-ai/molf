//! Sessions and what the list shows of them.

use serde::{Deserialize, Serialize};

use crate::path::WirePath;

/// A session's identity for the life of its daemon. Random, so a tab in
/// `windows.json` left from an earlier daemon cannot bind to a new session
/// that happens to get its number; below 2^53, so a JSON client keeps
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
}

impl Lifecycle {
    pub fn is_running(&self) -> bool {
        matches!(self, Lifecycle::Running)
    }
}

/// An agent's state, as the program reports it (OSC 7501): `Present` is at
/// rest, `Failed` is a turn that ended in an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    Present,
    Working,
    Waiting,
    Done,
    Failed,
}

/// What a waiting agent needs: the protocol's `kind`. A client names it from
/// its catalogue; the daemon sends a kind it does not know as none, since a client would reject an unknown variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentNeed {
    Permission,
    Question,
    Auth,
}

/// The program's own report, kept as it said it: the label is the
/// client's to choose, the message is data to show as it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentInfo {
    /// What the program calls itself (`claude-code`, `codex`); empty when it
    /// gave no name.
    pub name: String,
    pub state: AgentState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub need: Option<AgentNeed>,
    /// The program's words for what it is doing, waits for, or how its turn
    /// ended — the question itself, a summary, the error. Untrusted text,
    /// already checked for control characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Whether the person has looked since the state last changed.
    pub seen: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: SessionId,
    /// Grows with every new pty in this session.
    pub incarnation: u32,
    /// The name the ladder chose: person > agent > folder.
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
    /// What a program here asked the person to see (OSC 9, OSC 777),
    /// until someone has: a look takes it away. Boxed: rare, and every
    /// update about a session carries the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<Box<ProgramNotice>>,
}

/// A program's notification (OSC 9 has a body only; OSC 777 a title and a
/// body). Untrusted text, cleaned and cut to size by the daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramNotice {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    pub body: String,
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

    /// The absolute row the program's own screen begins at: every row above
    /// it is history, which the program no longer has.
    pub fn screen_top(&self) -> u64 {
        self.total.saturating_sub(self.len)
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
