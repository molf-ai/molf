//! The scheduler: who is watching which worktree, when its status is read, and
//! what is published.
//!
//! One thread owns every decision about time. Callers change the shared state
//! under a short lock and wake it; the watcher's callbacks, the status threads
//! and the mutation threads only send it a message. Everything a client hears
//! leaves through that one thread, so events arrive in the order they were
//! decided. Git itself never runs on it, and never under the lock.

use std::{
    collections::{HashMap, VecDeque},
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    time::{Duration, Instant},
};

use molf_proto::{
    CallError, ErrorCode, Freshness, GitEntry, GitOperation, GitOperationKind, GitOutcome, GitRootInfo, GitStatusInfo,
    Observation, RefusedReason, WirePath,
};
use molf_watch::{Observe, Scope, Signal, Subscription, WatchState};

use crate::{
    layout::{self, Layout},
    mutate, porcelain,
    run::{Git, args},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitEvent {
    Status(GitStatusInfo),
    Operation(GitOperation),
}

pub type GitSink = Arc<dyn Fn(GitEvent) + Send + Sync>;

/// When a status is read. Every number here is an assumption of G3/S17, not a
/// measurement (A20); they live in one place so that TS7 has one place to
/// change. None of them is a deadline: a slow git is waited for, not killed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GitPolicy {
    /// Quiet time after the last event before status is read. A save, a
    /// checkout or a build is many events; this makes them one read.
    pub debounce: Duration,
    /// The longest a first event waits while more keep coming. Without it a
    /// process that writes continuously would postpone the read forever.
    pub max_wait: Duration,
    /// The least time between the end of one read and the start of the next
    /// on the same worktree, so a slow status under constant writes does not
    /// become a git process running back to back.
    pub min_gap: Duration,
    /// How often status is re-read with nothing reported, while events work:
    /// the net under an event that never arrived. Counted from the end of the
    /// previous read. S17 `watch.reconcile_interval_seconds`.
    pub reconcile: Duration,
    /// The same, while the watcher says it is not covering the worktree.
    /// Counted from the end of the previous attempt, so a status slower than
    /// the interval is not started twice. S17 `watch.poll_interval_seconds`.
    pub poll: Duration,
}

impl Default for GitPolicy {
    fn default() -> Self {
        Self {
            debounce: Duration::from_millis(200),
            max_wait: Duration::from_secs(1),
            min_gap: Duration::from_millis(200),
            reconcile: Duration::from_secs(60),
            poll: Duration::from_secs(3),
        }
    }
}

/// How many finished operations are remembered for `outcome`. The record is
/// what lets a client that lost a reply ask instead of pressing again; it is
/// not a ledger (PR19). Past this many the oldest is forgotten and asking
/// about it answers "unknown" — which is never retried by itself.
const FINISHED_OPERATIONS_REMEMBERED: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WatchId(u64);

/// For the tests that count git runs and for the measurements of TS7.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GitStats {
    pub status_runs: u64,
    pub git_processes: u64,
    pub watched_roots: usize,
}

#[derive(Debug, Clone)]
pub struct StageRequest {
    pub operation_id: String,
    pub root: PathBuf,
    pub identity: String,
    /// Relative to `root`, as status reports them (absolute paths under the
    /// root are accepted). Explicit: for a rename both names are listed by the
    /// caller, nothing is added to the list here.
    pub paths: Vec<PathBuf>,
    pub expected: Expected,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expected {
    /// Pressed in the list: the status revision the person saw.
    StatusRevision(u64),
    /// Pressed in a diff tab: the exact content the person reviewed, per path,
    /// as `sha256:<hex of the raw bytes>` — [`crate::content_hash`], and the
    /// documents service computes the same string — or `absent`.
    ///
    /// It names the side the action moves. For Stage that is the working file
    /// (for a symlink: the link's text; `absent` for a deleted file). For
    /// Unstage it is the staged blob (`absent` for a staged deletion).
    Content(Vec<(PathBuf, String)>),
    /// A document's reviewed paths and the index that its diff was read against.
    Document { paths: Vec<(PathBuf, String)>, index_version: String, head: Option<String> },
}

#[derive(Debug, Clone)]
pub struct CommitRequest {
    pub operation_id: String,
    pub root: PathBuf,
    pub identity: String,
    pub message: String,
    /// `GitStatusInfo::head` the person saw; `None` for an unborn branch.
    pub expected_head: Option<String>,
    /// `GitStatusInfo::index_version` the person saw.
    pub expected_index: String,
}

enum Msg {
    /// The shared state was changed by a caller; look at it again.
    Wake,
    Emit(GitEvent),
    Signal {
        root: PathBuf,
        generation: u64,
        signal: Signal,
    },
    Refresh(PathBuf),
    StatusDone {
        root: PathBuf,
        generation: u64,
        layout: Option<Layout>,
        result: Result<Snapshot, CallError>,
    },
    MutationDone {
        root: PathBuf,
        operation_id: String,
        outcome: GitOutcome,
    },
    Shutdown,
}

/// What one status run found. Compared whole against the previous one to
/// decide whether there is anything new to say.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    identity: String,
    branch: Option<String>,
    head: Option<String>,
    detached: bool,
    index_version: String,
    in_progress: Option<String>,
    entries: Vec<GitEntry>,
}

