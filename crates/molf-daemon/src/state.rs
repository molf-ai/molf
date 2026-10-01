//! What the daemon keeps on disk: metadata of the sessions (DM12). Never a
//! screen, never scrollback, never a pid, never an agent's live status (D62).

use molf_platform::persist::Versioned;
use molf_proto::{Accents, WirePath};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DaemonState {
    #[serde(default)]
    pub version: u32,
    /// In the order of the list (S3).
    #[serde(default)]
    pub sessions: Vec<SessionState>,
    #[serde(default, skip_serializing_if = "Theme::is_unset")]
    pub theme: Theme,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Theme {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colors: Option<(u32, u32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub palette: Option<[u32; 16]>,
    #[serde(default, skip_serializing_if = "Accents::is_empty")]
    pub accents: Accents,
}

impl Theme {
    pub fn is_unset(&self) -> bool {
        *self == Theme::default()
    }
}

impl Versioned for DaemonState {
    const VERSION: u32 = 1;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionState {
    pub id: u64,
    /// A folder name need not be UTF-8. One that is not must neither fail
    /// the whole file, taking every session's state with it, nor be written
    /// lossily and come back naming a folder that does not exist (A11).
    pub cwd: WirePath,
    #[serde(default)]
    pub user_name: Option<String>,
    /// A display name from an agent run — its first prompt's words or the
    /// agent's own name for the conversation — not the prompt itself.
    #[serde(default)]
    pub agent_name: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Resume>,
    // No size: the window that shows a restored session sets it on attach,
    // and a size written down would only be a second opinion (DM12).
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resume {
    pub agent: String,
    pub conversation: String,
}

impl Resume {
    pub fn command(&self) -> String {
        format!("{} --resume {}", self.agent, self.conversation)
    }
}

