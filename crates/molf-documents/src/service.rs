//! The service: which documents and folders are open, when each is read
//! again, and what is published.
//!
//! Three kinds of thread meet here and none of them waits for another:
//!
//! - **callers** (the daemon's connection handlers) only touch the table
//!   below: no disk, no git, no parsing;
//! - **workers** (`pool`) do every read, and take the lock only to place
//!   subscriptions and to hand a result over;
//! - **one scheduler** turns signals and deadlines into jobs. A watcher's
//!   callback does nothing but send on a channel (A19), so no lock of ours is
//!   ever taken on a watcher's thread, and subscriptions are created and
//!   dropped outside the lock — the two rules that make a lock-order cycle
//!   with a watcher's own lock impossible.
//!
//! The sink and a folder's `on_change` are called **with the table locked**.
//! That is what makes the promises about ordering and about `close` simple
//! and true: states of one document leave in the order they were decided, and
//! once `close` returns nothing more is published for that key. The price is
//! a contract, the same one the watcher asks of us: the sink only passes the
//! state on (to a connection's queue), and never calls back into `Documents`.

use std::{
    collections::HashMap,
    mem,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use molf_proto::{
    CallError, DiffSide, DirectoryListing, DocumentBody, DocumentSource, DocumentState, DocumentStatus, Observation,
};
use molf_watch::{Observe, Signal, Subscription, WatchState};

use crate::{
    directory,
    file::CheapSig,
    language,
    paths::{Located, PlanBuilder, WatchPlan, check_root, clean_relative, locate},
    policy::DocPolicy,
    pool::Pool,
    read::{self, Fingerprint, Header, Outcome, ReadRequest, Source, Versions},
};

/// A document is named by the connection that opened it and the id that
/// connection chose (PR11).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct DocKey {
    pub client: u64,
    pub document: u64,
}

/// Where states go. Called with the service's table locked: it must only hand
/// the state on, and must not call into `Documents`.
pub type DocSink = Arc<dyn Fn(DocKey, DocumentState) + Send + Sync>;

/// What a revision of a document showed, for a Stage pressed in its tab (G4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Captured {
    pub base: Option<molf_git::ReviewBase>,
    pub reviewed: Vec<(PathBuf, String)>,
    pub root: PathBuf,
    pub path: PathBuf,
    pub orig_path: Option<PathBuf>,
    /// `None` for a plain file.
    pub side: Option<DiffSide>,
    /// `sha256:<hex of the raw bytes>` of the working file, or `absent`.
    /// Empty for a Staged diff, which never reads the working file.
    pub worktree_version: String,
    /// Raw index bytes hashed before decoding, or `absent` for a deletion.
    pub index_content_version: String,
    /// The sides as they went over the wire: a blob id, `sha256:…`, or empty
    /// for a side that is absent. Both empty for a plain file's old side.
    pub old_version: String,
    pub new_version: String,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct DirKey {
    client: u64,
    root: PathBuf,
    path: PathBuf,
}

enum Event {
    Doc {
        key: DocKey,
        generation: u64,
        signal: Signal,
    },
    Dir {
        key: DirKey,
        generation: u64,
        signal: Signal,
    },
    /// A deadline moved; look at the table again.
    Wake,
    Shutdown,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// A signal, an open, a Refresh: the content is read, whatever `stat` says.
    Read,
    /// The reconcile or poll timer: `stat` may answer.
    Check,
}

/// What a document and a watched folder have in common: subscriptions that
/// follow a plan, one job at a time, and the two clocks.
struct Watching {
    /// Names this opening. A result, a signal or a subscription that carries
    /// another number belongs to something closed, and is dropped (A19).
    generation: u64,
    plan: WatchPlan,
    subscriptions: Vec<Subscription>,
    /// Between `CoverageLost` and `Restored`.
    coverage_lost: bool,
    /// Place the subscriptions again even if the plan is the same. Set by an
    /// explicit Refresh, which is when a failed watch is allowed another
    /// attempt — not on every tick of the fallback (A19).
    resubscribe: bool,
    running: bool,
    /// A read is wanted and has not started.
    dirty: bool,
    due: Option<Instant>,
    next_check: Option<Instant>,
}

