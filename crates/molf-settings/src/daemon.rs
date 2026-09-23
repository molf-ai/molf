//! `daemon.json`: what belongs to the service the shells run in (C1).
//!
//! The daemon reads and watches this file itself; a window never sends it
//! configuration, and opens the file in an editor like any other (C5). Every
//! default is in `defaults/daemon.jsonc` and nowhere else.

use schemars::JsonSchema;
use serde::Deserialize;

use crate::{Document, values::Program};

#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct DaemonSettings {
    /// How long the daemon outlives its last session, client and job.
    pub idle_exit_seconds: u64,
    pub terminal: TerminalService,
    pub sessions: Sessions,
}

/// The half of the terminal section that is about running a shell. Fonts and
/// colours belong to whoever is looking (`TerminalLook`).
#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct TerminalService {
    /// `null` is the login shell from the password database. New sessions
    /// only: a running shell is never restarted to apply a setting (S11).
    pub shell: Option<Program>,
    pub scrollback: u32,
    pub shell_integration: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct Sessions {
    /// The first prompt of an agent run names the session (S4).
    pub names_from_prompt: bool,
}

impl Document for DaemonSettings {
    const FILE_NAME: &'static str = "daemon.json";
    const DEFAULTS: &'static str = include_str!("defaults/daemon.jsonc");
    const TITLE: &'static str = "molf daemon settings";
}
