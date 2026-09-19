//! What the daemon keeps on disk: metadata of projects and sessions (DM20,
//! ST3). Never a screen, never scrollback, never a pid presented as a living
//! process, never an agent's live status (D62).

use std::path::PathBuf;

use molf_model::persist::Versioned;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DaemonState {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub projects: Vec<ProjectState>,
    #[serde(default)]
    pub sessions: Vec<SessionState>,
}

impl Versioned for DaemonState {
    const VERSION: u32 = 1;
    fn version(&self) -> u32 {
        self.version
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectState {
    pub root: PathBuf,
    /// A name the person typed; absent means the folder's name.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub color: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SavedLifecycle {
    /// There was a process when this was written. After a restart of the
    /// daemon that process is gone; what is restored is a clean shell.
    #[default]
    Running,
    Exited {
        code: i32,
    },
    Stopped,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionState {
    pub id: u64,
    pub cwd: PathBuf,
    /// Where it was started. The default name comes from here, and it is
    /// where a restored shell opens if the live folder is gone.
    #[serde(default)]
    pub launch_cwd: PathBuf,
    #[serde(default)]
    pub home: Option<PathBuf>,
    #[serde(default)]
    pub user_name: Option<String>,
    /// A display name derived from a prompt, not the prompt (DM16).
    #[serde(default)]
    pub prompt_name: Option<String>,
    #[serde(default)]
    pub default_name: Option<String>,
    #[serde(default = "default_cols")]
    pub cols: u16,
    #[serde(default = "default_rows")]
    pub rows: u16,
    #[serde(default)]
    pub lifecycle: SavedLifecycle,
}

fn default_cols() -> u16 {
    80
}
fn default_rows() -> u16 {
    24
}
