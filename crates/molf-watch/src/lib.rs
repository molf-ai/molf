//! File observation by interest (A19, D64).
//!
//! A consumer names a path it already knows and how wide to look; it gets a
//! signal that something may have changed, or that sight of it was lost, and
//! re-reads its own data. Nothing here knows git statuses, grammars or agents,
//! nothing records who wrote what, and there is no journal of file events, no
//! model of the tree and no index of contents.

mod api;
mod backend;
mod native;

#[cfg(test)]
mod tests;

pub use api::{Callback, Observe, Scope, Signal, Subscription, SubscriptionHandle, WatchMode, WatchState};
pub use native::{WatchStats, Watcher};
