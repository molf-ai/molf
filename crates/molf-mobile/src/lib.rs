//! The phone's core (spec/mobile.md).
//!
//! Kotlin gets snapshots and events from here and never parses the
//! protocol itself: the rules that are easy to get wrong — generation,
//! incarnation, refusals of input — live in one place and are tested
//! without a phone; what the phone decides about its hosts and
//! sessions is `molf_core`'s, carried out here (D251). The core runs on
//! its own threads and calls Kotlin back on them; Kotlin may ask the core
//! anything from inside a callback. What waits for the network — `pair`,
//! `spawn`, `selection_text`, `dictation_stop` — says so and is called from
//! a background dispatcher; everything else returns at once and is fit for
//! the main thread.

mod activity;
mod api;
mod dictation;
mod files;
mod host;
mod pictures;
mod showing;
mod store;
mod terminal;
mod types;

uniffi::setup_scaffolding!();

pub use activity::{ActivityAct, ActivityEntry, ActivityKind, ActivityWhat, RefusedCall, VoiceTrouble};
pub use api::*;
pub use files::OutgoingFile;
pub use store::{MemoryStorage, Storage, StorageError, Stored};
pub use types::*;
