//! A session's holder and the daemon's end of talking to it
//! (docs/plan/holders.md). The holder keeps the program alive across the
//! daemon's restarts and crashes; the daemon keeps the screen.

#[cfg(unix)]
pub mod client;
#[cfg(unix)]
mod holder;
pub mod wire;

#[cfg(unix)]
pub use holder::run;

/// The protocol this build speaks.
pub const VERSION: u16 = 1;
/// The oldest holder this build's daemon still talks to. Holders outlive
/// daemons, so this is the one exception to "one build" (D209); not raised
/// before the release.
pub const VERSION_MIN: u16 = 1;