impl Watching {
    fn new(generation: u64, now: Instant) -> Self {
        Self {
            generation,
            plan: Vec::new(),
            subscriptions: Vec::new(),
            coverage_lost: false,
            resubscribe: false,
            running: false,
            dirty: true,
            due: Some(now),
            next_check: None,
        }
    }

    fn observation(&self) -> Observation {
        let polling = self.subscriptions.iter().find_map(|subscription| match subscription.state() {
            WatchState::Polling { reason } => Some(reason),
            WatchState::Native => None,
        });
        match (polling, self.coverage_lost) {
            (Some(reason), _) => Observation::Polling { reason: reason.to_string() },
            (None, true) => Observation::Polling { reason: "coverage_lost".to_string() },
            (None, false) => Observation::Native,
        }
    }

    fn interval(&self, policy: &DocPolicy) -> Duration {
        if self.observation() == Observation::Native { policy.reconcile } else { policy.poll }
    }

    fn want_read(&mut self, at: Instant) {
        self.dirty = true;
        // The first request sets the time; later ones ride along. A deadline
        // that every event pushed back would starve a file written in a loop.
        self.due = Some(self.due.map_or(at, |due| due.min(at)));
    }

    fn signal(&mut self, signal: Signal, now: Instant, policy: &DocPolicy) {
        match signal {
            Signal::Changed => {}
            Signal::CoverageLost => self.coverage_lost = true,
            Signal::Restored => self.coverage_lost = false,
        }
        self.want_read(now + policy.debounce);
    }

    fn deadline(&self) -> Option<Instant> {
        if self.running {
            return None;
        }
        [self.due, self.next_check].into_iter().flatten().min()
    }

    fn mode_at(&self, now: Instant) -> Option<Mode> {
        if self.running {
            None
        } else if self.due.is_some_and(|at| at <= now) {
            Some(Mode::Read)
        } else if self.next_check.is_some_and(|at| at <= now) {
            Some(Mode::Check)
        } else {
            None
        }
    }

    fn begin(&mut self) {
        self.running = true;
        self.dirty = false;
        self.due = None;
        self.next_check = None;
    }

    fn finish(&mut self, now: Instant, policy: &DocPolicy) {
        self.running = false;
        // From the end of this attempt, successful or not: an error is never
        // a reason to try more often (G3).
        self.next_check = Some(now + self.interval(policy));
        if self.dirty {
            self.due = Some(now + policy.debounce);
        }
    }
}

struct Doc {
    watching: Watching,
    source: Source,
    /// The person's choice over the automatic one.
    language: Option<String>,
    revision: u64,
    /// Of the content that `revision` stands for.
    fingerprint: Option<Fingerprint>,
    settled: Option<Header>,
    versions: Option<Versions>,
    /// The last state that went out, without its body.
    shown: DocumentState,
    /// `stat` of the sources at the last read that settled.
    sig: Option<CheapSig>,
    /// Raised to stop a highlight that nobody will look at. A fresh flag per
    /// job, so raising it can never stop the job that comes after.
    cancel: Arc<AtomicUsize>,
}

struct DirWatch {
    watching: Watching,
    root: PathBuf,
    path: PathBuf,
    on_change: Arc<dyn Fn() + Send + Sync>,
    /// The state of the listing at the last check. `None` until the first
    /// one, which therefore always reports a change — see `watch_directory`.
    baseline: Option<String>,
}

struct State {
    policy: DocPolicy,
    next_generation: u64,
    docs: HashMap<DocKey, Doc>,
    dirs: HashMap<DirKey, DirWatch>,
    /// Jobs submitted and not finished.
    jobs: usize,
}

impl State {
    fn generation(&mut self) -> u64 {
        self.next_generation += 1;
        self.next_generation
    }

    fn doc(&mut self, key: DocKey, generation: u64) -> Option<&mut Doc> {
        self.docs.get_mut(&key).filter(|doc| doc.watching.generation == generation)
    }

    fn dir(&mut self, key: &DirKey, generation: u64) -> Option<&mut DirWatch> {
        self.dirs.get_mut(key).filter(|dir| dir.watching.generation == generation)
    }

    fn deadline(&self) -> Option<Instant> {
        let docs = self.docs.values().filter_map(|doc| doc.watching.deadline());
        let dirs = self.dirs.values().filter_map(|dir| dir.watching.deadline());
        docs.chain(dirs).min()
    }
}