struct Dirty {
    first: Instant,
    last: Instant,
    /// Asked for by a person or owed after a mutation: no debounce.
    at_once: bool,
}

struct Root {
    /// A root that is unwatched and watched again is a new subscription; what
    /// was started for the old one must not land in it (G8).
    generation: u64,
    watchers: usize,
    published: GitStatusInfo,
    unsent: bool,
    running: bool,
    dirty: Option<Dirty>,
    last_end: Option<Instant>,
    /// Our own mutation in flight. Ours only: another git process is not
    /// blocked by this and does not block it (G4).
    mutation: Option<String>,
}

struct State {
    policy: GitPolicy,
    roots: HashMap<PathBuf, Root>,
    watches: HashMap<WatchId, PathBuf>,
    operations: HashMap<String, GitOperation>,
    finished: VecDeque<String>,
    /// One counter for all roots, so a revision seen on a root that was
    /// unwatched and watched again can never match by accident.
    next_revision: u64,
    next_generation: u64,
    next_watch: u64,
}

impl State {
    fn root_entry(&mut self, path: &Path) -> &mut Root {
        let next_generation = &mut self.next_generation;
        self.roots.entry(path.to_path_buf()).or_insert_with(|| {
            *next_generation += 1;
            Root::new(path, *next_generation)
        })
    }
}

struct Inner {
    state: Mutex<State>,
    tx: Sender<Msg>,
    processes: Arc<AtomicU64>,
    status_runs: AtomicU64,
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn git(&self, root: &Path) -> Git {
        Git::new(root, self.processes.clone())
    }
}

pub struct GitService {
    inner: Arc<Inner>,
}

impl Drop for GitService {
    fn drop(&mut self) {
        let _ = self.inner.tx.send(Msg::Shutdown);
    }
}

impl GitService {
    pub fn new(observe: Arc<dyn Observe>, policy: GitPolicy, sink: GitSink) -> Arc<Self> {
        let (tx, rx) = channel();
        let inner = Arc::new(Inner {
            state: Mutex::new(State {
                policy,
                roots: HashMap::new(),
                watches: HashMap::new(),
                operations: HashMap::new(),
                finished: VecDeque::new(),
                next_revision: 1,
                next_generation: 1,
                next_watch: 1,
            }),
            tx,
            processes: Arc::new(AtomicU64::new(0)),
            status_runs: AtomicU64::new(0),
        });
        let scheduler = Scheduler { inner: inner.clone(), observe, sink, subs: HashMap::new() };
        std::thread::Builder::new()
            .name("molf-git".into())
            .spawn(move || scheduler.run(rx))
            .expect("the git scheduler thread");
        Arc::new(Self { inner })
    }

    /// S17, applied live.
    pub fn set_intervals(&self, reconcile: Duration, poll: Duration) {
        let mut state = self.inner.lock();
        state.policy.reconcile = reconcile;
        state.policy.poll = poll;
        drop(state);
        let _ = self.inner.tx.send(Msg::Wake);
    }

    /// PR18/G10: the worktree nearest to `source` and the pins, each checked.
    /// Reads a few small files per root on the calling thread and starts no
    /// process; call it off the connection thread if the pins may sit on a
    /// filesystem that can hang.
    pub fn context(&self, source: Option<&Path>, pins: &[PathBuf]) -> Vec<GitRootInfo> {
        layout::context(source, pins)
    }

