//! The daemon's effective settings, in the shape the rest of the daemon reads
//! them. Loaded and watched from `daemon.json` by `settings.rs`; this is only
//! the typed view. It has no `Default`: the defaults are `daemon.json`'s
//! embedded ones, and a second set here would drift from them.

use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// `None`: the login shell from the password database (DM9).
    pub shell: Option<String>,
    pub scrollback: u32,
    pub shell_integration: bool,
    /// Whether Option is Alt on macOS (T4). New sessions only.
    pub option_as_alt: molf_session::OptionAsAlt,
    /// New sessions get the agents' shims on their `PATH` (DM15).
    pub track_agents: bool,
    pub names_from_prompt: bool,
    pub names_from_agent: bool,
    /// Claude Code's plugin is told where the daemon's chat socket is (D161).
    /// New sessions only.
    pub chat: bool,
    /// How long a daemon with nothing to keep alive lingers (DM3).
    pub idle_exit: Duration,
    /// Whether the tray's process runs (TR2).
    pub tray: bool,
    /// The speech service behind `Transcribe` (D101). Read when a request
    /// is made, so a key added to daemon.json works from the next one.
    pub voice: molf_settings::daemon::Voice,
    /// The network listener for the phone (MB5).
    pub remote: molf_settings::daemon::Remote,
    /// The phone's extra key rows (MB6), in the protocol's shape.
    pub extra_keys: Vec<Vec<molf_proto::ExtraKey>>,
}
