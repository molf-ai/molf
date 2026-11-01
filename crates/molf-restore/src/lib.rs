//! Sessions on disk, so that they come back after a reboot, a logout or
//! Shut down daemon (D327–D336; spec/daemon.md DM12–DM12e).
//!
//! What a session leaves behind, in `sessions/<id>/` of the daemon's state
//! folder:
//! - `record.json` — the open part ([`Record`]): id, name, order, folder,
//!   size, when it was written, and the slot an agent will fill
//!   (agent-resume.md) so that step does not change the format;
//! - `output.bin` — its recent output ([`Output`]: history, a full-screen
//!   program's frame, the `Restored` marks), gzip'd and sealed with a key
//!   from the system's keyring ([`seal`]).
//!
//! Who does what:
//! - [`Writer`] — the one thread that writes and deletes them for every
//!   session: marked on change, written at most every five seconds, never
//!   without output; deletion goes through it too, so a write already under
//!   way cannot bring back a session that was just closed;
//! - [`Store`] — the folder: atomic writes, permissions, and
//!   [`Store::scan`] and [`Store::open`] for the daemon's start;
//! - [`keys`] — the key: found, or created only when the keyring said
//!   plainly that there is none, every question on one thread
//!   ([`Keyring`]).
//!
//! Nothing here knows the daemon: a session is a [`Session`] — its record as
//! it is now and a way to read its terminal — which the daemon implements.

pub mod keys;
mod record;
pub mod seal;
mod store;
mod writer;

pub use keys::{Failure, Key, KeyState, KeyStore, Keyring, Keys, Lookup, UnlockError};
pub use record::{AgentSlot, RECORD_VERSION, Record};
pub use seal::{Mark, Output};
pub use store::{OnDisk, OutputState, Saved, Store};
pub use writer::{Captured, Config, Handle, Session, Writer};

/// Seconds since the Unix epoch, the unit of every time written down here:
/// the caption under restored output shows it in the viewer's own zone.
pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}
