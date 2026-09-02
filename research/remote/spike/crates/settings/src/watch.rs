//! Noticing that the file changed.
//!
//! The trap here is well known and everyone steps in it once: editors do not
//! write files, they replace them — write a temporary, `rename` over the
//! original. An inotify watch on the *file* follows the old inode and goes
//! quiet forever. So the watch is on the **directory**, and the file name is a
//! filter.

use std::{
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, channel},
    time::Duration,
};

use anyhow::Result;
use notify::RecursiveMode;
use notify_debouncer_full::{DebounceEventResult, Debouncer, RecommendedCache, new_debouncer};

pub struct Watcher {
    /// Dropping the debouncer stops the thread, so it has to stay alive.
    _debouncer: Debouncer<notify::RecommendedWatcher, RecommendedCache>,
    pub changes: Receiver<PathBuf>,
}

/// Watch a directory, report changes to the named files.
///
/// The debounce is what keeps a "save" from arriving three times: one write is
/// several syscalls, and every editor spells that differently.
pub fn watch(directory: &Path, names: Vec<String>, debounce: Duration) -> Result<Watcher> {
    let (sender, changes) = channel();

    let mut debouncer = new_debouncer(debounce, None, move |result: DebounceEventResult| {
        let Ok(events) = result else { return };
        for event in events {
            for path in &event.paths {
                let matches = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| names.iter().any(|wanted| wanted == name));
                if matches {
                    let _ = sender.send(path.clone());
                }
            }
        }
    })?;

    debouncer.watch(directory, RecursiveMode::NonRecursive)?;

    Ok(Watcher { _debouncer: debouncer, changes })
}
