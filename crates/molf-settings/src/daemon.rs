//! `daemon.json`: what belongs to the service the shells run in (C1).
//!
//! The daemon reads and watches this file itself; a window never sends it
//! configuration, and opens the file in an editor like any other (C5).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Document, Rule};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DaemonSettings {
    pub log_level: LogLevel,
    /// How long the daemon outlives its last session, client and job.
    pub idle_exit_seconds: u64,
    pub terminal: TerminalService,
    pub sessions: Sessions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

/// The half of the terminal section that is about running a shell. Fonts and
/// colours belong to whoever is looking (`TerminalLook`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TerminalService {
    /// `null` is the login shell from the password database. New sessions
    /// only: a running shell is never restarted to apply a setting (S11).
    pub shell: Option<String>,
    pub scrollback: u32,
    pub shell_integration: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Sessions {
    /// The first prompt of an agent run names the session (S4).
    pub names_from_prompt: bool,
}

impl Document for DaemonSettings {
    const FILE_NAME: &'static str = "daemon.json";
    const DEFAULTS: &'static str = include_str!("defaults/daemon.jsonc");
    const TITLE: &'static str = "molf daemon settings";

    fn rules() -> &'static [Rule<Self>] {
        &[
            Rule {
                keys: &["terminal.shell"],
                check: |settings| match settings.terminal.shell.as_deref() {
                    Some("") => {
                        Err("a shell is a program, or null for the login shell".to_string())
                    }
                    _ => Ok(()),
                },
            },
        ]
    }
}

impl Default for DaemonSettings {
    fn default() -> Self {
        Self {
            log_level: LogLevel::Info,
            idle_exit_seconds: 1,
            terminal: TerminalService {
                shell: None,
                scrollback: 10_000,
                shell_integration: true,
            },
            sessions: Sessions { names_from_prompt: true },
        }
    }
}
