//! `daemon.json`: what belongs to the machine the shells run on (S17).
//!
//! The daemon reads and watches this file itself. A window sees the effective
//! values and edits them through the daemon with an expected revision (PR17);
//! connecting a client never pushes configuration at a running service.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Document, Rule};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DaemonSettings {
    pub log_level: LogLevel,
    /// How long the daemon outlives its last session, client and job.
    pub idle_exit_seconds: u64,
    pub terminal: TerminalService,
    pub projects: Projects,
    pub watch: WatchSettings,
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
pub struct Projects {
    pub names_from_prompt: bool,
    pub live_title: LiveTitle,
    pub elsewhere_after_seconds: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum LiveTitle {
    Tooltip,
    Never,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WatchSettings {
    pub mode: WatchMode,
    #[schemars(range(min = 1))]
    pub reconcile_interval_seconds: u64,
    #[schemars(range(min = 1))]
    pub poll_interval_seconds: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum WatchMode {
    Auto,
    Poll,
}

impl Document for DaemonSettings {
    const FILE_NAME: &'static str = "daemon.json";
    const DEFAULTS: &'static str = include_str!("defaults/daemon.jsonc");
    const TITLE: &'static str = "molf daemon settings";

    fn rules() -> &'static [Rule<Self>] {
        &[
            Rule {
                keys: &["watch.reconcile_interval_seconds"],
                check: |settings| positive(settings.watch.reconcile_interval_seconds),
            },
            Rule {
                keys: &["watch.poll_interval_seconds"],
                check: |settings| positive(settings.watch.poll_interval_seconds),
            },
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

fn positive(seconds: u64) -> Result<(), String> {
    if seconds > 0 {
        Ok(())
    } else {
        Err("an interval is a positive number of seconds".to_string())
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
            projects: Projects {
                names_from_prompt: true,
                live_title: LiveTitle::Tooltip,
                elsewhere_after_seconds: 5,
            },
            watch: WatchSettings {
                mode: WatchMode::Auto,
                reconcile_interval_seconds: 60,
                poll_interval_seconds: 3,
            },
        }
    }
}
