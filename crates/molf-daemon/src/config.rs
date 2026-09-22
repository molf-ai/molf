//! The daemon's effective settings, in the shape the rest of the daemon reads
//! them. Loaded and watched from `daemon.json` by `settings.rs`; this is only
//! the typed view.

use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// `None`: the login shell from the password database (DM9).
    pub shell: Option<String>,
    pub scrollback: u32,
    pub shell_integration: bool,
    pub names_from_prompt: bool,
    /// How long a daemon with nothing to keep alive lingers (DM3).
    pub idle_exit: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self { shell: None, scrollback: 10_000, shell_integration: true, names_from_prompt: true, idle_exit: Duration::from_secs(1) }
    }
}