    /// The first watcher of a root starts its observation and its first status;
    /// `Loading` is published at once and is what `last_status` answers until
    /// the read is back. Later watchers share all of it.
    pub fn watch(&self, root: &Path) -> WatchId {
        let mut state = self.inner.lock();
        let id = WatchId(state.next_watch);
        state.next_watch += 1;
        state.watches.insert(id, root.to_path_buf());
        let entry = state.root_entry(root);
        entry.watchers += 1;
        if entry.watchers == 1 {
            entry.mark_dirty(true);
            entry.unsent = false;
            let _ = self.inner.tx.send(Msg::Emit(GitEvent::Status(entry.published.clone())));
        }
        drop(state);
        let _ = self.inner.tx.send(Msg::Wake);
        id
    }

    pub fn unwatch(&self, id: WatchId) {
        {
            let mut guard = self.inner.lock();
            let state = &mut *guard;
            let Some(path) = state.watches.remove(&id) else { return };
            if let Some(root) = state.roots.get_mut(&path) {
                root.watchers = root.watchers.saturating_sub(1);
                if root.watchers == 0 {
                    // Forgotten either way: what was read for these watchers
                    // is not shown to the next ones, and a read still in
                    // flight finds no generation to land in (G8). A mutation
                    // of ours that is still running keeps its place, so the
                    // root stays busy.
                    match root.mutation.take() {
                        None => {
                            state.roots.remove(&path);
                        }
                        Some(mutation) => {
                            state.next_generation += 1;
                            *root = Root::new(&path, state.next_generation);
                            root.mutation = Some(mutation);
                        }
                    }
                }
            }
        }
        let _ = self.inner.tx.send(Msg::Wake);
    }

    /// An explicit Refresh: through the same scheduler as everything else, so
    /// it joins a read that is under way instead of starting a second one. It
    /// is also one of the two moments a refused native watch is tried again.
    pub fn refresh(&self, root: &Path) {
        let _ = self.inner.tx.send(Msg::Refresh(root.to_path_buf()));
    }

    pub fn last_status(&self, root: &Path) -> Option<GitStatusInfo> {
        let state = self.inner.lock();
        state.roots.get(root).filter(|root| root.watchers > 0).map(|root| root.published.clone())
    }

    /// `Ok` means accepted, not done: the outcome arrives through the sink.
    pub fn stage(&self, request: StageRequest) -> Result<(), CallError> {
        self.stage_or_unstage(GitOperationKind::Stage, request)
    }

    pub fn unstage(&self, request: StageRequest) -> Result<(), CallError> {
        self.stage_or_unstage(GitOperationKind::Unstage, request)
    }

    fn stage_or_unstage(&self, kind: GitOperationKind, request: StageRequest) -> Result<(), CallError> {
        let revision = match request.expected {
            Expected::StatusRevision(revision) => Some(revision),
            Expected::Content(_) | Expected::Document { .. } => None,
        };
        if !self.admit(kind, &request.operation_id, &request.root, revision)? {
            return Ok(());
        }
        let expected_index = if let Expected::Document { index_version, .. } = &request.expected {
            Some(index_version.clone())
        } else { revision.and_then(|revision| {
            self.last_status(&request.root)
                .filter(|status| status.revision == revision)
                .map(|status| status.index_version.clone())
        }) };
        let git = self.inner.git(&request.root);
        self.carry_out(request.root.clone(), request.operation_id.clone(), move || {
            if revision.is_some() && expected_index.is_none() {
                return GitOutcome::Failed { error: CallError::new(ErrorCode::Stale) };
            }
            let result = match kind {
                GitOperationKind::Unstage => mutate::unstage(&git, &request, expected_index.as_deref()),
                _ => mutate::stage(&git, &request, expected_index.as_deref()),
            };
            match result {
                Ok(()) => GitOutcome::Succeeded { commit: None },
                Err(error) if error.code == ErrorCode::Unknown => GitOutcome::Unknown,
                Err(error) => GitOutcome::Failed { error },
            }
        });
        Ok(())
    }

