//! Noticing that a file changed (S11).
//!
//! The trap here is well known and everyone steps in it once: editors do not
//! write files, they replace them — write a temporary, `rename` over the
//! original. A watch on the *file* follows the old inode and goes quiet
//! forever. So the watch is on the **directory**, and the names are a filter.
//!
//! Events are treated as "something happened here", nothing more. Which paths
//! an event carries differs between a write, a rename-save and a delete, and
//! between backends; re-reading three small files and comparing their content
//! with what was last reported is cheaper than being right about all of that,
//! and it makes repeated events for one save collapse by themselves.
//!
//! A file kept in a dotfiles repository and linked into place changes in the
//! repository's directory, which the config directory's watch never hears
//! about. So every directory a file's links lead through is watched too, and
//! looked for again on every event: the link may be made after the start.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use notify::RecursiveMode;
use notify_debouncer_full::{DebounceEventResult, Debouncer, RecommendedCache, new_debouncer};

use molf_platform::atomic::link_chain;

use crate::file::{Content, Revision};

/// One "save" is several syscalls, and every editor spells it differently;
/// this is how long the directory has to stay quiet before the files are read.
pub const DEBOUNCE: Duration = Duration::from_millis(100);

type Debounced = Debouncer<notify::RecommendedWatcher, RecommendedCache>;

/// Keeps the watch alive; dropping it stops the watch.
pub struct Watch {
    _debouncer: Arc<Mutex<Option<Debounced>>>,
}

impl Watch {
    /// Watch `files` and call `on_change(key, content)` whenever the content
    /// of one differs from what was last seen — including a file appearing
    /// (`Text`), disappearing (`Absent`) and becoming unreadable.
    ///
    /// Each file comes with the revision its owner already holds, and the
    /// first comparison is made against that, after the watch is in place and
    /// before this returns. So a save that lands between the owner reading
    /// the file and the watch starting is reported like any other; there is
    /// no order of calls in which it is lost.
    ///
    /// The callback runs on the watcher's thread — and for that first
    /// comparison on the caller's — and gets the content itself, so what the
    /// owner applies is exactly what was compared here.
    pub fn start<K: Copy + Send + 'static>(
        files: Vec<(K, PathBuf, Revision)>,
        debounce: Duration,
        on_change: impl FnMut(K, Content) + Send + 'static,
    ) -> notify::Result<Watch> {
        let mut directories: Vec<PathBuf> = Vec::new();
        for (_, path, _) in &files {
            let directory = directory_of(path);
            // A directory that does not exist cannot be watched, and the first
            // thing a person does is create a file in it.
            fs::create_dir_all(&directory).map_err(notify::Error::io)?;
            if !directories.contains(&directory) {
                directories.push(directory);
            }
        }

        let slot: Arc<Mutex<Option<Debounced>>> = Arc::new(Mutex::new(None));
        let state = Arc::new(Mutex::new(Files {
            files,
            watched: directories.clone(),
            on_change,
        }));
        // Held until the first comparison is done: an event that arrives
        // meanwhile waits for it rather than racing it.
        let mut first = state.lock().unwrap();

        let weak_slot = Arc::downgrade(&slot);
        let watched_state = state.clone();
        // An error from the backend (a queue overflow, say) means events were
        // lost, which is one more reason to look — so the result is ignored
        // and the files are compared either way.
        let mut debouncer = new_debouncer(debounce, None, move |_: DebounceEventResult| {
            // Weak: the debouncer owns this closure, and a strong reference
            // back to it would keep it alive after the `Watch` is dropped.
            let Some(slot) = weak_slot.upgrade() else {
                return;
            };
            watched_state.lock().unwrap().look(&slot);
        })?;
        for directory in &directories {
            debouncer.watch(directory, RecursiveMode::NonRecursive)?;
        }
        *slot.lock().unwrap() = Some(debouncer);

        first.look(&slot);
        drop(first);
        Ok(Watch { _debouncer: slot })
    }
}

struct Files<K, F> {
    /// What each file held when it was last compared.
    files: Vec<(K, PathBuf, Revision)>,
    watched: Vec<PathBuf>,
    on_change: F,
}

impl<K: Copy, F: FnMut(K, Content)> Files<K, F> {
    fn look(&mut self, debouncer: &Mutex<Option<Debounced>>) {
        let Files {
            files,
            watched,
            on_change,
        } = self;

        for (_, path, _) in files.iter() {
            for hop in link_chain(path).iter().skip(1) {
                let directory = directory_of(hop);
                if watched.contains(&directory) {
                    continue;
                }
                let mut debouncer = debouncer.lock().unwrap();
                let Some(debouncer) = debouncer.as_mut() else {
                    return;
                };
                // A link into a directory that does not exist yet is tried
                // again on the next event. A link that is moved elsewhere
                // leaves its old directory watched: one more directory to
                // hear from costs a re-read that finds nothing new.
                if debouncer
                    .watch(&directory, RecursiveMode::NonRecursive)
                    .is_ok()
                {
                    watched.push(directory);
                }
            }
        }

        for (key, path, revision) in files.iter_mut() {
            let content = Content::read(path);
            let current = content.revision();
            if *revision != current {
                *revision = current;
                on_change(*key, content);
            }
        }
    }
}

fn directory_of(path: &Path) -> PathBuf {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}
