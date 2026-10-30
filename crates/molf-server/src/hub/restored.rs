//! Sessions brought back from disk at the daemon's start (plan
//! restore.md, step 5): after the holders are taken over and before the
//! first client, so that a window finds every tab its layout names (W12).

use std::{collections::HashSet, path::PathBuf, sync::Arc};

use molf_proto::{Lifecycle, SessionId};
use molf_restore::{Key, OutputState};

use super::Hub;
use crate::{
    cwd::CwdTrack,
    entry::{Entry, Meta},
};

impl Hub {
    /// Every session on disk that no holder kept: with the same id, name
    /// and place in the list, its last output in the engine, and a fresh
    /// shell in its folder. Not over what taking the holders over found
    /// (`Adoption`): a holder left running for a newer daemon, a program
    /// that ended by itself. Whatever is on disk counts as taken for new
    /// sessions from now on.
    pub fn restore_sessions(self: &Arc<Self>, key: Option<&Key>, adoption: &super::holders::Adoption) {
        let ids = self.keeping.ids();
        self.registry.lock().unwrap().reserve(ids.iter().map(|id| SessionId(*id)));
        if !self.keeping.restoring() {
            return;
        }
        let left: HashSet<u64> = adoption.left.iter().chain(&adoption.ended).copied().collect();
        let home = molf_platform::system::home().unwrap_or_else(|| PathBuf::from("/"));
        let mut restored = 0usize;
        for saved in self.keeping.load(key) {
            let id = SessionId(saved.record.id);
            if left.contains(&id.0) || self.registry.lock().unwrap().contains(id) {
                continue;
            }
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
            match self.start_process(&entry, cwd, None, Vec::new(), prelude) {
                Ok(()) => {
                    let listed = self.registry.lock().unwrap().list(id);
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
    }
}