    pub fn commit(&self, request: CommitRequest) -> Result<(), CallError> {
        if request.message.trim().is_empty() {
            return Err(CallError::refused(RefusedReason::NothingToCommit));
        }
        if !self.admit(GitOperationKind::Commit, &request.operation_id, &request.root, None)? {
            return Ok(());
        }
        let git = self.inner.git(&request.root);
        self.carry_out(request.root.clone(), request.operation_id.clone(), move || mutate::commit(&git, &request));
        Ok(())
    }

    /// While it is remembered in this run. `None` afterwards, which the caller
    /// reports as unknown and does not turn into a second attempt (PR19).
    pub fn outcome(&self, operation_id: &str) -> Option<GitOperation> {
        self.inner.lock().operations.get(operation_id).cloned()
    }

    /// Accepted operations that have not finished. The daemon asks before it
    /// exits for idleness: a commit whose window closed is still a commit.
    pub fn has_work(&self) -> bool {
        self.inner.lock().operations.values().any(|operation| operation.outcome == GitOutcome::Running)
    }

    pub fn stats(&self) -> GitStats {
        GitStats {
            status_runs: self.inner.status_runs.load(Ordering::Relaxed),
            git_processes: self.inner.processes.load(Ordering::Relaxed),
            watched_roots: self.inner.lock().roots.values().filter(|root| root.watchers > 0).count(),
        }
    }

    /// `Ok(false)`: this id is already known — nothing starts, and what is
    /// known about it is sent again, for the caller whose reply got lost.
    fn admit(
        &self,
        kind: GitOperationKind,
        operation_id: &str,
        root: &Path,
        revision: Option<u64>,
    ) -> Result<bool, CallError> {
        let mut state = self.inner.lock();
        if let Some(known) = state.operations.get(operation_id) {
            let _ = self.inner.tx.send(Msg::Emit(GitEvent::Operation(known.clone())));
            return Ok(false);
        }
        let existing = state.roots.get(root);
        if existing.is_some_and(|root| root.mutation.is_some()) {
            return Err(CallError::refused(RefusedReason::Busy));
        }
        if let Some(expected) = revision {
            // Pressed against a list: it must be the list that is published
            // now. No list at all (nobody watches) is as stale as it gets.
            let actual = existing.filter(|root| root.watchers > 0).map(|root| root.published.revision);
            if actual != Some(expected) {
                let actual = actual.map_or_else(|| "unwatched".to_string(), |revision| revision.to_string());
                return Err(CallError::mismatch(ErrorCode::Stale, expected, actual));
            }
        }
        state.root_entry(root).mutation = Some(operation_id.to_string());
        let operation = GitOperation {
            operation_id: operation_id.to_string(),
            root: WirePath::from(root),
            kind,
            outcome: GitOutcome::Running,
        };
        state.operations.insert(operation_id.to_string(), operation.clone());
        let _ = self.inner.tx.send(Msg::Emit(GitEvent::Operation(operation)));
        Ok(true)
    }

    fn carry_out(&self, root: PathBuf, operation_id: String, work: impl FnOnce() -> GitOutcome + Send + 'static) {
        let tx = self.inner.tx.clone();
        let (done_root, done_id) = (root.clone(), operation_id.clone());
        let spawned = std::thread::Builder::new().name("molf-git-mutation".into()).spawn(move || {
            // A panic must not leave the operation "running" and the worktree
            // busy for ever. What it did before it panicked is not known.
            let outcome = catch_unwind(AssertUnwindSafe(work)).unwrap_or(GitOutcome::Unknown);
            let _ = tx.send(Msg::MutationDone { root: done_root, operation_id: done_id, outcome });
        });
        if let Err(error) = spawned {
            // Nothing ran, and that is known.
            let outcome = GitOutcome::Failed { error: CallError::failed(format!("cannot start a thread: {error}")) };
            let _ = self.inner.tx.send(Msg::MutationDone { root, operation_id, outcome });
        }
    }
}

impl Root {
    fn new(path: &Path, generation: u64) -> Self {
        Self {
            generation,
            watchers: 0,
            published: GitStatusInfo { root: WirePath::from(path), ..Default::default() },
            unsent: false,
            running: false,
            dirty: None,
            last_end: None,
            mutation: None,
        }
    }

    fn mark_dirty(&mut self, at_once: bool) {
        let now = Instant::now();
        let dirty = self.dirty.get_or_insert(Dirty { first: now, last: now, at_once });
        dirty.last = now;
        dirty.at_once |= at_once;
        // What is shown may be behind from this moment, and says so until the
        // read that is now owed comes back.
        self.set_freshness(Freshness::Stale);
    }

