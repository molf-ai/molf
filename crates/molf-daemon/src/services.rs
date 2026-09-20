//! Git, documents and file observation, wired to the clients that asked
//! (DM19).
//!
//! The services know nothing about connections: they publish into a sink. This
//! is where a status of a worktree finds the clients watching that worktree,
//! and where a document finds the one client that opened it. When a client
//! goes away, everything it was interested in is released here — a status that
//! nobody looks at is a status nobody computes (G3).

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
};

use molf_documents::{DocKey, DocPolicy, Documents};
use molf_git::{GitEvent, GitPolicy, GitService, WatchId};
use molf_proto::{
    CallError, ErrorCode, GitContextSource, GitOperation, GitRootInfo, SessionId, Update, WirePath,
};
use molf_watch::{Observe, Watcher};

use crate::{
    config::Config,
    hub::{Hub, Outbox, canonical},
};

struct ContextWatch {
    revision: u64,
    source: GitContextSource,
    pins: Vec<PathBuf>,
    last: Vec<GitRootInfo>,
}

#[derive(Default)]
struct ClientState {
    outbox: Option<Outbox>,
    /// `None` while the service is still being asked: the slot exists first,
    /// so that the first status it publishes already finds this client.
    git_watches: HashMap<PathBuf, Option<WatchId>>,
    contexts: HashMap<u32, ContextWatch>,
}

#[derive(Default)]
struct Routing {
    clients: HashMap<u64, ClientState>,
    /// Who started an operation: its outcome goes to them even if they have
    /// stopped watching the root in the meantime (PR19).
    operations: HashMap<String, u64>,
}

pub struct Services {
    pub watcher: Arc<Watcher>,
    pub git: Arc<GitService>,
    pub documents: Arc<Documents>,
    routing: Arc<Mutex<Routing>>,
    hub: Weak<Hub>,
}

impl Services {
    pub fn start(hub: &Arc<Hub>, config: &Config) -> Arc<Self> {
        let watcher = Watcher::new(config.watch_mode);
        let observe: Arc<dyn Observe> = watcher.clone();
        let routing: Arc<Mutex<Routing>> = Default::default();

        let git_routing = routing.clone();
        let git = GitService::new(
            observe.clone(),
            GitPolicy::default(),
            Arc::new(move |event| match event {
                GitEvent::Status(status) => {
                    let routing = git_routing.lock().unwrap();
                    for client in routing.clients.values() {
                        if client.git_watches.contains_key(status.root.as_path())
                            && let Some(outbox) = &client.outbox
                        {
                            outbox.update(Update::GitStatus(status.clone()));
                        }
                    }
                }
                GitEvent::Operation(operation) => {
                    let mut routing = git_routing.lock().unwrap();
                    let finished = !matches!(operation.outcome, molf_proto::GitOutcome::Running);
                    let owner = if finished {
                        routing.operations.remove(&operation.operation_id)
                    } else {
                        routing.operations.get(&operation.operation_id).copied()
                    };
                    if let Some(outbox) = owner.and_then(|c| routing.clients.get(&c)).and_then(|c| c.outbox.as_ref()) {
                        outbox.update(Update::GitOperation(operation));
                    }
                }
            }),
        );

        let doc_routing = routing.clone();
        let documents = Documents::new(
            observe,
            DocPolicy::default(),
            Arc::new(move |key: DocKey, state| {
                let routing = doc_routing.lock().unwrap();
                if let Some(outbox) = routing.clients.get(&key.client).and_then(|c| c.outbox.as_ref()) {
                    outbox.update(Update::Document(state));
                }
            }),
        );

        let services = Arc::new(Self { watcher, git, documents, routing, hub: Arc::downgrade(hub) });
        services.apply_config(config);
        services
    }

    /// New intervals apply without touching any pty; a new mode recreates the
    /// subscriptions under new generations (S17).
    pub fn apply_config(&self, config: &Config) {
        self.watcher.set_mode(config.watch_mode);
        self.git.set_intervals(config.reconcile_interval, config.poll_interval);
        self.documents.set_intervals(config.reconcile_interval, config.poll_interval);
    }

    pub fn has_work(&self) -> bool {
        self.git.has_work() || self.documents.has_work()
    }

    pub fn add_client(&self, client: u64, outbox: Outbox) {
        self.routing.lock().unwrap().clients.entry(client).or_default().outbox = Some(outbox);
    }

    /// The connection is gone: its subscriptions and what they cost go with it
    /// (DM19). An accepted commit is not among them — it runs to its end.
    pub fn remove_client(&self, client: u64) {
        let removed = self.routing.lock().unwrap().clients.remove(&client);
        if let Some(state) = removed {
            for id in state.git_watches.into_values().flatten() {
                self.git.unwatch(id);
            }
        }
        self.documents.close_client(client);
    }

    // ------------------------------------------------------------ git context (PR18)

    fn resolve_context(&self, source: &GitContextSource, pins: &[PathBuf]) -> Vec<GitRootInfo> {
        let from = match source {
            GitContextSource::Session { session } => {
                self.hub.upgrade().and_then(|hub| hub.get(*session)).map(|e| e.meta.lock().unwrap().cwd.clone())
            }
            GitContextSource::Path { path } => Some(path.0.clone()),
            GitContextSource::None | GitContextSource::Unknown => None,
        };
        self.git.context(from.as_deref(), pins)
    }

