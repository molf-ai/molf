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

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use notify::RecursiveMode;
use notify_debouncer_full::{DebounceEventResult, Debouncer, RecommendedCache, new_debouncer};

use crate::file::Content;

/// One "save" is several syscalls, and every editor spells it differently;
/// this is how long the directory has to stay quiet before the files are read.
pub const DEBOUNCE: Duration = Duration::from_millis(100);

/// Keeps the watch alive; dropping it stops the watch.
pub struct Watch {
    _debouncer: Debouncer<notify::RecommendedWatcher, RecommendedCache>,
}

impl Watch {
    /// Watch `directory` and call `on_change(name, content)` whenever the
    /// content of one of `names` differs from what was last seen — including a
    /// file appearing (`Text`), disappearing (`Absent`) and becoming
    /// unreadable. The state at the moment of the call is the baseline and is
    /// not reported — so start the watch *before* opening the stores (or
    /// `reload` them after): a save that lands between the two is then either
    /// in what the store read or in what the watch reports, never in neither.
    ///
    /// The callback runs on the watcher's thread and gets the content itself,
    /// so what the owner applies is exactly what was compared here. Settings
    /// and the keymap share one watch: they live in one directory.
    pub fn start(
        directory: &Path,
        names: &[&str],
        debounce: Duration,
        mut on_change: impl FnMut(&str, Content) + Send + 'static,
    ) -> notify::Result<Watch> {
        // A directory that does not exist cannot be watched, and the first
        // thing a person does is create a file in it.
        fs::create_dir_all(directory).map_err(notify::Error::io)?;

        let directory: PathBuf = directory.to_path_buf();
        let mut seen: HashMap<String, String> = names
            .iter()
            .map(|name| {
                (
                    name.to_string(),
                    Content::read(&directory.join(name)).revision(),
                )
            })
            .collect();

        let watched = directory.clone();
        // An error from the backend (a queue overflow, say) means events were
        // lost, which is one more reason to look — so the result is ignored
        // and the files are compared either way.
        let mut debouncer = new_debouncer(debounce, None, move |_: DebounceEventResult| {
            for (name, revision) in seen.iter_mut() {
                let content = Content::read(&watched.join(name));
                let current = content.revision();
                if *revision != current {
                    *revision = current;
                    on_change(name, content);
                }
            }
        })?;
        debouncer.watch(&directory, RecursiveMode::NonRecursive)?;

        Ok(Watch {
            _debouncer: debouncer,
        })
    }
}