    fn set_freshness(&mut self, freshness: Freshness) {
        // `Loading` and `Error` are not upgraded to `Stale`: there is nothing
        // shown to be stale yet, and an error stays an error until a read
        // succeeds.
        if freshness == Freshness::Stale && self.published.freshness != Freshness::Fresh {
            return;
        }
        if self.published.freshness != freshness {
            self.published.freshness = freshness;
            self.unsent = true;
        }
    }

    fn polling(&self) -> bool {
        self.published.observation != Observation::Native
    }

    /// When the next status of this root should start.
    fn due(&self, policy: &GitPolicy, now: Instant) -> Instant {
        let wanted = match &self.dirty {
            Some(dirty) if dirty.at_once => dirty.first,
            Some(dirty) => (dirty.first + policy.max_wait).min(dirty.last + policy.debounce),
            None => {
                let interval = if self.polling() { policy.poll } else { policy.reconcile };
                self.last_end.map_or(now, |end| end + interval)
            }
        };
        self.last_end.map_or(wanted, |end| wanted.max(end + policy.min_gap))
    }

    fn apply(&mut self, snapshot: Snapshot, next_revision: &mut u64) {
        let published = &mut self.published;
        let same = published.revision != 0
            && published.identity == snapshot.identity
            && published.branch == snapshot.branch
            && published.head == snapshot.head
            && published.detached == snapshot.detached
            && published.index_version == snapshot.index_version
            && published.in_progress == snapshot.in_progress
            && published.entries == snapshot.entries;
        if !same {
            published.revision = *next_revision;
            *next_revision += 1;
            published.identity = snapshot.identity;
            published.branch = snapshot.branch;
            published.head = snapshot.head;
            published.detached = snapshot.detached;
            published.index_version = snapshot.index_version;
            published.in_progress = snapshot.in_progress;
            published.entries = snapshot.entries;
            self.unsent = true;
        }
        if self.published.error.take().is_some() {
            self.unsent = true;
        }
        // Events that arrived while git was reading mean the answer may
        // already be behind; it is published as such and read again.
        let freshness = if self.dirty.is_some() { Freshness::Stale } else { Freshness::Fresh };
        if self.published.freshness != freshness {
            self.published.freshness = freshness;
            self.unsent = true;
        }
    }

    /// The entries stay: a read that failed is not a clean tree (G3).
    fn fail(&mut self, error: CallError) {
        if self.published.freshness != Freshness::Error || self.published.error.as_ref() != Some(&error) {
            self.published.freshness = Freshness::Error;
            self.published.error = Some(error);
            self.unsent = true;
        }
    }
}

struct RootSubs {
    generation: u64,
    subs: Vec<(Scope, Subscription)>,
}

struct Scheduler {
    inner: Arc<Inner>,
    observe: Arc<dyn Observe>,
    sink: GitSink,
    /// Owned by this thread alone: subscribing and dropping talk to the
    /// watcher, and that is not done under the state lock.
    subs: HashMap<PathBuf, RootSubs>,
}

