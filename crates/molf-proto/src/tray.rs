//! What the tray learns through this machine's daemon that the daemon itself
//! does not know (spec/tray.md TR9, TR11; D411, D412).
//!
//! The tray is a watcher of one daemon, this machine's. The window process
//! is the one that is linked to the other hosts (D201) and files sessions
//! under the person's projects (S12): it hands that to its daemon, which
//! keeps the last one and passes it on to the tray. The other way, a click
//! in the tray's menu asks the window to show something; the daemon passes
//! that to the GUI seat's holder (A4), as it passes `OpenWindow`.

use serde::{Deserialize, Serialize};

use crate::{
    accounts::ClaudeAccount,
    session::{AgentInfo, SessionId},
};

/// The window's view for the tray, replaced whole each time. Empty while no
/// window process holds the seat.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TrayFeed {
    /// This daemon's sessions the window files under a project, and the
    /// project's name as its list shows it. A session not here is filed by
    /// the tray itself, by its repository's folder.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub here: Vec<Filed>,
    /// The other hosts the window has, in its order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<FarHost>,
    /// The window process's id. On macOS an application comes to the
    /// front when the one the person clicked in hands it over: the tray
    /// does, at the click, and needs to know to whom.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<u32>,
}

/// A session of this daemon and the project the window's list has it under.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Filed {
    pub session: SessionId,
    pub project: String,
}

/// Another host as the window knows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FarHost {
    /// What the window knows the host by in its files — the name `ssh`
    /// reaches it under — and what `InWindow::Session` names it by.
    pub key: String,
    /// What the host is called (D218).
    pub name: String,
    /// Its sessions that have an agent, in the window's order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<FarAgent>,
    /// The Claude Code account new runs there start on, as its daemon
    /// said; `None` when it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<ClaudeAccount>,
}

/// A session with an agent on another host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FarAgent {
    pub session: SessionId,
    /// The session's name (S4).
    pub name: String,
    /// The project the window's list has it under; empty for "Other".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project: String,
    pub agent: AgentInfo,
    /// Since when the agent has been in its state, in seconds since the
    /// epoch, as far as the window saw it (D289); `None` when it was so
    /// when the window came.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
}

/// What a click in the tray asks the window to show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "show", rename_all = "snake_case")]
pub enum InWindow {
    /// A session, its tab selected and its window in front. `host` is a
    /// `FarHost::key`; `None` is the daemon's own.
    Session {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
        session: SessionId,
    },
    /// The settings window.
    Settings,
}