    pub fn watch_context(&self, client: u64, id: u32, revision: u64, source: GitContextSource, pins: Vec<WirePath>) {
        // A pin is a path the person chose; canonical once, on the way in. One
        // that cannot be resolved is kept as typed and reported missing, never
        // replaced by something else (A17).
        let pins: Vec<PathBuf> = pins.into_iter().map(|p| canonical(p.as_path()).unwrap_or(p.0)).collect();
        let roots = self.resolve_context(&source, &pins);
        let mut routing = self.routing.lock().unwrap();
        let Some(state) = routing.clients.get_mut(&client) else { return };
        if let Some(outbox) = &state.outbox {
            outbox.update(Update::GitContext { id, revision, roots: roots.clone(), resolved_pins: pins.iter().map(WirePath::new).collect() });
        }
        state.contexts.insert(id, ContextWatch { revision, source, pins, last: roots });
    }

    pub fn refresh_context(&self, client: u64, id: u32) {
        self.recompute(|c, i, _| c == client && i == id, true);
    }

    pub fn unwatch_context(&self, client: u64, id: u32) {
        if let Some(state) = self.routing.lock().unwrap().clients.get_mut(&client) {
            state.contexts.remove(&id);
        }
    }

    /// A session moved to another folder: contexts that follow it may now
    /// point at another worktree. Sent only when the answer differs.
    pub fn session_moved(&self, session: SessionId) {
        self.recompute(
            |_, _, watch| matches!(&watch.source, GitContextSource::Session { session: s } if *s == session),
            false,
        );
    }

    fn recompute(&self, select: impl Fn(u64, u32, &ContextWatch) -> bool, force: bool) {
        let targets: Vec<(u64, u32, GitContextSource, Vec<PathBuf>)> = {
            let routing = self.routing.lock().unwrap();
            routing
                .clients
                .iter()
                .flat_map(|(client, state)| state.contexts.iter().map(move |(id, watch)| (*client, *id, watch)))
                .filter(|(client, id, watch)| select(*client, *id, watch))
                .map(|(client, id, watch)| (client, id, watch.source.clone(), watch.pins.clone()))
                .collect()
        };
        for (client, id, source, pins) in targets {
            // Resolved outside the lock: it reads files.
            let roots = self.resolve_context(&source, &pins);
            let mut routing = self.routing.lock().unwrap();
            let Some(state) = routing.clients.get_mut(&client) else { continue };
            let Some(watch) = state.contexts.get_mut(&id) else { continue };
            // The subscription was replaced while we were reading: this
            // answer belongs to a question nobody is asking any more.
            if watch.source != source || watch.pins != pins {
                continue;
            }
            if !force && watch.last == roots {
                continue;
            }
            watch.last = roots.clone();
            let revision = watch.revision;
            if let Some(outbox) = &state.outbox {
                outbox.update(Update::GitContext { id, revision, roots, resolved_pins: pins.iter().map(WirePath::new).collect() });
            }
        }
    }

    // ------------------------------------------------------------ git status (PR19)

    pub fn watch_root(&self, client: u64, root: &Path) {
        let root = canonical(root).unwrap_or_else(|| root.to_path_buf());
        let mut routing = self.routing.lock().unwrap();
        let Some(state) = routing.clients.get_mut(&client) else { return };
        if state.git_watches.contains_key(&root) {
            // Already watching: hand over what is known so a panel that was
            // just reopened does not sit on "loading".
            if let (Some(status), Some(outbox)) = (self.git.last_status(&root), &state.outbox) {
                outbox.update(Update::GitStatus(status));
            }
            return;
        }
        state.git_watches.insert(root.clone(), None);
        drop(routing);
        let id = self.git.watch(&root);
        let mut routing = self.routing.lock().unwrap();
        match routing.clients.get_mut(&client).and_then(|s| s.git_watches.get_mut(&root)) {
            Some(slot) => *slot = Some(id),
            // The client left in between.
            None => self.git.unwatch(id),
        }
    }

    pub fn unwatch_root(&self, client: u64, root: &Path) {
        let root = canonical(root).unwrap_or_else(|| root.to_path_buf());
        let id = self.routing.lock().unwrap().clients.get_mut(&client).and_then(|s| s.git_watches.remove(&root));
        if let Some(id) = id.flatten() {
            self.git.unwatch(id);
        }
    }

    pub fn refresh_root(&self, root: &Path) {
        let root = canonical(root).unwrap_or_else(|| root.to_path_buf());
        self.git.refresh(&root);
    }

    /// Remembers who asked, so the outcome finds them.
    pub fn own_operation(&self, client: u64, operation_id: &str) -> Result<(), CallError> {
        let mut routing = self.routing.lock().unwrap();
        if routing.operations.contains_key(operation_id) {
            return Err(CallError::refused(molf_proto::RefusedReason::Busy));
        }
        routing.operations.insert(operation_id.to_string(), client);
        Ok(())
    }

    pub fn disown_operation(&self, operation_id: &str) {
        self.routing.lock().unwrap().operations.remove(operation_id);
    }

    pub fn outcome(&self, operation_id: &str) -> Result<GitOperation, CallError> {
        // Past this run, or past the service's memory, the honest answer is
        // that nobody knows — and nothing is retried on that (PR19).
        self.git.outcome(operation_id).ok_or_else(|| CallError::new(ErrorCode::Unknown))
    }
}
