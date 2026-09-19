//! The daemon's own settings, as a client sees and edits them (PR17, S17).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One edit of `daemon.json`. `Reset` removes the override; it does not write
/// the current default into the file (S9).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "edit", rename_all = "snake_case")]
pub enum SettingsEdit {
    Set { path: Vec<String>, value: Value },
    Reset { path: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SettingsProblem {
    pub message: String,
    #[serde(default)]
    pub line: u32,
    #[serde(default)]
    pub column: u32,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
pub struct DaemonSettingsSnapshot {
    /// Names the content of the file this snapshot was read from. An edit
    /// carries it back; if the file has moved on, the edit is a `conflict`
    /// and nothing is written.
    pub revision: String,
    /// Effective values: defaults with the person's file on top.
    pub values: Value,
    /// Dotted keys the person's file sets. Everything else is a default.
    #[serde(default)]
    pub overridden: Vec<String>,
    #[serde(default)]
    pub problems: Vec<SettingsProblem>,
    /// Where the file lives on the daemon's machine, for "Open daemon.json".
    #[serde(default)]
    pub path: String,
}