impl Scheduler {
    fn run(mut self, rx: Receiver<Msg>) {
        let mut deadline: Option<Instant> = None;
        loop {
            let first = match deadline {
                None => match rx.recv() {
                    Ok(msg) => Some(msg),
                    Err(_) => return,
                },
                Some(at) => match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                    Ok(msg) => Some(msg),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                },
            };
            let mut events = Vec::new();
            for msg in first.into_iter().chain(std::iter::from_fn(|| rx.try_recv().ok())).collect::<Vec<_>>() {
                if matches!(msg, Msg::Shutdown) {
                    return;
                }
                self.handle(msg, &mut events);
            }
            self.sync_subscriptions();
            deadline = self.tick(&mut events);
            for event in events {
                (self.sink)(event);
            }
        }
    }

    fn handle(&mut self, msg: Msg, events: &mut Vec<GitEvent>) {
        match msg {
            Msg::Wake | Msg::Shutdown => {}
            Msg::Emit(event) => events.push(event),
            Msg::Signal { root, generation, signal } => {
                self.refresh_observation(&root);
                if let Some(entry) =
                    self.inner.lock().roots.get_mut(&root).filter(|entry| entry.generation == generation)
                {
                    // Lost coverage and its return both mean "what is shown
                    // was not watched for a while": stale now, read now.
                    entry.mark_dirty(signal != Signal::Changed);
                }
            }
            Msg::Refresh(root) => {
                let degraded = self.subs.get(&root).is_some_and(|subs| {
                    subs.subs
                        .iter()
                        .any(|(_, sub)| matches!(sub.state(), WatchState::Polling { reason } if reason != "configured"))
                });
                if degraded {
                    // A new subscription is what makes the watcher try native
                    // observation again (A19); a timer never does.
                    self.subs.remove(&root);
                }
                if let Some(entry) = self.inner.lock().roots.get_mut(&root).filter(|entry| entry.watchers > 0) {
                    entry.mark_dirty(true);
                }
            }
            Msg::StatusDone { root, generation, layout, result } => {
                {
                    let mut guard = self.inner.lock();
                    let state = &mut *guard;
                    // A result for a subscription that is gone, or for the one
                    // before this one, is nobody's (G8).
                    let Some(entry) = state.roots.get_mut(&root).filter(|entry| entry.generation == generation) else {
                        return;
                    };
                    entry.running = false;
                    entry.last_end = Some(Instant::now());
                    match result {
                        Ok(snapshot) => entry.apply(snapshot, &mut state.next_revision),
                        Err(error) => entry.fail(error),
                    }
                }
                // The status is what finds out where the git data lives, and
                // which branch HEAD is on now; the watches follow it.
                if let Some(layout) = layout
                    && let Some(subs) = self.subs.get_mut(&root).filter(|subs| subs.generation == generation)
                {
                    let wanted = layout.scopes();
                    subs.subs.retain(|(scope, _)| wanted.contains(scope));
                    for scope in wanted {
                        if !subs.subs.iter().any(|(held, _)| *held == scope) {
                            let subscription =
                                subscribe(&self.observe, &self.inner.tx, &root, generation, scope.clone());
                            subs.subs.push((scope, subscription));
                        }
                    }
                }
                self.refresh_observation(&root);
            }
            Msg::MutationDone { root, operation_id, outcome } => {
                let mut state = self.inner.lock();
                if let Some(operation) = state.operations.get_mut(&operation_id) {
                    operation.outcome = outcome;
                    events.push(GitEvent::Operation(operation.clone()));
                }
                state.finished.push_back(operation_id);
                while state.finished.len() > FINISHED_OPERATIONS_REMEMBERED {
                    if let Some(forgotten) = state.finished.pop_front() {
                        state.operations.remove(&forgotten);
                    }
                }
                if let Some(entry) = state.roots.get_mut(&root) {
                    entry.mutation = None;
                    if entry.watchers == 0 {
                        state.roots.remove(&root);
                    } else {
                        entry.mark_dirty(true);
                    }
                }
            }
        }
    }

    fn refresh_observation(&self, root: &Path) {
        let Some(observation) = self.observation(root) else { return };
        if let Some(entry) = self.inner.lock().roots.get_mut(root)
            && entry.published.observation != observation
        {
            entry.published.observation = observation;
            entry.unsent = true;
        }
    }

    /// `None` when nothing is subscribed for the root.
    fn observation(&self, root: &Path) -> Option<Observation> {
        let subs = self.subs.get(root)?;
        let polling = subs.subs.iter().find_map(|(_, sub)| match sub.state() {
            WatchState::Native => None,
            WatchState::Polling { reason } => Some(reason),
        });
        Some(match polling {
            None => Observation::Native,
            Some(reason) => Observation::Polling { reason: reason.to_string() },
        })
    }

    /// Brings the subscriptions in line with who is watched. The last unwatch
    /// of a root drops everything held for it here (G3).
    fn sync_subscriptions(&mut self) {
        let watched: HashMap<PathBuf, u64> = {
            let state = self.inner.lock();
            state
                .roots
                .iter()
                .filter(|(_, root)| root.watchers > 0)
                .map(|(path, root)| (path.clone(), root.generation))
                .collect()
        };
        self.subs.retain(|path, subs| watched.get(path) == Some(&subs.generation));
        for (path, generation) in watched {
            if self.subs.contains_key(&path) {
                continue;
            }
            // The worktree is watched from the first moment; where its git
            // data lives is learned by the first status, which adds the rest.
            let scope = Scope::Tree { root: path.clone() };
            let subscription = subscribe(&self.observe, &self.inner.tx, &path, generation, scope.clone());
            self.subs.insert(path.clone(), RootSubs { generation, subs: vec![(scope, subscription)] });
            self.refresh_observation(&path);
        }
    }

    /// Starts what is due, collects what is to be published, and answers when
    /// to look again.
    fn tick(&mut self, events: &mut Vec<GitEvent>) -> Option<Instant> {
        let now = Instant::now();
        let mut next: Option<Instant> = None;
        let mut start = Vec::new();
        let mut state = self.inner.lock();
        let policy = state.policy;
        for (path, root) in state.roots.iter_mut() {
            if std::mem::take(&mut root.unsent) && root.watchers > 0 {
                events.push(GitEvent::Status(root.published.clone()));
            }
            // One status per worktree. An event during it has set `dirty`, and
            // that is the whole queue: one more run when this one is back.
            if root.watchers == 0 || root.running {
                continue;
            }
            let due = root.due(&policy, now);
            if due <= now {
                root.running = true;
                root.dirty = None;
                start.push((path.clone(), root.generation));
            } else {
                next = Some(next.map_or(due, |at| at.min(due)));
            }
        }
        drop(state);
        for (root, generation) in start {
            self.start_status(root, generation);
        }
        next
    }

    fn start_status(&self, root: PathBuf, generation: u64) {
        self.inner.status_runs.fetch_add(1, Ordering::Relaxed);
        let git = self.inner.git(&root);
        let tx = self.inner.tx.clone();
        let done_root = root.clone();
        let spawned = std::thread::Builder::new().name("molf-git-status".into()).spawn(move || {
            let (layout, result) = catch_unwind(AssertUnwindSafe(|| read_status(&git)))
                .unwrap_or_else(|_| (None, Err(CallError::failed("the status reader panicked"))));
            let _ = tx.send(Msg::StatusDone { root: done_root, generation, layout, result });
        });
        if let Err(error) = spawned {
            let result = Err(CallError::failed(format!("cannot start a thread: {error}")));
            let _ = self.inner.tx.send(Msg::StatusDone { root, generation, layout: None, result });
        }
    }
}

