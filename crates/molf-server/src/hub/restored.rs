//! Sessions brought back from disk at the daemon's start (DM12d): after the
//! holders are taken over and before the first client, so that a window
//! finds every tab its layout names (W12).

use std::{collections::HashSet, path::PathBuf, sync::Arc};

use molf_proto::{Lifecycle, SessionId};
use molf_restore::{Keys, OnDisk, OutputState};

use super::Hub;
use crate::{
    cwd::CwdTrack,
    entry::{Entry, Meta},
};

impl Hub {
    /// The sessions [`restorable`](Self::restorable) left: with the same
    /// id, name and place in the list, the last output in the engine, and a
    /// fresh shell in its folder. `go_on` is asked before each one: a stop
    /// that came meanwhile starts no more shells only to hang them up. How
    /// many came back.
    pub fn restore_sessions(
        self: &Arc<Self>,
        on_disk: Vec<OnDisk>,
        keys: Option<&Keys>,
        go_on: &mut dyn FnMut() -> bool,
    ) -> usize {
        let home = molf_platform::system::home().unwrap_or_else(|| PathBuf::from("/"));
        // Asked once for all of them: with no window yet it is a round trip
        // to the service manager, and it does not change in between.
        let desktop = self.launcher.desktop();
        let mut restored = 0usize;
        for on_disk in on_disk {
            if !go_on() {
                tracing::info!("a stop came while sessions were brought back; the rest stay on disk");
                break;
            }
            let saved = self.keeping.open(on_disk, keys);
            let id = SessionId(saved.record.id);
            // Its folder, or home when it is gone: never a shell that does
            // not start for want of one.
            let cwd = saved
                .record
                .cwd
                .clone()
                .and_then(|cwd| super::sessions::canonical(&cwd))
                .filter(|cwd| cwd.is_dir())
                .unwrap_or_else(|| home.clone());
            let meta = Meta {
                user_name: saved.record.name.clone(),
                cwd: CwdTrack::new(cwd.clone()),
                cols: saved.record.cols.max(2),
                rows: saved.record.rows.max(1),
                lifecycle: Lifecycle::Running,
                ..Default::default()
            };
            let entry = Entry::with_order(id, meta, saved.record.order);
            self.registry.lock().unwrap().register(entry.clone());
            let prelude = crate::restore::prelude(&saved);
            if matches!(saved.output, OutputState::Kept) {
                tracing::info!(session = %id, "restored without its output: no key to open it");
            }
            match self.start_process(&entry, cwd, None, Vec::new(), prelude, Some(&desktop)) {
                Ok(()) => {
                    let listed = self.registry.lock().unwrap().list_in_order(id);
                    if listed {
                        self.keeping.add(&entry);
                        restored += 1;
                    }
                }
                Err(error) => {
                    tracing::warn!(session = %id, "not restored: {}", error.message.as_deref().unwrap_or("no shell"));
                    self.registry.lock().unwrap().remove(id);
                }
            }
        }
        if restored > 0 {
            tracing::info!(sessions = restored, "brought back from disk");
        }
        restored
    }

    /// What is on disk, without what taking the holders over already
    /// accounts for (`Adoption`): a holder left running for a newer daemon,
    /// a program that ended by itself, a session already taken. Whatever is
    /// on disk counts as taken for new sessions from now on: ids stay
    /// random (D216), and a new one never lands on a session waiting to
    /// come back.
    pub fn restorable(&self, on_disk: Vec<OnDisk>, adoption: &super::holders::Adoption) -> Vec<OnDisk> {
        let mut registry = self.registry.lock().unwrap();
        registry.reserve(on_disk.iter().map(|saved| SessionId(saved.record.id)));
        let left: HashSet<u64> = adoption.left.iter().chain(&adoption.ended).copied().collect();
        on_disk
            .into_iter()
            .filter(|saved| !left.contains(&saved.record.id) && !registry.contains(SessionId(saved.record.id)))
            .collect()
    }
}
