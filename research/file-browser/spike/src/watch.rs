//! Coalesced invalidation with shared native watches and content reconciliation.
use crate::wire::*;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

pub const RECONCILE_INTERVAL: Duration = Duration::from_secs(60);
pub const FALLBACK_INTERVAL: Duration = Duration::from_secs(3);

pub struct Interests {
    pub owners: BTreeMap<u64, PathBuf>,
    watched: BTreeSet<PathBuf>,
    watcher: Option<RecommendedWatcher>,
    signal: mpsc::SyncSender<()>,
    pub degraded: bool,
}
impl Interests {
    pub fn new(signal: mpsc::SyncSender<()>, lost: Arc<AtomicBool>) -> notify::Result<Self> {
        let wake = signal.clone();
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            if event
                .as_ref()
                .is_ok_and(|event| matches!(event.kind, notify::EventKind::Access(_)))
            {
                return;
            }
            if event.as_ref().is_err()
                || event.as_ref().is_ok_and(|e| {
                    e.need_rescan()
                        || matches!(
                            e.kind,
                            notify::EventKind::Remove(_)
                                | notify::EventKind::Modify(notify::event::ModifyKind::Name(_))
                        )
                })
            {
                lost.store(true, Ordering::Release);
            }
            // A full channel already represents all pending invalidations.
            let _ = signal.try_send(());
        })
        .ok();
        let degraded = watcher.is_none();
        Ok(Self {
            owners: BTreeMap::new(),
            watched: BTreeSet::new(),
            watcher,
            signal: wake,
            degraded,
        })
    }
    pub fn add(&mut self, owner: u64, path: PathBuf) {
        if self.owners.get(&owner) == Some(&path) {
            return;
        }
        self.owners.insert(owner, path);
        self.reconcile(true);
        let _ = self.signal.try_send(());
    }
    pub fn remove(&mut self, owner: u64) {
        self.owners.remove(&owner);
        self.reconcile(false);
        let _ = self.signal.try_send(());
    }
    pub fn watch_count(&self) -> usize {
        self.watched.len()
    }
    pub fn reconcile(&mut self, retry: bool) {
        let desired: BTreeSet<_> = self
            .owners
            .values()
            .filter_map(|p| existing_parent(p))
            .collect();
        for path in self
            .watched
            .difference(&desired)
            .cloned()
            .collect::<Vec<_>>()
        {
            if let Some(watcher) = &mut self.watcher {
                let _ = watcher.unwatch(&path);
            }
            self.watched.remove(&path);
        }
        if !self.degraded || retry {
            self.degraded = false;
            for path in desired
                .difference(&self.watched)
                .cloned()
                .collect::<Vec<_>>()
            {
                if self.watcher.as_mut().is_some_and(|watcher| {
                    watcher.watch(&path, RecursiveMode::NonRecursive).is_ok()
                }) {
                    self.watched.insert(path);
                } else {
                    self.degraded = true;
                }
            }
        }
        if self.owners.is_empty() {
            self.degraded = false;
        }
    }
}
fn existing_parent(path: &Path) -> Option<PathBuf> {
    let mut path = path.to_path_buf();
    while !path.is_dir() {
        if !path.pop() {
            return None;
        }
    }
    Some(path)
}

pub fn start(output: Arc<Mutex<std::io::Stdout>>) -> notify::Result<Arc<Mutex<Interests>>> {
    let (send, receive) = mpsc::sync_channel(1);
    let lost = Arc::new(AtomicBool::new(false));
    let interests = Arc::new(Mutex::new(Interests::new(send, lost.clone())?));
    let shared = interests.clone();
    std::thread::spawn(move || {
        loop {
            let (empty, degraded) = {
                let state = shared.lock().unwrap();
                (state.owners.is_empty(), state.degraded)
            };
            let event = if empty {
                receive
                    .recv()
                    .map_err(|_| mpsc::RecvTimeoutError::Disconnected)
            } else {
                receive.recv_timeout(if degraded {
                    FALLBACK_INTERVAL
                } else {
                    RECONCILE_INTERVAL
                })
            };
            if matches!(event, Err(mpsc::RecvTimeoutError::Disconnected)) {
                break;
            }
            let mut state = shared.lock().unwrap();
            let invalidated = lost.swap(false, Ordering::AcqRel);
            if invalidated {
                for path in std::mem::take(&mut state.watched) {
                    if let Some(watcher) = &mut state.watcher {
                        let _ = watcher.unwatch(&path);
                    }
                }
            }
            state.reconcile(invalidated);
            let owners = state.owners.keys().copied().collect::<Vec<_>>();
            let coverage_lost = state.degraded || invalidated;
            drop(state);
            if !owners.is_empty() {
                crate::watch::emit(
                    &output,
                    &Response::Invalidated {
                        owners,
                        coverage_lost,
                    },
                );
            }
        }
    });
    Ok(interests)
}

pub fn emit(output: &Arc<Mutex<std::io::Stdout>>, response: &Response) {
    use std::io::Write;
    let mut output = output.lock().unwrap();
    if serde_json::to_writer(&mut *output, response).is_ok() {
        let _ = output.write_all(b"\n");
        let _ = output.flush();
    }
}