#[cfg(test)]
pub(crate) type ApplyHook = Arc<dyn Fn(DocKey, &Path) + Send + Sync>;

struct Inner {
    observe: Arc<dyn Observe>,
    sink: DocSink,
    state: Mutex<State>,
    events: Sender<Event>,
    pool: Pool,
    /// Runs on the worker between a read and its hand-over: the one place a
    /// test can hold a result back to make it arrive late.
    #[cfg(test)]
    before_apply: Mutex<Option<ApplyHook>>,
}

/// The daemon's read-only document service (V).
pub struct Documents {
    inner: Arc<Inner>,
}

impl Documents {
    pub fn new(observe: Arc<dyn Observe>, policy: DocPolicy, sink: DocSink) -> Arc<Self> {
        let (events, receiver) = mpsc::channel();
        let inner = Arc::new(Inner {
            observe,
            sink,
            state: Mutex::new(State {
                policy,
                next_generation: 0,
                docs: HashMap::new(),
                dirs: HashMap::new(),
                jobs: 0,
            }),
            events,
            pool: Pool::new(),
            #[cfg(test)]
            before_apply: Mutex::new(None),
        });
        let scheduler = inner.clone();
        thread::Builder::new()
            .name("molf-documents-clock".into())
            .spawn(move || scheduler.schedule(receiver))
            .expect("the documents scheduler thread");
        Arc::new(Self { inner })
    }

    /// S17 changed. Applies to what is already open; the clocks restart.
    pub fn set_intervals(&self, reconcile: Duration, poll: Duration) {
        let mut state = self.inner.table();
        state.policy.reconcile = reconcile;
        state.policy.poll = poll;
        let (now, policy) = (Instant::now(), state.policy.clone());
        let State { docs, dirs, .. } = &mut *state;
        for watching in
            docs.values_mut().map(|doc| &mut doc.watching).chain(dirs.values_mut().map(|dir| &mut dir.watching))
        {
            if watching.next_check.is_some() {
                watching.next_check = Some(now + watching.interval(&policy));
            }
        }
        drop(state);
        self.inner.wake();
    }

    /// Opens a document. `Loading` is published before this returns; what
    /// follows arrives through the sink.
    ///
    /// Refused here only for what needs no disk: a root that is not absolute,
    /// a path that is absolute or climbs with `..`. A symlink that leads out
    /// of the root is found by the read, again on every re-read, and arrives
    /// as `Error` with `refused`/`outside_root`.
    ///
    /// Opening a key that is already open replaces that document; its
    /// revisions continue, so a `(key, revision)` never names two contents.
    pub fn open(&self, key: DocKey, source: DocumentSource, language: Option<String>) -> Result<(), CallError> {
        let source = match source {
            DocumentSource::File { root, path } => {
                check_root(root.as_path())?;
                Source::File { root: root.0, path: clean_relative(path.as_path())? }
            }
            DocumentSource::Diff { root, path, orig_path, side } => {
                check_root(root.as_path())?;
                let orig_path = orig_path.map(|orig| clean_relative(orig.as_path())).transpose()?;
                Source::Diff { root: root.0, path: clean_relative(path.as_path())?, orig_path, side }
            }
        };

        let now = Instant::now();
        let mut state = self.inner.table();
        let generation = state.generation();
        let replaced = state.docs.remove(&key);
        let revision = replaced.as_ref().map_or(0, |doc| doc.revision);
        let mut doc = Doc {
            watching: Watching::new(generation, now),
            source,
            language,
            revision,
            fingerprint: None,
            settled: None,
            versions: None,
            shown: DocumentState::default(),
            sig: None,
            cancel: Arc::new(AtomicUsize::new(0)),
        };
        self.inner.publish(key, &mut doc, Header::default(), None, true);
        state.docs.insert(key, doc);
        self.inner.run_due(&mut state, now);
        drop(state);
        retire(replaced);
        Ok(())
    }

    /// Reads again now, whatever the watcher thinks, and gives failed watches
    /// another attempt.
    pub fn refresh(&self, key: DocKey) {
        let now = Instant::now();
        let mut state = self.inner.table();
        if let Some(doc) = state.docs.get_mut(&key) {
            doc.watching.resubscribe = true;
            doc.watching.want_read(now);
            self.inner.run_due(&mut state, now);
        }
    }

