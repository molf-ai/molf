//! A watcher that fires when the test says so, a sink that remembers, and a
//! bench that ties them to a temporary root.

use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};

use molf_proto::{DiffSide, DocumentBody, DocumentSource, DocumentState, DocumentStatus, TextBody, WirePath};
use molf_watch::{Callback, Observe, Scope, Signal, Subscription, SubscriptionHandle, WatchState};

use crate::{DocKey, DocPolicy, Documents};

/// Long enough for a loaded CI machine, short enough to fail today.
const PATIENCE: Duration = Duration::from_secs(20);
/// How long "nothing happens" is watched for.
pub const QUIET: Duration = Duration::from_millis(250);

#[derive(Default)]
pub struct FakeObserve {
    inner: Arc<Mutex<FakeInner>>,
}

struct FakeInner {
    next: u64,
    live: BTreeMap<u64, (Scope, Callback)>,
    state: WatchState,
    placed: usize,
}

impl Default for FakeInner {
    fn default() -> Self {
        Self { next: 0, live: BTreeMap::new(), state: WatchState::Native, placed: 0 }
    }
}

struct FakeHandle {
    id: u64,
    inner: Arc<Mutex<FakeInner>>,
}

impl SubscriptionHandle for FakeHandle {
    fn state(&self) -> WatchState {
        self.inner.lock().unwrap().state.clone()
    }
}

impl Drop for FakeHandle {
    fn drop(&mut self) {
        self.inner.lock().unwrap().live.remove(&self.id);
    }
}

impl Observe for FakeObserve {
    fn subscribe(&self, scope: Scope, callback: Callback) -> Subscription {
        let mut inner = self.inner.lock().unwrap();
        inner.next += 1;
        inner.placed += 1;
        let id = inner.next;
        inner.live.insert(id, (scope, callback));
        Box::new(FakeHandle { id, inner: self.inner.clone() })
    }
}

impl FakeObserve {
    /// To every live subscription, the way a real watcher's thread would:
    /// with none of its own locks held.
    pub fn fire(&self, signal: Signal) {
        let callbacks: Vec<Callback> =
            self.inner.lock().unwrap().live.values().map(|(_, callback)| callback.clone()).collect();
        for callback in callbacks {
            callback(signal);
        }
    }

    /// Only to the subscriptions that would see `name` change inside `dir`.
    /// Returns how many that was.
    pub fn fire_entry(&self, dir: &Path, name: &str) -> usize {
        let callbacks: Vec<Callback> = self
            .inner
            .lock()
            .unwrap()
            .live
            .values()
            .filter(|(scope, _)| match scope {
                Scope::Dir { path, names } => {
                    path == dir && names.as_ref().is_none_or(|names| names.iter().any(|n| n == OsStr::new(name)))
                }
                Scope::Tree { .. } => false,
            })
            .map(|(_, callback)| callback.clone())
            .collect();
        for callback in &callbacks {
            callback(Signal::Changed);
        }
        callbacks.len()
    }

    pub fn scopes(&self) -> Vec<Scope> {
        self.inner.lock().unwrap().live.values().map(|(scope, _)| scope.clone()).collect()
    }

    pub fn watches(&self, dir: &Path, name: Option<&str>) -> bool {
        self.scopes().iter().any(|scope| match scope {
            Scope::Dir { path, names } => {
                path == dir
                    && match (names, name) {
                        (None, None) => true,
                        (Some(names), Some(name)) => names.iter().any(|n| n == OsStr::new(name)),
                        _ => false,
                    }
            }
            Scope::Tree { .. } => false,
        })
    }

    pub fn live(&self) -> usize {
        self.inner.lock().unwrap().live.len()
    }

    /// Subscriptions ever placed, dropped ones included.
    pub fn placed(&self) -> usize {
        self.inner.lock().unwrap().placed
    }

    pub fn set_state(&self, state: WatchState) {
        self.inner.lock().unwrap().state = state;
    }
}

#[derive(Default)]
pub struct Seen {
    states: Mutex<Vec<(DocKey, DocumentState)>>,
    changed: Condvar,
}

impl Seen {
    fn push(&self, key: DocKey, state: DocumentState) {
        self.states.lock().unwrap().push((key, state));
        self.changed.notify_all();
    }

    pub fn of(&self, key: DocKey) -> Vec<DocumentState> {
        self.states.lock().unwrap().iter().filter(|(k, _)| *k == key).map(|(_, state)| state.clone()).collect()
    }

    pub fn count(&self) -> usize {
        self.states.lock().unwrap().len()
    }

    /// The first state of `key`, at or after position `from` in its history,
    /// that `pick` accepts.
    pub fn wait_from<T>(&self, key: DocKey, from: usize, what: &str, pick: impl Fn(&DocumentState) -> Option<T>) -> T {
        let deadline = Instant::now() + PATIENCE;
        let mut states = self.states.lock().unwrap();
        loop {
            if let Some(found) = states.iter().filter(|(k, _)| *k == key).skip(from).find_map(|(_, state)| pick(state))
            {
                return found;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                let history: Vec<String> = states.iter().filter(|(k, _)| *k == key).map(|(_, s)| brief(s)).collect();
                panic!("never saw {what}; history of {key:?}: {history:#?}");
            }
            states = self.changed.wait_timeout(states, left).unwrap().0;
        }
    }

    pub fn wait<T>(&self, key: DocKey, what: &str, pick: impl Fn(&DocumentState) -> Option<T>) -> T {
        self.wait_from(key, 0, what, pick)
    }
}

