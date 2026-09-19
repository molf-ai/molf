//! The watcher: registrations shared by interest, one worker thread that exists
//! only while somebody is subscribed.
//!
//! ## Shape
//!
//! A subscription names a scope; scopes over the same path share a *unit*, and
//! units share directory registrations through a reference count. The worker
//! owns all of it, so nothing here is locked for longer than a push into the
//! inbox: the backend's callback pushes an event, a subscriber pushes a
//! command, the worker swaps both queues out and works on its own data.
//!
//! ## Why a directory that is not there is not a loss of coverage
//!
//! A scope over a missing directory is *anchored*: its nearest living ancestor
//! is registered instead, and the appearance of the next path component
//! re-places the scope one step deeper. Nothing can happen inside a directory
//! that does not exist, and its creation is seen, so the consumer is told the
//! truth when it is told `Native`. The same mechanism serves a worktree root
//! that is deleted and cloned again, a document whose folder is recreated, and
//! `refs/heads/feature/` before the first commit on `feature/x`.
//!
//! What it does not see is an ancestor being *renamed*: inotify says nothing
//! to a watch whose parent moved. The consumer's own periodic reconcile is the
//! net under that (G3), which is what it is for.
//!
//! ## Why every subscription hears `Changed` once after setup
//!
//! `subscribe` returns before anything is registered — a tree walk does not
//! belong on the caller's thread. Whatever the consumer read between
//! subscribing and the registration landing may already be behind, and no
//! event will ever say so. One unconditional `Changed` after setup closes that
//! window (G3: "после установки выполняется сверка").

use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    ffi::{OsStr, OsString},
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use crate::{
    api::{Callback, Observe, Scope, Signal, Subscription, SubscriptionHandle, WatchMode, WatchState},
    backend::{self, Backend, BackendFactory, EventSink, RECURSIVE_BY_NATURE, RawEvent, RawKind, RegisterError},
};

/// How long events for one subscription are gathered before it hears
/// `Changed`. A save is several events (truncate, write, close, sometimes a
/// rename) and the consumer needs one signal, not five. The window opens at
/// the first event and is not extended by later ones, so a continuous writer
/// cannot postpone the signal, and an event after the window opens the next
/// one — the last write of a burst is always followed by a signal. An
/// assumption, not a measurement (A20); consumers debounce further on their
/// own terms.
const COALESCE: Duration = Duration::from_millis(50);

/// The least time between two automatic recoveries after lost events. A
/// recovery re-walks every tree; under a storm that keeps overflowing the
/// queue, recovering back to back would be a walk in a loop. While waiting the
/// subscriptions say `Polling` and their consumers poll, so nothing is missed —
/// it only arrives at the polling pace (A19: "ошибка не запускает бесконечный
/// цикл повторов").
const RECOVERY_GAP: Duration = Duration::from_secs(1);

/// How many backend events wait for the worker before the rest are replaced by
/// the sticky "everything may have changed" flag. Not a quota on the
/// filesystem: past this point the paths carry no more information than the
/// flag does, and keeping them would only be memory (A19). At ~150 bytes an
/// event this is about a megabyte.
const EVENT_QUEUE_CAPACITY: usize = 8192;

/// Directories registered per turn of the worker before it looks at its inbox
/// again, so a walk over a large worktree does not delay a document's signal
/// by the length of the walk.
const WALK_SLICE: usize = 256;

/// How many times placing a scope is retried when the directory keeps
/// appearing and disappearing under it. Past that the scope is reported as not
/// covered instead of spinning.
const PLACE_ATTEMPTS: usize = 3;

const CONFIGURED: &str = "configured";
const BACKEND_UNAVAILABLE: &str = "backend_unavailable";
const COVERAGE_LOST: &str = "coverage_lost";

/// What the watcher holds right now. For tests and for the resource
/// measurements of TS7; not a wire type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WatchStats {
    pub subscriptions: usize,
    /// Directories registered with the backend, shared ones counted once.
    pub registered_dirs: usize,
    pub backend_alive: bool,
    pub worker_running: bool,
}

pub struct Watcher {
    shared: Arc<Shared>,
}

