//! The seam between the bookkeeping and the operating system.
//!
//! Everything above this file counts registrations and decides who hears what;
//! everything below it is `notify`. The seam exists for one reason: the ways
//! observation fails — a watch limit, a queue overflow, a backend that will
//! not start — cannot be provoked on demand from a real kernel, and the code
//! that handles them is exactly the code that must not be left untested.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use notify::{
    EventKind, RecursiveMode, Watcher as _,
    event::{AccessKind, AccessMode, CreateKind, ModifyKind, RenameMode},
};

/// What the worker needs to know about one backend event. Deliberately less
/// than `notify` says: the consumer is told "re-read", so the only distinctions
/// worth keeping are the ones that change which directories are registered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RawKind {
    /// Contents or metadata of an existing entry.
    Changed,
    /// An entry that may be a directory showed up (created, moved in) or had
    /// its metadata changed (a directory that became readable). The worker
    /// looks at it — the callback never does.
    Appeared,
    /// An entry was removed or moved away; whatever was registered under it is
    /// gone with it.
    Gone,
    /// Events were dropped or the backend reported an error: nothing is known
    /// about what happened in between.
    Lost,
}

#[derive(Debug, Clone)]
pub(crate) struct RawEvent {
    pub kind: RawKind,
    pub paths: Vec<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RegisterError {
    /// The directory is not there. Not a loss of coverage: its nearest living
    /// ancestor is watched instead until it appears.
    Missing,
    /// Not readable by us. Git cannot read it either, so nothing it reports
    /// can change in there.
    Denied,
    /// The system limit on watches, or anything else that means this scope is
    /// not being observed.
    Refused,
}

pub(crate) trait Backend: Send {
    fn watch(&mut self, dir: &Path, recursive: bool) -> Result<(), RegisterError>;
    fn unwatch(&mut self, dir: &Path);
}

pub(crate) type EventSink = Arc<dyn Fn(RawEvent) + Send + Sync>;

/// `None` means the backend could not be started at all (on Linux: the
/// per-user limit on inotify instances).
pub(crate) type BackendFactory = Arc<dyn Fn(EventSink) -> Option<Box<dyn Backend>> + Send + Sync>;

/// Whether one registration covers a whole tree. inotify watches a single
/// directory, so on Linux a tree is walked and every directory registered;
/// FSEvents and ReadDirectoryChangesW are recursive by nature and a walk there
/// would only duplicate what the backend already does.
pub(crate) const RECURSIVE_BY_NATURE: bool = !cfg!(any(target_os = "linux", target_os = "android"));

pub(crate) fn native() -> BackendFactory {
    Arc::new(|sink: EventSink| {
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            // A19: forward and return. No file reads, no walks, no locks held
            // for longer than a push.
            if let Some(raw) = translate(event) {
                sink(raw);
            }
        })
        .ok()?;
        Some(Box::new(Native { watcher }) as Box<dyn Backend>)
    })
}

struct Native {
    watcher: notify::RecommendedWatcher,
}

impl Backend for Native {
    fn watch(&mut self, dir: &Path, recursive: bool) -> Result<(), RegisterError> {
        let mode = if recursive { RecursiveMode::Recursive } else { RecursiveMode::NonRecursive };
        self.watcher.watch(dir, mode).map_err(|error| match &error.kind {
            notify::ErrorKind::PathNotFound => RegisterError::Missing,
            notify::ErrorKind::Io(io) => match io.kind() {
                std::io::ErrorKind::NotFound => RegisterError::Missing,
                std::io::ErrorKind::PermissionDenied => RegisterError::Denied,
                _ => RegisterError::Refused,
            },
            _ => RegisterError::Refused,
        })
    }

    fn unwatch(&mut self, dir: &Path) {
        // The kernel drops the watch of a deleted directory by itself and
        // `notify` drops the watches under a directory that was moved away, so
        // "not watched" here is the ordinary case, not an error.
        let _ = self.watcher.unwatch(dir);
    }
}

fn translate(event: notify::Result<notify::Event>) -> Option<RawEvent> {
    let Ok(event) = event else {
        return Some(RawEvent { kind: RawKind::Lost, paths: Vec::new() });
    };
    if event.need_rescan() {
        return Some(RawEvent { kind: RawKind::Lost, paths: Vec::new() });
    }
    let kind = match event.kind {
        // `notify` asks inotify for IN_OPEN, so every `git status` of ours
        // reports each directory it lists. Reads change nothing; passing them
        // on would make our own status the cause of the next one (G3).
        // Close-after-write stays: it is the only event a file written through
        // `mmap` produces.
        EventKind::Access(AccessKind::Close(AccessMode::Write)) => RawKind::Changed,
        EventKind::Access(_) => return None,
        EventKind::Create(CreateKind::File) => RawKind::Changed,
        EventKind::Create(_) => RawKind::Appeared,
        EventKind::Remove(_) => RawKind::Gone,
        EventKind::Modify(ModifyKind::Name(RenameMode::From)) => RawKind::Gone,
        // inotify reports both halves on their own as well, so the pair adds
        // nothing about directories; it still names two paths that changed.
        EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => RawKind::Changed,
        EventKind::Modify(ModifyKind::Name(_)) => RawKind::Appeared,
        EventKind::Modify(ModifyKind::Metadata(_)) => RawKind::Appeared,
        EventKind::Modify(_) | EventKind::Any | EventKind::Other => RawKind::Changed,
    };
    Some(RawEvent { kind, paths: event.paths })
}