pub fn brief(state: &DocumentState) -> String {
    let body = match &state.body {
        None => "-".to_string(),
        Some(DocumentBody::Text(text)) => format!("text {:?}", text.text.chars().take(30).collect::<String>()),
        Some(DocumentBody::Diff { old, new, ops }) => {
            format!(
                "diff {}..{} ({} ops)",
                &old.version.chars().take(8).collect::<String>(),
                &new.version.chars().take(8).collect::<String>(),
                ops.len()
            )
        }
        Some(DocumentBody::Unknown) => "?".to_string(),
    };
    format!(
        "r{} {:?} {:?} [{body}] {:?}",
        state.revision,
        state.status,
        state.observation,
        state.error.as_ref().map(|e| e.to_string())
    )
}

pub fn text_of(state: &DocumentState) -> Option<&TextBody> {
    match &state.body {
        Some(DocumentBody::Text(text)) => Some(text),
        _ => None,
    }
}

pub struct Bench {
    // Dropped first, while the root still exists.
    pub docs: Arc<Documents>,
    pub fake: Arc<FakeObserve>,
    pub seen: Arc<Seen>,
    pub root: PathBuf,
    _temp: tempfile::TempDir,
}

/// Signals are what the tests drive, so the timers stay out of the way unless
/// a test is about them.
pub fn quiet_policy() -> DocPolicy {
    DocPolicy {
        reconcile: Duration::from_secs(3600),
        poll: Duration::from_secs(3600),
        debounce: Duration::from_millis(10),
    }
}

impl Bench {
    pub fn new() -> Self {
        Self::with_policy(quiet_policy())
    }

    pub fn with_policy(policy: DocPolicy) -> Self {
        let temp = tempfile::tempdir().unwrap();
        // Canonical, so that scopes can be compared with paths built here
        // (`/tmp` is a link on macOS, and may be anywhere).
        let root = fs::canonicalize(temp.path()).unwrap().join("root");
        fs::create_dir(&root).unwrap();
        let fake = Arc::new(FakeObserve::default());
        let seen = Arc::new(Seen::default());
        let sink = seen.clone();
        let docs = Documents::new(fake.clone(), policy, Arc::new(move |key, state| sink.push(key, state)));
        Self { docs, fake, seen, root, _temp: temp }
    }

    /// The directory above the root: for things that must be outside it.
    pub fn outside(&self) -> PathBuf {
        self.root.parent().unwrap().to_path_buf()
    }

    pub fn write(&self, relative: &str, content: impl AsRef<[u8]>) {
        let path = self.root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    /// The way editors save: a temporary file renamed over the name, which
    /// leaves the old inode — and any watch on it — behind.
    pub fn save_atomically(&self, relative: &str, content: impl AsRef<[u8]>) {
        let path = self.root.join(relative);
        let temporary = path.with_extension("tmp~");
        fs::write(&temporary, content).unwrap();
        fs::rename(&temporary, &path).unwrap();
    }

    pub fn file_source(&self, relative: &str) -> DocumentSource {
        DocumentSource::File { root: WirePath::from(self.root.as_path()), path: WirePath::from(relative) }
    }

    pub fn diff_source(&self, relative: &str, side: DiffSide) -> DocumentSource {
        DocumentSource::Diff {
            root: WirePath::from(self.root.as_path()),
            path: WirePath::from(relative),
            orig_path: None,
            side,
        }
    }

    pub fn open(&self, document: u64, source: DocumentSource) -> DocKey {
        let key = DocKey { client: 1, document };
        self.docs.open(key, source, None).unwrap();
        key
    }

    pub fn open_file(&self, document: u64, relative: &str) -> DocKey {
        self.open(document, self.file_source(relative))
    }

    pub fn wait_status(&self, key: DocKey, status: DocumentStatus) -> DocumentState {
        self.seen.wait(key, &format!("{status:?}"), |state| (state.status == status).then(|| state.clone()))
    }

    pub fn wait_text(&self, key: DocKey, text: &str) -> DocumentState {
        self.seen.wait(key, &format!("text {text:?}"), |state| (text_of(state)?.text == text).then(|| state.clone()))
    }

    /// Until no read is in flight and none is about to start.
    pub fn settle(&self) {
        let deadline = Instant::now() + PATIENCE;
        let mut calm = 0;
        while calm < 3 {
            assert!(Instant::now() < deadline, "the service never came to rest");
            calm = if self.docs.has_work() { 0 } else { calm + 1 };
            thread::sleep(Duration::from_millis(15));
        }
    }

    pub fn last(&self, key: DocKey) -> DocumentState {
        self.seen.of(key).last().cloned().expect("nothing was published")
    }

    // ---- git

    pub fn git(&self, args: &[&str]) {
        git_in(&self.root, args);
    }

    pub fn init_repository(&self) {
        self.git(&["init", "-q", "-b", "main"]);
    }

    pub fn commit_all(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
    }

    pub fn git_dir(&self) -> PathBuf {
        self.root.join(".git")
    }
}

pub fn git_in(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        // The developer's own configuration must not decide a test: signing,
        // hooks, a default branch, an autocrlf.
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .stdin(Stdio::null())
        .output()
        .expect("git is needed for these tests");
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// Asserts that nothing at all is published while `QUIET` passes.
pub fn assert_quiet(seen: &Seen, why: &str) {
    let before = seen.count();
    thread::sleep(QUIET);
    assert_eq!(seen.count(), before, "{why}");
}