struct Shared {
    inbox: Mutex<Inbox>,
    wake: Condvar,
    stats: Mutex<WatchStats>,
    factory: BackendFactory,
    next_id: AtomicU64,
}

struct Inbox {
    running: bool,
    mode: WatchMode,
    commands: Vec<Command>,
    events: VecDeque<(u64, RawEvent)>,
    /// Sticky, and deliberately not a message in `events`: it has to survive
    /// the queue being full, which is one of the two ways it gets set. Holds
    /// the epoch of the backend that lost the events.
    lost: Option<u64>,
}

enum Command {
    Subscribe { id: u64, scope: Scope, callback: Callback, cell: Arc<SubCell> },
    Unsubscribe(u64),
    SetMode(WatchMode),
    Retry,
}

struct SubCell {
    alive: AtomicBool,
    state: Mutex<WatchState>,
}

impl SubCell {
    fn set(&self, state: WatchState) {
        *lock(&self.state) = state;
    }
}

struct Handle {
    id: u64,
    cell: Arc<SubCell>,
    shared: Arc<Shared>,
}

impl SubscriptionHandle for Handle {
    fn state(&self) -> WatchState {
        lock(&self.cell.state).clone()
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // The flag, not the command, is what stops delivery: the worker checks
        // it right before every call, so a signal already on its way to the
        // outbox dies there. A call that had already started when the handle
        // was dropped can still be running — waiting for it here would hand
        // every consumer that drops a subscription under its own lock a
        // deadlock, and a late "re-read" is harmless where a deadlock is not.
        self.cell.alive.store(false, Ordering::Release);
        lock(&self.shared.inbox).commands.push(Command::Unsubscribe(self.id));
        self.shared.wake.notify_one();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // A consumer's callback that panicked must not take observation down for
    // everyone else; the data under these locks is valid at every unlock.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Watcher {
    pub fn new(mode: WatchMode) -> Arc<Self> {
        Self::with_backend(mode, backend::native())
    }

    pub(crate) fn with_backend(mode: WatchMode, factory: BackendFactory) -> Arc<Self> {
        Arc::new(Self {
            shared: Arc::new(Shared {
                inbox: Mutex::new(Inbox {
                    running: false,
                    mode,
                    commands: Vec::new(),
                    events: VecDeque::new(),
                    lost: None,
                }),
                wake: Condvar::new(),
                stats: Mutex::new(WatchStats::default()),
                factory,
                next_id: AtomicU64::new(1),
            }),
        })
    }

    /// S17 `watch.mode`, applied live. Going to `Poll` releases every native
    /// watch and tells each subscription `CoverageLost`; coming back sets them
    /// up again and tells them `Restored`.
    pub fn set_mode(&self, mode: WatchMode) {
        let mut inbox = lock(&self.shared.inbox);
        if inbox.mode == mode {
            return;
        }
        inbox.mode = mode;
        if inbox.running {
            inbox.commands.push(Command::SetMode(mode));
            self.shared.wake.notify_one();
        }
    }

    /// Try native observation again for everything that is not covered. This
    /// and a new subscription are the only things that retry after a refusal —
    /// never a timer (A19).
    pub fn retry(&self) {
        let mut inbox = lock(&self.shared.inbox);
        if inbox.running {
            inbox.commands.push(Command::Retry);
            self.shared.wake.notify_one();
        }
    }

    pub fn stats(&self) -> WatchStats {
        *lock(&self.shared.stats)
    }
}

impl Observe for Watcher {
    fn subscribe(&self, scope: Scope, callback: Callback) -> Subscription {
        let id = self.shared.next_id.fetch_add(1, Ordering::Relaxed);
        let mut inbox = lock(&self.shared.inbox);
        let state = match inbox.mode {
            WatchMode::Auto => WatchState::Native,
            WatchMode::Poll => WatchState::Polling { reason: CONFIGURED },
        };
        let cell = Arc::new(SubCell { alive: AtomicBool::new(true), state: Mutex::new(state) });
        inbox.commands.push(Command::Subscribe { id, scope, callback, cell: cell.clone() });
        if !inbox.running {
            let shared = self.shared.clone();
            let spawned =
                std::thread::Builder::new().name("molf-watch".into()).spawn(move || Worker::new(shared).run());
            match spawned {
                Ok(_) => inbox.running = true,
                Err(_) => {
                    // No thread, no observation. The subscription is still
                    // valid and honest about it: its consumer polls.
                    inbox.commands.clear();
                    cell.set(WatchState::Polling { reason: BACKEND_UNAVAILABLE });
                }
            }
        }
        drop(inbox);
        self.shared.wake.notify_one();
        Box::new(Handle { id, cell, shared: self.shared.clone() })
    }
}

impl Shared {
    fn push_event(&self, epoch: u64, event: RawEvent) {
        let mut inbox = lock(&self.inbox);
        if event.kind == RawKind::Lost || inbox.events.len() >= EVENT_QUEUE_CAPACITY {
            inbox.lost = Some(epoch);
        } else {
            inbox.events.push_back((epoch, event));
        }
        drop(inbox);
        self.wake.notify_one();
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum UnitKey {
    Dir(PathBuf),
    Tree(PathBuf),
}

impl UnitKey {
    fn path(&self) -> &Path {
        match self {
            UnitKey::Dir(path) | UnitKey::Tree(path) => path,
        }
    }

    fn is_tree(&self) -> bool {
        matches!(self, UnitKey::Tree(_))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    /// Registrations are being placed; the subscriptions hear `Changed` when
    /// that is done.
    Pending,
    Covered,
    /// Events were lost. Registrations are kept and a recovery is scheduled.
    Lost,
    /// Registration was refused, the backend is unavailable, or the mode is
    /// `Poll`. Nothing is held; only a new subscription or `retry` tries again.
    Failed,
}

/// Everything subscribed to one path with one width. Dir scopes with different
/// `names` share a unit: the registration is the same, only the filter differs.
struct Unit {
    subs: Vec<u64>,
    status: Status,
    dirs: BTreeSet<PathBuf>,
    /// What the unit held before its current setup began. Released only when
    /// the new registrations are in place, so a directory is never unwatched
    /// and rewatched with a gap in between.
    stale: BTreeSet<PathBuf>,
    /// The path whose appearance re-places this unit (see the module docs).
    anchor: Option<PathBuf>,
    /// Bumped by every setup; a walk that belongs to an older one is dropped.
    serial: u64,
}

struct Sub {
    key: UnitKey,
    names: Option<Vec<OsString>>,
    callback: Callback,
    cell: Arc<SubCell>,
    /// When the gathered `Changed` goes out.
    due: Option<Instant>,
    /// It has heard `CoverageLost` and is owed a `Restored`.
    told_lost: bool,
}

struct Walk {
    key: UnitKey,
    serial: u64,
    stack: Vec<PathBuf>,
    /// A walk of the whole tree completes the unit's setup; a walk of a
    /// directory that just appeared only adds to it.
    full: bool,
}

struct Worker {
    shared: Arc<Shared>,
    mode: WatchMode,
    backend: Option<Box<dyn Backend>>,
    /// The backend would not start. Not retried until asked (A19).
    backend_failed: bool,
    /// Events carry the epoch of the backend that produced them: a backend
    /// being dropped does not stop its thread at once, and its last events
    /// must not be read as news about registrations it never held.
    epoch: u64,
    subs: HashMap<u64, Sub>,
    units: HashMap<UnitKey, Unit>,
    trees: Vec<PathBuf>,
    anchors: HashMap<PathBuf, Vec<UnitKey>>,
    regs: HashMap<PathBuf, usize>,
    walks: VecDeque<Walk>,
    outbox: Vec<(u64, Signal)>,
    recovery_at: Option<Instant>,
    last_recovery: Option<Instant>,
}

impl Worker {
    fn new(shared: Arc<Shared>) -> Self {
        let mode = lock(&shared.inbox).mode;
        Self {
            shared,
            mode,
            backend: None,
            backend_failed: false,
            epoch: 0,
            subs: HashMap::new(),
            units: HashMap::new(),
            trees: Vec::new(),
            anchors: HashMap::new(),
            regs: HashMap::new(),
            walks: VecDeque::new(),
            outbox: Vec::new(),
            recovery_at: None,
            last_recovery: None,
        }
    }

    fn run(mut self) {
        loop {
            let (commands, events, lost) = {
                let mut inbox = lock(&self.shared.inbox);
                loop {
                    if !inbox.commands.is_empty() || !inbox.events.is_empty() || inbox.lost.is_some() {
                        break;
                    }
                    if self.subs.is_empty() {
                        // Decided under the inbox lock: a subscriber either got
                        // its command in before this and is served, or sees
                        // `running == false` and starts the next worker.
                        // The stats go out under the same lock, or a worker
                        // started right after could be overwritten by this
                        // one's farewell.
                        inbox.running = false;
                        self.publish_stats(false);
                        return;
                    }
                    if !self.walks.is_empty() {
                        break;
                    }
                    match self.next_deadline() {
                        None => inbox = self.shared.wake.wait(inbox).unwrap_or_else(PoisonError::into_inner),
                        Some(deadline) => {
                            let now = Instant::now();
                            if deadline <= now {
                                break;
                            }
                            inbox = self
                                .shared
                                .wake
                                .wait_timeout(inbox, deadline - now)
                                .unwrap_or_else(PoisonError::into_inner)
                                .0;
                        }
                    }
                }
                (std::mem::take(&mut inbox.commands), std::mem::take(&mut inbox.events), inbox.lost.take())
            };

            for command in commands {
                self.on_command(command);
            }
            let now = Instant::now();
            for (epoch, event) in events {
                if epoch == self.epoch && self.backend.is_some() {
                    for path in &event.paths {
                        self.on_event(event.kind, path, now);
                    }
                }
            }
            if lost == Some(self.epoch) && self.backend.is_some() {
                self.on_lost(now);
            }
            if self.recovery_at.is_some_and(|at| at <= Instant::now()) {
                self.recover();
            }
            self.walk_slice();
            self.flush_due(Instant::now());
            self.publish_stats(true);
            self.deliver();
        }
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.subs.values().filter_map(|sub| sub.due).chain(self.recovery_at).min()
    }

    fn publish_stats(&self, worker_running: bool) {
        *lock(&self.shared.stats) = WatchStats {
            subscriptions: self.subs.len(),
            registered_dirs: self.regs.len(),
            backend_alive: self.backend.is_some(),
            worker_running,
        };
    }

    // ---- commands -------------------------------------------------------

    fn on_command(&mut self, command: Command) {
        match command {
            Command::Subscribe { id, scope, callback, cell } => self.subscribe(id, scope, callback, cell),
            Command::Unsubscribe(id) => self.unsubscribe(id),
            Command::SetMode(mode) => self.set_mode(mode),
            Command::Retry => self.retry(),
        }
    }

    fn subscribe(&mut self, id: u64, scope: Scope, callback: Callback, cell: Arc<SubCell>) {
        let (key, names) = match scope {
            Scope::Dir { path, names } => (UnitKey::Dir(path), names),
            Scope::Tree { root } => (UnitKey::Tree(root), None),
        };
        let polling = self.mode == WatchMode::Poll;
        if polling {
            cell.set(WatchState::Polling { reason: CONFIGURED });
        }
        self.subs.insert(id, Sub { key: key.clone(), names, callback, cell, due: None, told_lost: polling });

        let known = self.units.get(&key).map(|unit| unit.status);
        let unit = self.units.entry(key.clone()).or_insert_with(|| Unit {
            subs: Vec::new(),
            status: if polling { Status::Failed } else { Status::Pending },
            dirs: BTreeSet::new(),
            stale: BTreeSet::new(),
            anchor: None,
            serial: 0,
        });
        unit.subs.push(id);
        if known.is_none() && key.is_tree() {
            self.trees.push(key.path().to_path_buf());
        }
        if polling {
            return;
        }

        // A new subscription is one of the two moments a refused setup is
        // tried again (A19). If the backend itself was the refusal, everything
        // failed for that one reason and everything is retried with it.
        if self.backend_failed {
            self.backend_failed = false;
            if self.ensure_backend() {
                for other in self.keys_with(|status| status == Status::Failed) {
                    if other != key {
                        self.setup(&other);
                    }
                }
            }
        }
        match known {
            Some(Status::Covered) => self.signal(id, Signal::Changed),
            Some(Status::Pending) => {}
            None | Some(Status::Lost) | Some(Status::Failed) => self.setup(&key),
        }
    }

    fn unsubscribe(&mut self, id: u64) {
        let Some(sub) = self.subs.remove(&id) else { return };
        let Some(unit) = self.units.get_mut(&sub.key) else { return };
        unit.subs.retain(|other| *other != id);
        if unit.subs.is_empty() {
            self.forget_anchor(&sub.key);
            if let Some(unit) = self.units.remove(&sub.key) {
                self.release(unit.dirs);
                self.release(unit.stale);
            }
            if sub.key.is_tree() {
                self.trees.retain(|root| root != sub.key.path());
            }
        }
        if self.subs.is_empty() {
            // Nothing is wanted: the backend goes, and its thread and its
            // inotify instance with it. The worker itself leaves at the top of
            // the loop (A19: an idle daemon is not kept alive by this).
            self.backend = None;
            self.backend_failed = false;
            self.regs.clear();
            self.walks.clear();
            self.anchors.clear();
            self.recovery_at = None;
        }
    }

    fn set_mode(&mut self, mode: WatchMode) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        match mode {
            WatchMode::Poll => {
                self.backend = None;
                self.backend_failed = false;
                self.regs.clear();
                self.walks.clear();
                self.anchors.clear();
                self.recovery_at = None;
                for unit in self.units.values_mut() {
                    unit.dirs.clear();
                    unit.stale.clear();
                    unit.anchor = None;
                    unit.status = Status::Failed;
                    unit.serial += 1;
                }
                for id in self.subs.keys().copied().collect::<Vec<_>>() {
                    self.tell_lost(id, CONFIGURED);
                }
            }
            WatchMode::Auto => self.retry(),
        }
    }

    fn retry(&mut self) {
        if self.mode == WatchMode::Poll {
            return;
        }
        self.backend_failed = false;
        self.recovery_at = None;
        for key in self.keys_with(|status| matches!(status, Status::Failed | Status::Lost)) {
            self.setup(&key);
        }
    }

    fn keys_with(&self, wanted: impl Fn(Status) -> bool) -> Vec<UnitKey> {
        self.units.iter().filter(|(_, unit)| wanted(unit.status)).map(|(key, _)| key.clone()).collect()
    }

    // ---- registrations --------------------------------------------------

    fn ensure_backend(&mut self) -> bool {
        if self.backend.is_some() {
            return true;
        }
        if self.backend_failed {
            return false;
        }
        self.epoch += 1;
        let epoch = self.epoch;
        let shared = self.shared.clone();
        let sink: EventSink = Arc::new(move |event| shared.push_event(epoch, event));
        self.backend = (self.shared.factory)(sink);
        self.backend_failed = self.backend.is_none();
        self.backend.is_some()
    }

    /// Registers `dir` for the unit. The backend is asked every time, even for
    /// a directory somebody already holds: the call is idempotent, and after
    /// lost events or a directory deleted and recreated under the same name
    /// our count says "registered" about a watch that no longer exists.
    fn acquire(&mut self, key: &UnitKey, dir: &Path, recursive: bool) -> Result<(), RegisterError> {
        let backend = self.backend.as_mut().ok_or(RegisterError::Refused)?;
        backend.watch(dir, recursive)?;
        let Some(unit) = self.units.get_mut(key) else { return Ok(()) };
        if unit.dirs.insert(dir.to_path_buf()) {
            *self.regs.entry(dir.to_path_buf()).or_insert(0) += 1;
        }
        Ok(())
    }

    fn release(&mut self, dirs: impl IntoIterator<Item = PathBuf>) {
        for dir in dirs {
            let Some(count) = self.regs.get_mut(&dir) else { continue };
            *count -= 1;
            if *count == 0 {
                self.regs.remove(&dir);
                if let Some(backend) = self.backend.as_mut() {
                    backend.unwatch(&dir);
                }
            }
        }
    }

    fn forget_anchor(&mut self, key: &UnitKey) {
        let Some(awaited) = self.units.get_mut(key).and_then(|unit| unit.anchor.take()) else { return };
        if let Some(keys) = self.anchors.get_mut(&awaited) {
            keys.retain(|other| other != key);
            if keys.is_empty() {
                self.anchors.remove(&awaited);
            }
        }
    }

    /// Places the unit's registrations from scratch: on its own directory if
    /// it is there, on an anchor if it is not. A tree then gets walked.
    fn setup(&mut self, key: &UnitKey) {
        if self.mode == WatchMode::Poll || !self.units.contains_key(key) {
            return;
        }
        if !self.ensure_backend() {
            self.fail(key, BACKEND_UNAVAILABLE);
            return;
        }
        self.forget_anchor(key);
        if let Some(unit) = self.units.get_mut(key) {
            unit.serial += 1;
            let held = std::mem::take(&mut unit.dirs);
            unit.stale.extend(held);
            // `Lost` and `Failed` stay as they are until the setup succeeds:
            // the subscriptions were told, and are owed `Restored`, not a
            // quiet return to `Native`.
        }
        match self.place(key) {
            Err(_) => self.fail(key, COVERAGE_LOST),
            Ok(Some(awaited)) => {
                self.anchors.entry(awaited.clone()).or_default().push(key.clone());
                if let Some(unit) = self.units.get_mut(key) {
                    unit.anchor = Some(awaited);
                }
                self.complete(key);
            }
            Ok(None) if key.is_tree() && !RECURSIVE_BY_NATURE => {
                let serial = self.units.get(key).map_or(0, |unit| unit.serial);
                self.walks.push_back(Walk {
                    key: key.clone(),
                    serial,
                    stack: vec![key.path().to_path_buf()],
                    full: true,
                });
            }
            Ok(None) => self.complete(key),
        }
    }

    /// `Ok(Some(path))`: anchored, waiting for `path` to appear.
    fn place(&mut self, key: &UnitKey) -> Result<Option<PathBuf>, RegisterError> {
        let wanted = key.path().to_path_buf();
        let recursive = key.is_tree() && RECURSIVE_BY_NATURE;
        for _ in 0..PLACE_ATTEMPTS {
            match self.acquire(key, &wanted, recursive) {
                Ok(()) => return Ok(None),
                Err(RegisterError::Missing) => {}
                Err(other) => return Err(other),
            }
            let mut awaited = wanted.clone();
            loop {
                let parent = match awaited.parent() {
                    Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
                    _ => return Err(RegisterError::Refused),
                };
                match self.acquire(key, &parent, false) {
                    Ok(()) => break,
                    Err(RegisterError::Missing) => awaited = parent,
                    Err(other) => return Err(other),
                }
            }
            // It may have appeared between the refusal and the anchor landing,
            // and then no event will ever announce it.
            if std::fs::symlink_metadata(&awaited).is_err() {
                return Ok(Some(awaited));
            }
            if let Some(unit) = self.units.get_mut(key) {
                let held = std::mem::take(&mut unit.dirs);
                unit.stale.extend(held);
            }
        }
        Err(RegisterError::Refused)
    }

    fn complete(&mut self, key: &UnitKey) {
        let Some(unit) = self.units.get_mut(key) else { return };
        unit.status = Status::Covered;
        let stale = std::mem::take(&mut unit.stale);
        let subs = unit.subs.clone();
        self.release(stale);
        for id in subs {
            let Some(sub) = self.subs.get_mut(&id) else { continue };
            sub.cell.set(WatchState::Native);
            if std::mem::take(&mut sub.told_lost) {
                self.signal(id, Signal::Restored);
            } else {
                self.signal(id, Signal::Changed);
            }
        }
    }

    /// A refused unit holds nothing. Keeping the part of a tree that did fit
    /// would spend the very watches whose shortage caused the refusal, on
    /// coverage that cannot be called coverage (G11).
    fn fail(&mut self, key: &UnitKey, reason: &'static str) {
        self.forget_anchor(key);
        let Some(unit) = self.units.get_mut(key) else { return };
        unit.status = Status::Failed;
        unit.serial += 1;
        let dirs = std::mem::take(&mut unit.dirs);
        let stale = std::mem::take(&mut unit.stale);
        let subs = unit.subs.clone();
        self.release(dirs);
        self.release(stale);
        for id in subs {
            self.tell_lost(id, reason);
        }
    }

    fn tell_lost(&mut self, id: u64, reason: &'static str) {
        let Some(sub) = self.subs.get_mut(&id) else { return };
        sub.cell.set(WatchState::Polling { reason });
        if !sub.told_lost {
            sub.told_lost = true;
            self.signal(id, Signal::CoverageLost);
        }
    }

    // ---- events ---------------------------------------------------------

    fn on_event(&mut self, kind: RawKind, path: &Path, now: Instant) {
        if let Some(keys) = self.anchors.get(path).cloned() {
            for key in keys {
                self.setup(&key);
            }
        }

        if let Some(parent) = path.parent()
            && let Some(unit) = self.units.get(&UnitKey::Dir(parent.to_path_buf()))
        {
            let name = path.file_name();
            for id in unit.subs.clone() {
                let wanted = self.subs.get(&id).is_some_and(|sub| match (&sub.names, name) {
                    (None, _) => true,
                    (Some(names), Some(name)) => names.iter().any(|n| n == name),
                    (Some(_), None) => true,
                });
                if wanted {
                    self.mark(id, now);
                }
            }
        }
        // An event about the directory itself names no entry. It cannot be
        // matched against `names`, and dropping it as noise is how a deleted
        // folder goes unnoticed (G3) — so everyone watching that directory
        // hears it.
        if let Some(unit) = self.units.get(&UnitKey::Dir(path.to_path_buf())) {
            for id in unit.subs.clone() {
                self.mark(id, now);
            }
        }

        for root in self.trees.clone() {
            let Ok(relative) = path.strip_prefix(&root) else { continue };
            if inside_git_dir(relative) {
                continue;
            }
            let key = UnitKey::Tree(root);
            let Some(unit) = self.units.get(&key) else { continue };
            for id in unit.subs.clone() {
                self.mark(id, now);
            }
            if relative.as_os_str().is_empty() || RECURSIVE_BY_NATURE {
                continue;
            }
            match kind {
                RawKind::Gone => self.prune(&key, path),
                RawKind::Appeared => self.consider_new_directory(&key, path),
                RawKind::Changed | RawKind::Lost => {}
            }
        }

        if kind == RawKind::Gone {
            // Whatever lived at or under a path that went away has lost its
            // registration — `notify` drops the watches under a directory that
            // was moved, the kernel those of one that was deleted. Re-placing
            // anchors the unit until the path is back.
            let orphaned: Vec<UnitKey> = self
                .units
                .iter()
                .filter(|(key, unit)| unit.status != Status::Failed && key.path().starts_with(path))
                .map(|(key, _)| key.clone())
                .collect();
            for key in orphaned {
                self.setup(&key);
            }
        }
    }

    fn mark(&mut self, id: u64, now: Instant) {
        if let Some(sub) = self.subs.get_mut(&id) {
            sub.due.get_or_insert(now + COALESCE);
        }
    }

    fn signal(&mut self, id: u64, signal: Signal) {
        if signal == Signal::Changed
            && let Some(sub) = self.subs.get_mut(&id)
        {
            // Whatever was being gathered happened before this one goes out.
            sub.due = None;
        }
        self.outbox.push((id, signal));
    }

    fn prune(&mut self, key: &UnitKey, gone: &Path) {
        let Some(unit) = self.units.get_mut(key) else { return };
        // A list, not a set: a directory held both as stale and as current is
        // two counts and needs two releases.
        let mut removed = take_under(&mut unit.dirs, gone);
        removed.extend(take_under(&mut unit.stale, gone));
        self.release(removed);
    }

    fn consider_new_directory(&mut self, key: &UnitKey, path: &Path) {
        let Some(unit) = self.units.get(key) else { return };
        if unit.status == Status::Failed || unit.dirs.contains(path) || path.file_name() == Some(OsStr::new(".git")) {
            return;
        }
        if self.walks.iter().any(|walk| walk.key == *key && !walk.full && walk.stack.first().is_some_and(|p| p == path))
        {
            return;
        }
        // Not followed if it is a symlink: a link out of the root, or a cycle,
        // must not turn into a walk of the disk (G11).
        if !std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir()) {
            return;
        }
        self.walks.push_back(Walk {
            key: key.clone(),
            serial: unit.serial,
            stack: vec![path.to_path_buf()],
            full: false,
        });
    }

    fn on_lost(&mut self, now: Instant) {
        for key in self.keys_with(|status| matches!(status, Status::Covered | Status::Pending)) {
            let Some(unit) = self.units.get_mut(&key) else { continue };
            unit.status = Status::Lost;
            // A walk under way saw only part of what happened; the recovery
            // walks again from the root.
            unit.serial += 1;
            for id in unit.subs.clone() {
                self.tell_lost(id, COVERAGE_LOST);
            }
        }
        let earliest = self.last_recovery.map_or(now, |last| last + RECOVERY_GAP);
        self.recovery_at = Some(earliest.max(now));
    }

    fn recover(&mut self) {
        self.recovery_at = None;
        self.last_recovery = Some(Instant::now());
        for key in self.keys_with(|status| status == Status::Lost) {
            self.setup(&key);
        }
    }

    // ---- walking --------------------------------------------------------

    fn walk_slice(&mut self) {
        let Some(mut walk) = self.walks.pop_front() else { return };
        if self.units.get(&walk.key).is_none_or(|unit| unit.serial != walk.serial) {
            return;
        }
        for _ in 0..WALK_SLICE {
            let Some(dir) = walk.stack.pop() else { break };
            // Registered before it is listed: an entry created after the
            // listing is announced by an event, one created before is in the
            // listing. The other order has a gap between the two.
            match self.acquire(&walk.key, &dir, false) {
                Ok(()) => {}
                Err(RegisterError::Missing | RegisterError::Denied) => continue,
                Err(RegisterError::Refused) => {
                    self.fail(&walk.key, COVERAGE_LOST);
                    return;
                }
            }
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                // The type comes from the directory entry and is the link's
                // own: a symlinked directory is not a directory here. And no
                // name but `.git` is skipped — `target` and `node_modules` can
                // hold tracked files (G11), while nothing under a `.git` can
                // be tracked by the repository around it.
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) && entry.file_name() != ".git" {
                    walk.stack.push(entry.path());
                }
            }
        }
        if !walk.stack.is_empty() {
            self.walks.push_front(walk);
        } else if walk.full {
            self.complete(&walk.key);
        } else if let Some(unit) = self.units.get(&walk.key) {
            // The new directory is registered only now; whatever was written
            // into it before that produced no event.
            for id in unit.subs.clone() {
                self.signal(id, Signal::Changed);
            }
        }
    }

