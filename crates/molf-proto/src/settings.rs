//! What the settings window exchanges with the daemon about the daemon's own
//! side: `daemon.json`, the agents it found, the network (settings.md C13).
//!
//! The daemon is the one reader and the one writer of `daemon.json`; a
//! window asks it for the values and hands it edits. Local clients only: a
//! phone changes no setting of the computer it reaches.

use serde::{Deserialize, Serialize};

use crate::path::WirePath;

/// One change of `daemon.json`: the key by its path, and the value it gets.
/// `None` removes the key, which gives its default back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingEdit {
    pub path: Vec<String>,
    #[serde(default)]
    pub value: Option<serde_json::Value>,
}

/// `daemon.json` as the daemon applies it now: the defaults with the valid
/// part of the file on top, and which keys the file sets. JSON rather than a
/// type of this crate: the shape is the settings crate's, and the window
/// reads it with that crate's type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaemonSettingsState {
    pub values: serde_json::Value,
    /// Dotted keys the file sets; everything else is a default.
    pub overridden: Vec<String>,
}

/// An agent CLI molf has an adapter for, as the daemon found it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledAgent {
    /// `claude`, `codex`: the word `AgentInfo::name` uses.
    pub name: String,
    /// Where the daemon's `PATH` has it; `None` when it has not. A shell's
    /// startup files may still put it on a terminal's `PATH`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<WirePath>,
    /// What `--version` printed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub hooks: AgentHooks,
}

/// What became of an agent's adapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentHooks {
    /// Its version is still being asked.
    Checking,
    /// Every run started in a session gets molf's hooks.
    Attached,
    /// Older than the adapter's mechanism: runs as an ordinary program.
    TooOld { minimum: String },
    /// `--version` said nothing readable: runs as an ordinary program.
    Unreadable,
    /// Its files could not be written; the system's words.
    Failed { detail: String },
}

/// The network side as it stands (MB5): what each `remote.listen` entry is
/// bound to, how many phones are connected, and the interfaces this computer
/// has, for choosing a new entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteStatus {
    pub listening: Vec<ListenStatus>,
    pub connected: u32,
    pub interfaces: Vec<Interface>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListenStatus {
    /// As written in `remote.listen`.
    pub entry: String,
    /// What it is bound to now; empty while its interface has no address or
    /// the port is taken (then a `RemoteListen` problem says why).
    pub bound: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Interface {
    pub name: String,
    pub addrs: Vec<String>,
}