    /// `None` returns to the automatic choice. The text is read again rather
    /// than kept here for this: a document's body lives in the window (V9).
    pub fn set_language(&self, key: DocKey, language: Option<String>) {
        let now = Instant::now();
        let mut state = self.inner.table();
        if let Some(doc) = state.docs.get_mut(&key)
            && doc.language != language
        {
            doc.language = language;
            // Whatever is being highlighted right now is in the wrong language.
            doc.cancel.store(1, Ordering::Relaxed);
            doc.watching.want_read(now);
            self.inner.run_due(&mut state, now);
        }
    }

    /// After this returns nothing is published for `key`: a read still in
    /// flight finds its document gone and drops what it read.
    pub fn close(&self, key: DocKey) {
        let closed = self.inner.table().docs.remove(&key);
        retire(closed);
    }

    /// The connection is gone: its documents and its watched folders with it.
    pub fn close_client(&self, client: u64) {
        let mut state = self.inner.table();
        let docs: Vec<DocKey> = state.docs.keys().filter(|key| key.client == client).copied().collect();
        let dirs: Vec<DirKey> = state.dirs.keys().filter(|key| key.client == client).cloned().collect();
        let docs: Vec<Doc> = docs.iter().filter_map(|key| state.docs.remove(key)).collect();
        let dirs: Vec<DirWatch> = dirs.iter().filter_map(|key| state.dirs.remove(key)).collect();
        drop(state);
        docs.into_iter().for_each(|doc| retire(Some(doc)));
        drop(dirs);
    }

    /// What `revision` of this document showed. `None` when `revision` is not
    /// the document's current one — which is the answer `stale` is made of:
    /// the person pressed Stage looking at something that has since been
    /// replaced (G4). Older revisions are not kept.
    pub fn captured(&self, key: DocKey, revision: u64) -> Option<Captured> {
        let state = self.inner.table();
        let doc = state.docs.get(&key).filter(|doc| doc.revision == revision)?;
        let versions = doc.versions.clone()?;
        let (orig_path, side) = match &doc.source {
            Source::File { .. } => (None, None),
            Source::Diff { orig_path, side, .. } => (orig_path.clone(), Some(*side)),
        };
        Some(Captured {
            base: versions.base,
            reviewed: versions.reviewed,
            root: doc.source.root().to_path_buf(),
            path: doc.source.path().to_path_buf(),
            orig_path,
            side,
            worktree_version: versions.worktree,
            index_content_version: versions.index_content,
            old_version: versions.old,
            new_version: versions.new,
        })
    }

    /// One directory, or one portion of it. Blocking: call it from a worker.
    /// See `directory::list` for how a stale continuation is answered.
    pub fn list_directory(
        &self,
        root: &Path,
        path: &Path,
        request: u64,
        continuation: Option<&str>,
    ) -> DirectoryListing {
        directory::list(root, path, request, continuation)
    }

