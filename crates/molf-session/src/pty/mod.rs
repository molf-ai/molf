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
pub use held::{HoldPlace, Pending};

use crate::PtyId;

/// What every program in a session finds in its environment; `pictures` is
/// whether the session keeps any.
fn default_env(id: PtyId, pictures: bool) -> Vec<(String, String)> {
    let mut env = vec![
        // No terminfo of our own ships, so the name every program knows.
        ("TERM".to_string(), "xterm-256color".to_string()),
        ("COLORTERM".to_string(), "truecolor".to_string()),
        ("TERM_PROGRAM".to_string(), "molf".to_string()),
        ("TERM_PROGRAM_VERSION".to_string(), env!("CARGO_PKG_VERSION").to_string()),
        // Programs cannot ask a terminal whether it shows OSC 8 links: no
        // query, no terminfo capability exists, and the libraries agents use
        // (supports-hyperlinks in npm and Rust, opentui, Claude Code's own
        // check) keep closed lists of terminal names. This is the one switch
        // all of them read. Without links an agent cuts a long address over
        // several rows of plain text, and neither a click nor a copy gets it
        // whole. `FORCE_HYPERLINK=0` in the shell's profile turns it off.
        ("FORCE_HYPERLINK".to_string(), "1".to_string()),
        ("MOLF_SESSION".to_string(), id.0.to_string()),
    ];
    // Claude Code asks whether the terminal shows pictures, then heeds the
    // answer only from terminals it knows by name. Not on Windows: whether
    // its pictures get through ConPTY has not been tried.
    if pictures && cfg!(unix) {
        env.push(("CLAUDE_CODE_FORCE_TERMINAL_IMAGES".to_string(), "1".to_string()));
    }
    env
}
