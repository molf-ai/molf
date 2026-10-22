//! The phone's core (spec/mobile.md).
//!
//! Kotlin gets snapshots and events from here and never parses the
//! protocol itself: the rules that are easy to get wrong — generation,
//! incarnation, refusals of input, reconnection — live in one place and are
//! tested without a phone. The core runs on its own threads and calls
//! Kotlin back on them; Kotlin may ask the core anything from inside a
//! callback. What waits for the network — `pair`, `spawn`,
//! `dictation_stop`, `copy_selection` — says so and is called from a background dispatcher;
//! everything else returns at once and is fit for the main thread.

mod api;
mod dictation;
mod host;
mod journal;
mod mirror;
mod store;
mod terminal;
mod types;

uniffi::setup_scaffolding!();

pub use api::*;
pub use mirror::{MirrorChunk, MirrorSink};
pub use store::{MemoryStorage, Storage, Stored};
pub use types::*;