    /// Follows one expanded folder for one client. Watching the same folder
    /// twice is watching it once: the second call only replaces `on_change`,
    /// and one `unwatch_directory` ends it.
    ///
    /// `on_change` means "list it again" and is called with the table locked,
    /// like the sink. It is called when the listing's revision moved, not on
    /// every event — a log growing inside the folder changes no row — and
    /// **always once right after the watch is placed**: a change that fell
    /// between the window's listing and this call has no event to announce
    /// it, and one redundant listing per expanded folder is the price of
    /// never showing a folder that is silently behind.
    pub fn watch_directory(
        &self,
        client: u64,
        root: &Path,
        path: &Path,
        on_change: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<(), CallError> {
        check_root(root)?;
        let path = clean_relative(path)?;
        let key = DirKey { client, root: root.to_path_buf(), path: path.clone() };
        let now = Instant::now();
        let mut state = self.inner.table();
        if let Some(existing) = state.dirs.get_mut(&key) {
            existing.on_change = on_change;
            return Ok(());
        }
        let generation = state.generation();
        let watch = DirWatch {
            watching: Watching::new(generation, now),
            root: root.to_path_buf(),
            path,
            on_change,
            baseline: None,
        };
        state.dirs.insert(key, watch);
        self.inner.run_due(&mut state, now);
        Ok(())
    }

    pub fn unwatch_directory(&self, client: u64, root: &Path, path: &Path) {
        let Ok(path) = clean_relative(path) else { return };
        let key = DirKey { client, root: root.to_path_buf(), path };
        let removed = self.inner.table().dirs.remove(&key);
        drop(removed);
    }

    /// Reads or checks in flight. Open documents alone are not work.
    pub fn has_work(&self) -> bool {
        self.inner.table().jobs > 0
    }

    /// Ids for `DocumentOpen.language`, `plain` among them.
    pub fn languages(&self) -> Vec<String> {
        language::ids()
    }

    #[cfg(test)]
    pub(crate) fn set_before_apply(&self, hook: Option<ApplyHook>) {
        *self.inner.before_apply.lock().unwrap() = hook;
    }
}

impl Drop for Documents {
    fn drop(&mut self) {
        let _ = self.inner.events.send(Event::Shutdown);
        self.inner.pool.shutdown();
        let mut state = self.inner.table();
        let docs: Vec<Doc> = state.docs.drain().map(|(_, doc)| doc).collect();
        let dirs: Vec<DirWatch> = state.dirs.drain().map(|(_, dir)| dir).collect();
        drop(state);
        docs.into_iter().for_each(|doc| retire(Some(doc)));
        drop(dirs);
    }
}

/// Ends a document that has already left the table. Outside the lock, because
/// dropping a subscription calls into the watcher.
fn retire(doc: Option<Doc>) {
    if let Some(doc) = doc {
        doc.cancel.store(1, Ordering::Relaxed);
        drop(doc);
    }
}

struct DocJob {
    generation: u64,
    source: Source,
    language: Option<String>,
    plan: WatchPlan,
    resubscribe: bool,
    unchanged_since: Option<CheapSig>,
    cancel: Arc<AtomicUsize>,
}

struct DirJob {
    generation: u64,
    root: PathBuf,
    path: PathBuf,
    plan: WatchPlan,
    resubscribe: bool,
}

impl Inner {
    /// The table, poisoned or not. A sink that panics under this lock must
    /// not turn every later call from the daemon into a panic of its own: the
    /// table is only ever left between two whole steps, never inside one.
    fn table(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wake(&self) {
        let _ = self.events.send(Event::Wake);
    }

    fn schedule(self: Arc<Self>, receiver: Receiver<Event>) {
        loop {
            let deadline = self.table().deadline();
            let first = match deadline {
                // Nothing open, or everything busy: no timer runs at all.
                None => match receiver.recv() {
                    Ok(event) => Some(event),
                    Err(_) => return,
                },
                Some(at) => match receiver.recv_timeout(at.saturating_duration_since(Instant::now())) {
                    Ok(event) => Some(event),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                },
            };
            let now = Instant::now();
            let mut state = self.table();
            // A burst is taken whole, so that it becomes one deadline.
            for event in first.into_iter().chain(receiver.try_iter()) {
                match event {
                    Event::Doc { key, generation, signal } => self.doc_signal(&mut state, key, generation, signal, now),
                    Event::Dir { key, generation, signal } => {
                        let policy = state.policy.clone();
                        if let Some(dir) = state.dir(&key, generation) {
                            dir.watching.signal(signal, now, &policy);
                        }
                    }
                    Event::Wake => {}
                    Event::Shutdown => return,
                }
            }
            self.run_due(&mut state, now);
        }
    }

    fn doc_signal(&self, state: &mut State, key: DocKey, generation: u64, signal: Signal, now: Instant) {
        let policy = state.policy.clone();
        let Some(doc) = state.doc(key, generation) else { return };
        doc.watching.signal(signal, now, &policy);
        // What is on screen may be behind from this moment, and says so until
        // the re-read has an answer (V3). Only text can be stale: `Missing`
        // and the others have nothing on screen to doubt.
        let header = stale(header_of(&doc.shown));
        self.publish(key, doc, header, None, false);
    }

    /// Starts whatever is due. Only hands jobs to the pool — callable from a
    /// caller's thread as well as from the scheduler.
    fn run_due(self: &Arc<Self>, state: &mut State, now: Instant) {
        let docs: Vec<(DocKey, Mode)> =
            state.docs.iter().filter_map(|(key, doc)| Some((*key, doc.watching.mode_at(now)?))).collect();
        for (key, mode) in docs {
            let Some(doc) = state.docs.get_mut(&key) else { continue };
            doc.cancel = Arc::new(AtomicUsize::new(0));
            let job = DocJob {
                generation: doc.watching.generation,
                source: doc.source.clone(),
                language: doc.language.clone(),
                plan: doc.watching.plan.clone(),
                resubscribe: mem::take(&mut doc.watching.resubscribe),
                unchanged_since: if mode == Mode::Check { doc.sig.clone() } else { None },
                cancel: doc.cancel.clone(),
            };
            doc.watching.begin();
            state.jobs += 1;
            let inner = self.clone();
            self.pool.submit(move || inner.doc_job(key, job));
        }

        let dirs: Vec<DirKey> = state
            .dirs
            .iter()
            .filter(|(_, dir)| dir.watching.mode_at(now).is_some())
            .map(|(key, _)| key.clone())
            .collect();
        for key in dirs {
            let Some(dir) = state.dirs.get_mut(&key) else { continue };
            let job = DirJob {
                generation: dir.watching.generation,
                root: dir.root.clone(),
                path: dir.path.clone(),
                plan: dir.watching.plan.clone(),
                resubscribe: mem::take(&mut dir.watching.resubscribe),
            };
            dir.watching.begin();
            state.jobs += 1;
            let inner = self.clone();
            self.pool.submit(move || inner.dir_job(key, job));
        }
    }

    /// Outside the lock, always: `subscribe` is the watcher's code.
    fn subscribe(
        &self,
        plan: &WatchPlan,
        event: impl Fn(Signal) -> Event + Send + Sync + Clone + 'static,
    ) -> Vec<Subscription> {
        plan.iter()
            .map(|point| {
                let (events, event) = (self.events.clone(), event.clone());
                self.observe.subscribe(
                    point.scope.clone(),
                    Arc::new(move |signal| {
                        let _ = events.send(event(signal));
                    }),
                )
            })
            .collect()
    }

    fn doc_job(self: &Arc<Self>, key: DocKey, job: DocJob) {
        let generation = job.generation;
        // Watches first, then the read: what changes after the watches stand
        // is signalled, what changed before is in the read. The other order
        // leaves a gap in which a save is neither.
        let prepared = read::prepare(&job.source);
        if prepared.plan != job.plan || job.resubscribe {
            // New ones are placed before old ones go, so a watch the two
            // plans share is never torn down in between.
            let fresh = self.subscribe(&prepared.plan, move |signal| Event::Doc { key, generation, signal });
            let outdated = match self.table().doc(key, generation) {
                Some(doc) => {
                    doc.watching.plan = prepared.plan.clone();
                    mem::replace(&mut doc.watching.subscriptions, fresh)
                }
                None => fresh,
            };
            drop(outdated);
        }

        let request = ReadRequest {
            source: &job.source,
            language: job.language.as_deref(),
            unchanged_since: job.unchanged_since.as_ref(),
            cancel: &job.cancel,
        };
        let (outcome, sig) = match catch_unwind(AssertUnwindSafe(|| read::read(&prepared, &request))) {
            Ok((outcome, sig)) => (outcome, Some(sig)),
            Err(_) => (Outcome::Failed(CallError::failed("read_panicked")), None),
        };

        #[cfg(test)]
        {
            let hook = self.before_apply.lock().unwrap().clone();
            if let Some(hook) = hook {
                hook(key, job.source.path());
            }
        }

        let now = Instant::now();
        let mut state = self.table();
        state.jobs -= 1;
        let policy = state.policy.clone();
        let Some(doc) = state.doc(key, generation) else { return };

        // Highlighted for a language the person has since changed: the same
        // as cancelled, even if the flag was raised a moment too late.
        let outcome = if doc.language == job.language { outcome } else { Outcome::Cancelled };
        doc.sig = None;
        let mut body = None;
        let header = match outcome {
            Outcome::Settled(content) => {
                let content = *content;
                doc.sig = sig;
                if doc.fingerprint.as_ref() != Some(&content.fingerprint) {
                    doc.revision += 1;
                    doc.fingerprint = Some(content.fingerprint);
                    doc.versions = content.versions;
                    doc.settled = Some(content.header.clone());
                    body = content.body;
                }
                // Otherwise the content is what the window already has: the
                // body is dropped here and only "it is current" goes out.
                content.header
            }
            Outcome::Unchanged => {
                doc.sig = sig;
                doc.settled.clone().unwrap_or_else(|| header_of(&doc.shown))
            }
            Outcome::Failed(error) => {
                let last = doc.settled.clone().unwrap_or_default();
                Header { status: DocumentStatus::Error, error: Some(error), ..last }
            }
            Outcome::Moving | Outcome::Cancelled => {
                doc.watching.dirty = true;
                stale(header_of(&doc.shown))
            }
        };
        // A signal arrived while this was being read. Whether the read saw
        // that change cannot be known, so what it produced is shown as already
        // doubted; the read that follows settles it.
        let header = if doc.watching.dirty { stale(header) } else { header };
        doc.watching.finish(now, &policy);
        let new_revision = body.is_some();
        self.publish(key, doc, header, body, new_revision);
        drop(state);
        self.wake();
    }

    fn dir_job(self: &Arc<Self>, key: DirKey, job: DirJob) {
        let generation = job.generation;
        let mut plan = PlanBuilder::default();
        match std::fs::canonicalize(&job.root) {
            Ok(canonical_root) => {
                plan.chain(&canonical_root, &job.path);
                // Never outside the root, even to look (V4).
                if let Located::Found(real) = locate(&canonical_root, &job.path) {
                    plan.any_entry(&real);
                }
            }
            Err(_) => plan.nearest(&job.root),
        }
        let plan = plan.finish();
        if plan != job.plan || job.resubscribe {
            let event_key = key.clone();
            let fresh = self.subscribe(&plan, move |signal| Event::Dir { key: event_key.clone(), generation, signal });
            let outdated = match self.table().dir(&key, generation) {
                Some(dir) => {
                    dir.watching.plan = plan;
                    mem::replace(&mut dir.watching.subscriptions, fresh)
                }
                None => fresh,
            };
            drop(outdated);
        }

        let word = catch_unwind(|| directory::state_word(&job.root, &job.path)).unwrap_or_else(|_| "Error".to_string());

        let now = Instant::now();
        let mut state = self.table();
        state.jobs -= 1;
        let policy = state.policy.clone();
        let Some(dir) = state.dir(&key, generation) else { return };
        dir.watching.finish(now, &policy);
        if dir.baseline.as_deref() != Some(&word) {
            dir.baseline = Some(word);
            (dir.on_change)();
        }
        drop(state);
        self.wake();
    }

    /// Sends a state if it says anything new. The revision is the document's
    /// current one: a state without a body speaks about the body the window
    /// already has under that revision.
    fn publish(&self, key: DocKey, doc: &mut Doc, header: Header, body: Option<DocumentBody>, force: bool) {
        let mutation = doc.versions.as_ref().and_then(|versions| {
            let base = versions.base.as_ref()?;
            (header.status == DocumentStatus::Ready && !versions.reviewed.is_empty()
                && versions.reviewed.iter().all(|(_, version)| !version.is_empty())).then(|| molf_proto::DocumentMutation {
                    identity: base.identity.clone(),
                    paths: versions.reviewed.iter().map(|(path, _)| molf_proto::WirePath::new(path)).collect(),
                })
        });
        let state = DocumentState {
            mutation,
            document: key.document,
            revision: doc.revision,
            status: header.status,
            error: header.error,
            language: header.language,
            size: header.size,
            observation: doc.watching.observation(),
            body: None,
        };
        if !force && state == doc.shown {
            return;
        }
        doc.shown = state.clone();
        (self.sink)(key, DocumentState { body, ..state });
    }
}

fn header_of(state: &DocumentState) -> Header {
    Header { status: state.status, error: state.error.clone(), language: state.language.clone(), size: state.size }
}

fn stale(mut header: Header) -> Header {
    if header.status == DocumentStatus::Ready {
        header.status = DocumentStatus::Stale;
    }
    header
}
