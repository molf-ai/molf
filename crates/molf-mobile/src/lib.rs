//! The phone's core (plan/mobile.md).
//!
//! Kotlin gets snapshots and events from here and never parses the
//! protocol itself: the rules that are easy to get wrong — generation,
//! incarnation, refusals of input, reconnection — live in one place and are
//! tested without a phone. Everything here is blocking and runs on its own
//! threads; Kotlin calls in from a background dispatcher and is called
//! back on the core's threads.

mod api;
mod host;
mod store;

uniffi::setup_scaffolding!();

pub use api::*;
pub use store::{MemoryStorage, Storage, Stored};
