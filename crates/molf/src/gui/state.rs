//! `windows.json`: what the window process keeps across a restart (ST5).
//!
//! Windows and their bounds, the dock's own layout dump, the tabs with their
//! addresses, what each window's Git and Files panels were looking at, commit
//! drafts. Addresses only: the content of a file, a directory listing and a
//! terminal's output are never written here — they are read again from the
//! daemon, which is the only one who has them (D62, V10).

use std::{collections::BTreeMap, path::PathBuf};

use molf_model::persist::Versioned;
use molf_proto::{DiffSide, SessionId};
use serde::{Deserialize, Serialize};

/// Any tab, whatever it shows (W20). A terminal tab points at a session; the
/// two are different things with different lifetimes, which is why a SessionId
/// is not a TabId.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TabId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WindowId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewMode {
    #[default]
    Source,
    /// Markdown only (V8).
    Preview,
}

/// What a tab shows, in a form that survives a restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TabAddress {
    Terminal {
        session: SessionId,
    },
    File {
        root: PathBuf,
        path: PathBuf,
        #[serde(default)]
        mode: ViewMode,
        #[serde(default)]
        language: Option<String>,
    },
    Diff {
        root: PathBuf,
        path: PathBuf,
        #[serde(default)]
        orig_path: Option<PathBuf>,
        side: DiffSide,
    },
    Settings,
    Keymap,
}

impl TabAddress {
    /// Two tabs with the same address show the same thing: opening it again
    /// activates the one that is there (V11).
    pub fn same_target(&self, other: &TabAddress) -> bool {
        match (self, other) {
            (TabAddress::File { root: a, path: b, .. }, TabAddress::File { root: c, path: d, .. }) => a == c && b == d,
            _ => self == other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TabState {
    pub id: TabId,
    #[serde(flatten)]
    pub address: TabAddress,
    /// Where the person was reading: the first visible line (V10). An anchor
    /// by position, re-found by content after a reload when it can be.
    #[serde(default)]
    pub top_line: u32,
    /// Preview has a separate layout from source lines (V10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_offset: Option<f32>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GitPanelState {
    /// In the order they were added (G7).
    #[serde(default)]
    pub pins: Vec<PathBuf>,
    #[serde(default)]
    pub selected: Option<PathBuf>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FilesPanelState {
    /// Set by an explicit Open folder; focus, `cd` and Git pins never move it
    /// (V11).
    #[serde(default)]
    pub root: Option<PathBuf>,
    /// Relative to the root.
    #[serde(default)]
    pub expanded: Vec<PathBuf>,
    #[serde(default)]
    pub selected: Option<PathBuf>,
    #[serde(default)]
    pub scroll: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    pub id: u64,
    /// x, y, width, height in logical pixels.
    #[serde(default)]
    pub bounds: Option<[f32; 4]>,
    /// The dock's own dump, opaque here: the dock owns the layout (D19).
    #[serde(default)]
    pub dock: Option<serde_json::Value>,
    #[serde(default)]
    pub tabs: Vec<TabState>,
    #[serde(default)]
    pub active: Option<TabId>,
    #[serde(default)]
    pub git: GitPanelState,
    #[serde(default)]
    pub files: FilesPanelState,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WindowsState {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub windows: Vec<WindowState>,
    /// The window that was in front, so `molf` with a GUI already open has
    /// something to raise (A1).
    #[serde(default)]
    pub last_active: Option<u64>,
    /// Commit messages in progress, by worktree (G7). A draft outlives the
    /// panel, the window and an error.
    #[serde(default)]
    pub commit_drafts: BTreeMap<PathBuf, String>,
    #[serde(default)]
    pub next_tab: u64,
    #[serde(default)]
    pub next_window: u64,
}

impl Versioned for WindowsState {
    const VERSION: u32 = 1;
    fn version(&self) -> u32 {
        self.version
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_and_a_file_side_by_side_round_trip_with_their_own_ids() {
        let state = WindowsState {
            version: 1,
            windows: vec![WindowState {
                id: 1,
                tabs: vec![
                    TabState { id: TabId(1), address: TabAddress::Terminal { session: SessionId(77) }, top_line: 0, preview_offset: None },
                    TabState {
                        id: TabId(2),
                        address: TabAddress::File {
                            root: "/repo".into(),
                            path: "README.md".into(),
                            mode: ViewMode::Preview,
                            language: None,
                        },
                        top_line: 40,
                        preview_offset: Some(280.),
                    },
                ],
                active: Some(TabId(2)),
                ..Default::default()
            }],
            ..Default::default()
        };
        let text = serde_json::to_string(&state).unwrap();
        assert_eq!(serde_json::from_str::<WindowsState>(&text).unwrap(), state);
        assert!(text.contains("\"kind\":\"terminal\""));
    }
}