    // ---- delivery -------------------------------------------------------

    fn flush_due(&mut self, now: Instant) {
        let due: Vec<u64> =
            self.subs.iter().filter(|(_, sub)| sub.due.is_some_and(|at| at <= now)).map(|(id, _)| *id).collect();
        for id in due {
            self.signal(id, Signal::Changed);
        }
    }

    fn deliver(&mut self) {
        for (id, signal) in std::mem::take(&mut self.outbox) {
            let Some(sub) = self.subs.get(&id) else { continue };
            if !sub.cell.alive.load(Ordering::Acquire) {
                continue;
            }
            let callback = sub.callback.clone();
            // A consumer that panics loses its own signal, not the worker.
            let _ = catch_unwind(AssertUnwindSafe(|| callback(signal)));
        }
    }
}

/// Removes `gone` and everything under it. Paths order by component, so the
/// descendants of a path sit right after it.
fn take_under(set: &mut BTreeSet<PathBuf>, gone: &Path) -> Vec<PathBuf> {
    let under: Vec<PathBuf> =
        set.range(gone.to_path_buf()..).take_while(|candidate| candidate.starts_with(gone)).cloned().collect();
    for path in &under {
        set.remove(path);
    }
    under
}

/// Below a `.git` entry, not the entry itself: a repository appearing or
/// vanishing at the root is news for the tree, what happens inside it is
/// watched by whoever asked for that directory.
fn inside_git_dir(relative: &Path) -> bool {
    let mut components = relative.components().peekable();
    while let Some(component) = components.next() {
        if component.as_os_str() == ".git" && components.peek().is_some() {
            return true;
        }
    }
    false
}
