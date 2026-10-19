//! The phone's core (spec/mobile.md).
//!
//! Kotlin gets snapshots and events from here and never parses the
//! protocol itself: the rules that are easy to get wrong — generation,
//! incarnation, refusals of input — live in one place and are tested
//! without a phone; what the phone decides about its hosts and
//! sessions is `molf_core`'s, carried out here (D251). The core runs on its own threads and calls
//! Kotlin back on them; Kotlin may ask the core anything from inside a
//! callback. What waits for the network — `pair`, `spawn`,
//! `dictation_stop`, `enqueue`, `dequeue` — says so and is called from a background dispatcher;
//! everything else returns at once and is fit for the main thread.

mod accounts;
mod api;
mod chat;
mod dictation;
mod host;
mod showing;
mod store;
mod terminal;
mod types;

uniffi::setup_scaffolding!();

pub use accounts::*;
pub use api::*;
pub use chat::*;
pub use store::{MemoryStorage, Storage, StorageError, Stored};
pub use types::*;