fn subscribe(observe: &Arc<dyn Observe>, tx: &Sender<Msg>, root: &Path, generation: u64, scope: Scope) -> Subscription {
    let (tx, root) = (tx.clone(), root.to_path_buf());
    // A19: the callback passes the signal on and does nothing else.
    observe.subscribe(
        scope,
        Arc::new(move |signal| {
            let _ = tx.send(Msg::Signal { root: root.clone(), generation, signal });
        }),
    )
}

/// One full status of one worktree (G3), with the versions a later Commit is
/// checked against read *before* it — see `layout::index_version`.
fn read_status(git: &Git) -> (Option<Layout>, Result<Snapshot, CallError>) {
    // Twice at most: if the worktree was replaced while git was reading, what
    // came back describes neither the old nor the new one.
    for _ in 0..2 {
        let layout = match layout::layout(git.root()) {
            Ok(layout) => layout,
            Err(problem) => return (None, Err(problem.error())),
        };
        let index_version = layout::index_version(&layout.git_dir);
        let in_progress = layout::in_progress(&layout.git_dir);
        let head = match mutate::head(git) {
            Ok(head) => head,
            Err(error) => return (Some(layout), Err(error)),
        };
        let finished = match git.read(&args(&["status", "--porcelain=v1", "-z", "-b", "-uall"])) {
            Ok(finished) if finished.ok() => finished,
            Ok(finished) => return (Some(layout), Err(finished.failure("git status"))),
            Err(error) => return (Some(layout), Err(error)),
        };
        let parsed = porcelain::parse(&finished.stdout);
        match layout::layout(git.root()) {
            Ok(after) if after.identity == layout.identity => {
                let snapshot = Snapshot {
                    identity: after.identity.clone(),
                    branch: parsed.branch,
                    head,
                    detached: parsed.detached,
                    index_version,
                    in_progress,
                    entries: parsed.entries,
                };
                return (Some(after), Ok(snapshot));
            }
            _ => continue,
        }
    }
    (None, Err(CallError::new(ErrorCode::Stale).with_message("the worktree kept changing identity while it was read")))
}
