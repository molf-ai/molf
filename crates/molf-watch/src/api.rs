//! What a consumer sees. The git service, open documents and the expanded
//! folders of Files are written against this and nothing below it.

use std::{ffi::OsString, path::PathBuf, sync::Arc};

/// Where to look.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Scope {
    /// One directory, not its children. With `names`, only those entries are
    /// of interest — a document watches its parent directory for its own name,
    /// because a save through rename leaves a watch on the file's old inode
    /// looking at nothing (V4). `None` means any entry (an expanded folder).
    Dir { path: PathBuf, names: Option<Vec<OsString>> },
    /// A whole worktree, recursively. Symlinked directories are not followed
    /// and the top-level `.git` is not descended into: git's metadata is
    /// watched by its own `Dir` scopes (G3, G11).
    Tree { root: PathBuf },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// Something in the scope may have changed. Not what, not by whom.
    Changed,
    /// Events may have been missed — an overflow, a watch that could not be
    /// placed, a backend that went away. The consumer marks what it shows as
    /// stale, re-reads, and polls its own data until `Restored`.
    CoverageLost,
    /// Native observation is back after `CoverageLost`. A re-read is due.
    Restored,
}

/// How a subscription is being served right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchState {
    Native,
    /// The consumer must poll its own data. `reason` is a stable word for the
    /// wire: `configured`, `backend_unavailable`, `coverage_lost`.
    Polling { reason: &'static str },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WatchMode {
    /// Native events, with automatic fallback.
    #[default]
    Auto,
    /// The person said this filesystem's events cannot be trusted (S17).
    Poll,
}

/// Called from the watcher's own thread and must only pass the signal on —
/// no git, no file reads, no directory walks inside it (A19).
pub type Callback = Arc<dyn Fn(Signal) + Send + Sync>;

/// One consumer's interest. Dropping it removes only that interest: identical
/// and overlapping scopes of other consumers stay served, and a late event is
/// never delivered to a subscription that is gone.
pub trait SubscriptionHandle: Send + Sync {
    fn state(&self) -> WatchState;
}

pub type Subscription = Box<dyn SubscriptionHandle>;

pub trait Observe: Send + Sync {
    fn subscribe(&self, scope: Scope, callback: Callback) -> Subscription;
}
