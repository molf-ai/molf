//! The terminal under a session, held by the session's holder on every
//! system (`held.rs`): a pty on Linux and macOS (`unix.rs`), a pseudoconsole
//! on Windows (`windows.rs`). Each gives the session the same few things — a
//! `Terminal` to resize, ask for its foreground program and hang up, the
//! `Ends` its threads read and write, and the threads themselves — and the
//! session above is the same everywhere.

mod held;
#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub(crate) use unix::*;
#[cfg(any(windows, test))]
pub(crate) mod keys;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::*;

pub(crate) use held::spawn_threads;
pub use held::{HoldPlace, Pending, find_holder};

use crate::PtyId;

/// What every program in a session finds in its environment.
fn default_env(id: PtyId) -> Vec<(String, String)> {
    vec![
        // No terminfo of our own ships, so the name every program knows.
        ("TERM".to_string(), "xterm-256color".to_string()),
        ("COLORTERM".to_string(), "truecolor".to_string()),
        ("TERM_PROGRAM".to_string(), "molf".to_string()),
        ("TERM_PROGRAM_VERSION".to_string(), env!("CARGO_PKG_VERSION").to_string()),
        ("MOLF_SESSION".to_string(), id.0.to_string()),
    ]
}
