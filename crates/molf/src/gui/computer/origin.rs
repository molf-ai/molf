//! Where a line goes: this machine, whose daemon the window starts and
//! whose seat it holds (A4), or another computer reached by `ssh` (D201).
//! What that decides is the line's [`Policy`], named by what it decides;
//! here the window says which is which, and nothing more.

use std::time::Duration;

use molf_core::{line::Policy, retry::QUICK};

/// How long after this machine's line was lost the next attempt is made. A
/// daemon that crashed is started again; one that was told to stop is not.
pub const RECONNECT_AFTER: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// This machine's daemon, behind its socket.
    Here,
    /// Another computer, by the name `ssh` knows it under — the name of it
    /// in `computers`, `voice.host` and `windows.json`.
    Ssh { host: String },
}

impl Origin {
    pub fn is_here(&self) -> bool {
        matches!(self, Origin::Here)
    }

    /// The name `ssh` knows the computer by; `None` for this machine.
    pub fn host(&self) -> Option<&str> {
        match self {
            Origin::Here => None,
            Origin::Ssh { host } => Some(host),
        }
    }

    /// The line's policy. `platform` is what `uname -sm` says here: a
    /// server of this machine runs on a computer that says the same (D212).
    pub fn policy(&self, platform: Option<String>) -> Policy {
        match self {
            Origin::Here => Policy {
                local: true,
                can_start: false,
                install_on: None,
                quick: RECONNECT_AFTER,
                after_loss: RECONNECT_AFTER,
                grace: Duration::ZERO,
                list_wait: None,
            },
            // Over `ssh` a try costs a handshake, and a machine out of reach
            // is usually away for a while: every client's pace for a
            // computer over the network (D222, D238). Its daemon stopped on
            // purpose is started again by the `ssh` that reaches it.
            Origin::Ssh { .. } => Policy {
                local: false,
                can_start: true,
                install_on: platform,
                quick: QUICK,
                after_loss: QUICK,
                grace: Duration::ZERO,
                list_wait: None,
            },
        }
    }
}
