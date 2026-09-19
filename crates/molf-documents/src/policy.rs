//! The few numbers this service runs on, each with the reason it exists.
//!
//! There are no quotas here on purpose (A20, V9): no size cap, no limit on
//! open documents, no cache budget. What is listed is pacing, not rationing.

use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocPolicy {
    /// How often a document or a watched folder is checked while native
    /// observation works (S17 `watch.reconcile_interval_seconds`). Native
    /// events can be lost without an overflow being reported — a network
    /// filesystem, a watch that died with its inode — and this is the bound on
    /// how long such a loss stays on screen.
    pub reconcile: Duration,
    /// How often the same check runs while observation is degraded (S17
    /// `watch.poll_interval_seconds`): the watcher reports `Polling`, or
    /// coverage was lost and is not back yet. Counted from the end of the
    /// previous check, so a slow disk is never asked twice at once.
    pub poll: Duration,
    /// From the first signal to the re-read. A save is a burst — temporary
    /// file, write, rename, sometimes a chmod — and one read after the burst
    /// replaces three reads of half-written states. Measured from the *first*
    /// signal and never extended, so a file that is written without pause
    /// still refreshes instead of waiting for a silence that never comes; the
    /// same delay separates the end of one read from the start of the next.
    /// Shorter than the 200 ms of `git status` (G3) because one file is far
    /// cheaper to read than a worktree is to scan.
    pub debounce: Duration,
}

impl Default for DocPolicy {
    fn default() -> Self {
        Self { reconcile: Duration::from_secs(60), poll: Duration::from_secs(3), debounce: Duration::from_millis(100) }
    }
}
