//! The daemon's effective settings, in the shape the rest of the daemon reads
//! them (S17). Loaded and watched from `daemon.json` by `settings.rs`; this is
//! only the typed view, with one place for every default (A20).

use std::time::Duration;

use molf_watch::WatchMode;

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// `None`: the login shell from the password database (DM11).
    pub shell: Option<String>,
    pub scrollback: u32,
    pub shell_integration: bool,
    pub names_from_prompt: bool,
    pub elsewhere_after: Duration,
    /// How long a daemon with nothing to keep alive lingers (DM4).
    pub idle_exit: Duration,
    pub watch_mode: WatchMode,
    pub reconcile_interval: Duration,
    pub poll_interval: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            shell: None,
            scrollback: 10_000,
            shell_integration: true,
            names_from_prompt: true,
            elsewhere_after: Duration::from_secs(5),
            idle_exit: Duration::from_secs(1),
            watch_mode: WatchMode::Auto,
            reconcile_interval: Duration::from_secs(60),
            poll_interval: Duration::from_secs(3),
        }
    }
}
