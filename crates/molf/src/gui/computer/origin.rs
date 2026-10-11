//! Where a line goes, and what that decides: this machine, whose daemon the
//! window starts and whose seat it holds (A4), or another computer reached
//! by `ssh` (D201). The differences between the two live here, named by
//! what they decide, rather than as `computer == HERE` wherever one shows.

use std::{path::PathBuf, time::Duration};

use molf_client::computers::QUICK;

use super::reconnect::RECONNECT_AFTER;

#[derive(Debug)]
pub enum Origin {
    /// This machine's daemon, behind its socket.
    Here(Seat),
    /// Another computer, by the name `ssh` knows it under — the name of it
    /// in `computers`, `voice.host` and `windows.json`.
    Ssh {
        host: String,
        /// Being tried from "Add a computer": not in `computers` until it
        /// answers, and not in the window's lists meanwhile (D221).
        trial: bool,
    },
}

/// What the window keeps about its seat at this machine's daemon (A4).
#[derive(Debug, Default)]
pub struct Seat {
    /// Logged that the line went down before the seat was answered, since
    /// the last seat taken: a daemon that drops every connection would
    /// otherwise print a line per reconnect, once a second, for ever.
    pub told_register_lost: bool,
    /// Windows other `molf` asked for while this connection's list of
    /// sessions was still on its way: honoured once it is in.
    pub opens_waiting: Vec<(String, Option<PathBuf>)>,
}

impl Origin {
    pub fn ssh(host: String, trial: bool) -> Self {
        Origin::Ssh { host, trial }
    }

    pub fn is_here(&self) -> bool {
        matches!(self, Origin::Here(_))
    }

    /// The name `ssh` knows the computer by; `None` for this machine.
    pub fn host(&self) -> Option<&str> {
        match self {
            Origin::Here(_) => None,
            Origin::Ssh { host, .. } => Some(host),
        }
    }

    pub fn trial(&self) -> bool {
        matches!(self, Origin::Ssh { trial: true, .. })
    }

    /// The computer tried answered: one of `computers` from now on.
    pub fn adopt(&mut self) {
        if let Origin::Ssh { trial, .. } = self {
            *trial = false;
        }
    }

    /// Whether the window holds a seat at this daemon (A4) — asks for it
    /// before the list, and is the one other `molf` hand their windows to.
    /// A window on another machine takes none there (D206).
    pub fn takes_seat(&self) -> bool {
        self.is_here()
    }

    pub fn seat_mut(&mut self) -> Option<&mut Seat> {
        match self {
            Origin::Here(seat) => Some(seat),
            Origin::Ssh { .. } => None,
        }
    }

    /// Whether this daemon stopping on purpose is molf switched off: every
    /// window closes with it (D105). Another computer's stopping closes
    /// nothing here; its section says so.
    pub fn shutdown_quits(&self) -> bool {
        self.is_here()
    }

    /// Whether the failure to reach it leaves the window with nothing to
    /// show, so the first window opens to say why.
    pub fn failure_shows_window(&self) -> bool {
        self.is_here()
    }

    /// Whether a missing server can be put there (D212): only over `ssh`.
    pub fn can_install(&self) -> bool {
        !self.is_here()
    }

    /// How long after the line was lost the next attempt is made. Longer
    /// over `ssh`: a connection costs a handshake, and an unreachable
    /// machine is usually away for a while.
    pub fn base_delay(&self) -> Duration {
        match self {
            Origin::Here(_) => RECONNECT_AFTER,
            // Every client's pace for a computer over the network: after
            // `QUICK_TRIES` of these, once a minute (D222, D238).
            Origin::Ssh { .. } => QUICK,
        }
    }
}
