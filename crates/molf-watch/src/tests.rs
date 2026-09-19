//! Against a real inotify, in temp dirs. The failures that a kernel will not
//! produce on demand — a watch limit, lost events, a backend that does not
//! start — come from a backend wrapped around the real one.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use crate::{
    Observe, Scope, Signal, Subscription, WatchMode, WatchState, Watcher,
    backend::{self, Backend, BackendFactory, EventSink, RawEvent, RawKind, RegisterError},
};

const PATIENCE: Duration = Duration::from_secs(5);
/// Longer than the coalescing window and a scheduler hiccup together: how long
/// "nothing arrives" is watched for before it is believed.
const QUIET: Duration = Duration::from_millis(400);

#[derive(Clone, Default)]
struct Heard(Arc<Mutex<Vec<(Signal, Instant)>>>);

impl Heard {
    fn callback(&self) -> crate::Callback {
        let log = self.0.clone();
        Arc::new(move |signal| log.lock().unwrap().push((signal, Instant::now())))
    }

    fn all(&self) -> Vec<Signal> {
        self.0.lock().unwrap().iter().map(|(signal, _)| *signal).collect()
    }

    fn count(&self, wanted: Signal) -> usize {
        self.all().into_iter().filter(|signal| *signal == wanted).count()
    }

    fn clear(&self) {
        self.0.lock().unwrap().clear();
    }

    fn wait_for(&self, wanted: Signal) {
        wait("a signal", || self.count(wanted) > 0);
    }

    fn wait_for_one_after(&self, wanted: Signal, moment: Instant) {
        wait("a signal after the moment", || {
            self.0.lock().unwrap().iter().any(|(signal, at)| *signal == wanted && *at >= moment)
        });
    }
}

fn wait(what: &str, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn dir_scope(path: &Path, names: &[&str]) -> Scope {
    Scope::Dir { path: path.to_path_buf(), names: Some(names.iter().map(OsString::from).collect()) }
}

fn tree_scope(root: &Path) -> Scope {
    Scope::Tree { root: root.to_path_buf() }
}

/// Subscribes and waits for the `Changed` that says the setup is done, so the
/// test's own writes are events and not part of the setup window.
fn settled(watcher: &Watcher, scope: Scope, heard: &Heard) -> Subscription {
    let subscription = watcher.subscribe(scope, heard.callback());
    heard.wait_for(Signal::Changed);
    std::thread::sleep(QUIET);
    heard.clear();
    subscription
}

#[test]
fn a_burst_is_gathered_and_its_last_write_is_still_announced() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("notes.txt");
    std::fs::write(&file, "0").unwrap();
    let watcher = Watcher::new(WatchMode::Auto);
    let heard = Heard::default();
    let _subscription = settled(&watcher, dir_scope(temp.path(), &["notes.txt"]), &heard);

    let writes = 200;
    for n in 0..writes {
        std::fs::write(&file, n.to_string()).unwrap();
    }
    let last_write = Instant::now();

    heard.wait_for_one_after(Signal::Changed, last_write);
    std::thread::sleep(QUIET);
    let signals = heard.count(Signal::Changed);
    // Each write is at least three events; ungathered that is six hundred.
    assert!(signals < writes / 4, "{signals} signals for {writes} writes");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), (writes - 1).to_string());
}

#[test]
fn a_save_through_rename_is_seen_by_name_and_the_temporary_file_is_not() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("main.rs");
    std::fs::write(&file, "old").unwrap();
    let watcher = Watcher::new(WatchMode::Auto);
    let heard = Heard::default();
    let _subscription = settled(&watcher, dir_scope(temp.path(), &["main.rs"]), &heard);

    let scratch = temp.path().join(".main.rs.tmp");
    std::fs::write(&scratch, "new").unwrap();
    std::thread::sleep(QUIET);
    assert_eq!(heard.all(), vec![], "somebody else's file in the same folder is not this document");

    std::fs::rename(&scratch, &file).unwrap();
    heard.wait_for(Signal::Changed);

    // The watch is on the folder, so the file's new inode is covered too.
    std::thread::sleep(QUIET);
    heard.clear();
    std::fs::write(&file, "newer").unwrap();
    heard.wait_for(Signal::Changed);
}

#[test]
fn a_new_directory_in_a_tree_is_registered_and_what_is_written_into_it_is_announced() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(temp.path().join("src")).unwrap();
    let watcher = Watcher::new(WatchMode::Auto);
    let heard = Heard::default();
    let _subscription = settled(&watcher, tree_scope(temp.path()), &heard);
    assert_eq!(watcher.stats().registered_dirs, 2);

    // Deep and at once: only `a` is announced by an event, the rest must be
    // found by looking.
    let deep = temp.path().join("src/a/b/c");
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::write(deep.join("first.txt"), "x").unwrap();
    let created = Instant::now();
    heard.wait_for_one_after(Signal::Changed, created);
    wait("the new directories", || watcher.stats().registered_dirs == 5);

    std::thread::sleep(QUIET);
    heard.clear();
    std::fs::write(deep.join("second.txt"), "y").unwrap();
    heard.wait_for(Signal::Changed);

    // Moved: the watches under the old name are gone, the new name is walked.
    std::thread::sleep(QUIET);
    heard.clear();
    std::fs::rename(temp.path().join("src/a"), temp.path().join("src/z")).unwrap();
    heard.wait_for(Signal::Changed);
    std::thread::sleep(QUIET);
    heard.clear();
    std::fs::write(temp.path().join("src/z/b/c/third.txt"), "z").unwrap();
    heard.wait_for(Signal::Changed);
    assert_eq!(watcher.stats().registered_dirs, 5);
}

#[test]
fn a_tree_does_not_enter_git_directories_or_follow_symlinked_ones() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    let outside = temp.path().join("outside/deep");
    std::fs::create_dir_all(root.join(".git/objects/ab")).unwrap();
    std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(temp.path().join("outside"), root.join("link")).unwrap();
    std::os::unix::fs::symlink(&root, root.join("node_modules/loop")).unwrap();

    let watcher = Watcher::new(WatchMode::Auto);
    let heard = Heard::default();
    let _subscription = settled(&watcher, tree_scope(&root), &heard);
    // repo, node_modules, node_modules/pkg — a name like `node_modules` is not
    // a reason to look away (G11).
    assert_eq!(watcher.stats().registered_dirs, 3);

    std::fs::write(outside.join("file"), "x").unwrap();
    std::fs::write(root.join(".git/objects/ab/cd"), "x").unwrap();
    std::thread::sleep(QUIET);
    assert_eq!(heard.all(), vec![]);

    std::fs::write(root.join("node_modules/pkg/index.js"), "x").unwrap();
    heard.wait_for(Signal::Changed);
}

#[test]
fn what_happens_inside_git_is_heard_by_who_asked_for_it_and_not_by_the_tree() {
    let temp = tempfile::tempdir().unwrap();
    let git_dir = temp.path().join(".git");
    std::fs::create_dir_all(&git_dir).unwrap();
    let watcher = Watcher::new(WatchMode::Auto);
    let tree = Heard::default();
    let meta = Heard::default();
    let _tree = settled(&watcher, tree_scope(temp.path()), &tree);
    let _meta = settled(&watcher, dir_scope(&git_dir, &["index", "HEAD"]), &meta);
    tree.clear();

    // What a git process of somebody else does: a lock, then the rename.
    std::fs::write(git_dir.join("index.lock"), "x").unwrap();
    std::thread::sleep(QUIET);
    assert_eq!(meta.all(), vec![], "a lock file is not the index");
    std::fs::rename(git_dir.join("index.lock"), git_dir.join("index")).unwrap();
    meta.wait_for(Signal::Changed);
    std::thread::sleep(QUIET);
    assert_eq!(tree.all(), vec![], "the tree shares the backend with `.git` and must not hear it");
}

#[test]
fn one_path_is_registered_once_and_released_with_its_last_subscriber() {
    let temp = tempfile::tempdir().unwrap();
    let sub_dir = temp.path().join("docs");
    std::fs::create_dir_all(&sub_dir).unwrap();
    let watcher = Watcher::new(WatchMode::Auto);
    let (first, second, tree) = (Heard::default(), Heard::default(), Heard::default());

    let first_sub = settled(&watcher, dir_scope(&sub_dir, &["a.md"]), &first);
    let second_sub = settled(&watcher, dir_scope(&sub_dir, &["b.md"]), &second);
    assert_eq!(watcher.stats().registered_dirs, 1);
    let tree_sub = settled(&watcher, tree_scope(temp.path()), &tree);
    assert_eq!(watcher.stats().registered_dirs, 2, "the tree shares `docs` with the documents");
    assert_eq!(watcher.stats().subscriptions, 3);

    // The panel closes; the documents under it stay served.
    drop(tree_sub);
    wait("the tree's own directory to go", || watcher.stats().registered_dirs == 1);
    first.clear();
    second.clear();
    std::fs::write(sub_dir.join("a.md"), "x").unwrap();
    first.wait_for(Signal::Changed);
    std::thread::sleep(QUIET);
    assert_eq!(second.all(), vec![], "a neighbour's file is not this document");

    drop(first_sub);
    std::thread::sleep(QUIET);
    assert_eq!(watcher.stats().registered_dirs, 1, "one subscriber left, one registration");
    first.clear();
    std::fs::write(sub_dir.join("a.md"), "y").unwrap();
    std::fs::write(sub_dir.join("b.md"), "y").unwrap();
    second.wait_for(Signal::Changed);
    std::thread::sleep(QUIET);
    assert_eq!(first.all(), vec![], "nothing reaches a subscription that is gone");

    drop(second_sub);
    wait("everything to be released", || {
        let stats = watcher.stats();
        stats.registered_dirs == 0 && stats.subscriptions == 0 && !stats.backend_alive && !stats.worker_running
    });

    // And it starts again from nothing.
    let again = Heard::default();
    let _again = settled(&watcher, dir_scope(&sub_dir, &["a.md"]), &again);
    std::fs::write(sub_dir.join("a.md"), "z").unwrap();
    again.wait_for(Signal::Changed);
}

#[test]
fn a_missing_directory_is_waited_for_at_its_nearest_ancestor() {
    let temp = tempfile::tempdir().unwrap();
    let wanted = temp.path().join("refs/heads/feature");
    let watcher = Watcher::new(WatchMode::Auto);
    let heard = Heard::default();
    let subscription = settled(&watcher, dir_scope(&wanted, &["x"]), &heard);
    assert_eq!(subscription.state(), WatchState::Native, "nothing can be missed in a folder that does not exist");

    std::fs::create_dir_all(&wanted).unwrap();
    std::fs::write(wanted.join("x"), "oid").unwrap();
    let written = Instant::now();
    heard.wait_for_one_after(Signal::Changed, written);

    std::thread::sleep(QUIET);
    heard.clear();
    std::fs::write(wanted.join("x"), "another oid").unwrap();
    heard.wait_for(Signal::Changed);
    assert_eq!(watcher.stats().registered_dirs, 1, "the anchors on the way down are let go");
}

#[test]
fn a_tree_whose_root_is_deleted_and_recreated_is_followed() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    std::fs::create_dir_all(root.join("src")).unwrap();
    let watcher = Watcher::new(WatchMode::Auto);
    let heard = Heard::default();
    let subscription = settled(&watcher, tree_scope(&root), &heard);

    std::fs::remove_dir_all(&root).unwrap();
    heard.wait_for(Signal::Changed);
    wait("the anchor", || watcher.stats().registered_dirs == 1);

    std::thread::sleep(QUIET);
    heard.clear();
    std::fs::create_dir_all(root.join("lib")).unwrap();
    heard.wait_for(Signal::Changed);
    wait("the new tree", || watcher.stats().registered_dirs == 2);
    std::thread::sleep(QUIET);
    heard.clear();
    std::fs::write(root.join("lib/mod.rs"), "x").unwrap();
    heard.wait_for(Signal::Changed);
    assert_eq!(subscription.state(), WatchState::Native);
    assert_eq!(heard.count(Signal::CoverageLost), 0);
}

/// The real backend with two levers: a budget of registrations, and a way to
/// say "events were lost" as the kernel would.
#[derive(Clone)]
struct Rigged {
    budget: Arc<AtomicUsize>,
    start: Arc<AtomicBool>,
    created: Arc<AtomicUsize>,
    sink: Arc<Mutex<Option<EventSink>>>,
}

impl Rigged {
    fn new(budget: usize) -> Self {
        Self {
            budget: Arc::new(AtomicUsize::new(budget)),
            start: Arc::new(AtomicBool::new(true)),
            created: Arc::new(AtomicUsize::new(0)),
            sink: Arc::default(),
        }
    }

    fn factory(&self) -> BackendFactory {
        let rig = self.clone();
        let real = backend::native();
        Arc::new(move |sink: EventSink| {
            rig.created.fetch_add(1, Ordering::SeqCst);
            if !rig.start.load(Ordering::SeqCst) {
                return None;
            }
            *rig.sink.lock().unwrap() = Some(sink.clone());
            let inner = real(sink)?;
            Some(Box::new(Limited { inner, budget: rig.budget.clone(), held: Vec::new() }) as Box<dyn Backend>)
        })
    }

    fn lose_events(&self) {
        let sink = self.sink.lock().unwrap().clone().expect("a backend");
        sink(RawEvent { kind: RawKind::Lost, paths: Vec::new() });
    }
}

struct Limited {
    inner: Box<dyn Backend>,
    budget: Arc<AtomicUsize>,
    held: Vec<PathBuf>,
}

impl Backend for Limited {
    fn watch(&mut self, dir: &Path, recursive: bool) -> Result<(), RegisterError> {
        if !self.held.iter().any(|held| held == dir) {
            if self.held.len() >= self.budget.load(Ordering::SeqCst) {
                return Err(RegisterError::Refused);
            }
            self.held.push(dir.to_path_buf());
        }
        self.inner.watch(dir, recursive)
    }

    fn unwatch(&mut self, dir: &Path) {
        self.held.retain(|held| held != dir);
        self.inner.unwatch(dir);
    }
}

#[test]
fn a_refused_registration_is_said_out_loud_and_retried_only_when_asked() {
    let temp = tempfile::tempdir().unwrap();
    for name in ["a", "b", "c", "d"] {
        std::fs::create_dir_all(temp.path().join(name)).unwrap();
    }
    let doc_dir = temp.path().join("a");
    let rig = Rigged::new(3);
    let watcher = Watcher::with_backend(WatchMode::Auto, rig.factory());

    let (doc, tree) = (Heard::default(), Heard::default());
    let doc_sub = settled(&watcher, dir_scope(&doc_dir, &["file"]), &doc);
    let tree_sub = watcher.subscribe(tree_scope(temp.path()), tree.callback());
    tree.wait_for(Signal::CoverageLost);
    assert_eq!(tree_sub.state(), WatchState::Polling { reason: "coverage_lost" });
    assert_eq!(tree.count(Signal::Changed), 0, "a half-watched tree is not announced as watched");
    // The part of the tree that did fit is given back; the document keeps its
    // own registration and its state.
    wait("the partial tree to be released", || watcher.stats().registered_dirs == 1);
    assert_eq!(doc_sub.state(), WatchState::Native);
    std::fs::write(doc_dir.join("file"), "x").unwrap();
    doc.wait_for(Signal::Changed);

    // No timer tries again: the limit is lifted and nothing happens by itself.
    rig.budget.store(100, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(tree_sub.state(), WatchState::Polling { reason: "coverage_lost" });

    watcher.retry();
    tree.wait_for(Signal::Restored);
    assert_eq!(tree_sub.state(), WatchState::Native);
    assert_eq!(watcher.stats().registered_dirs, 5);
    tree.clear();
    std::fs::write(temp.path().join("d/file"), "x").unwrap();
    tree.wait_for(Signal::Changed);
}

#[test]
fn a_new_subscription_retries_a_refused_scope() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(temp.path().join("a/b")).unwrap();
    let rig = Rigged::new(1);
    let watcher = Watcher::with_backend(WatchMode::Auto, rig.factory());
    let (first, second) = (Heard::default(), Heard::default());
    let first_sub = watcher.subscribe(tree_scope(temp.path()), first.callback());
    first.wait_for(Signal::CoverageLost);

    rig.budget.store(100, Ordering::SeqCst);
    let second_sub = watcher.subscribe(tree_scope(temp.path()), second.callback());
    first.wait_for(Signal::Restored);
    second.wait_for(Signal::Changed);
    assert_eq!(first_sub.state(), WatchState::Native);
    assert_eq!(second_sub.state(), WatchState::Native);
    assert_eq!(second.count(Signal::CoverageLost), 0);
}

#[test]
fn lost_events_mean_stale_now_and_a_walk_that_finds_what_was_missed() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(temp.path().join("src")).unwrap();
    let rig = Rigged::new(usize::MAX);
    let watcher = Watcher::with_backend(WatchMode::Auto, rig.factory());
    let heard = Heard::default();
    let subscription = settled(&watcher, tree_scope(temp.path()), &heard);

    rig.lose_events();
    heard.wait_for(Signal::CoverageLost);
    heard.wait_for(Signal::Restored);
    assert_eq!(subscription.state(), WatchState::Native);
    let signals = heard.all();
    let lost_at = signals.iter().position(|s| *s == Signal::CoverageLost).unwrap();
    let restored_at = signals.iter().position(|s| *s == Signal::Restored).unwrap();
    assert!(lost_at < restored_at, "{signals:?}");

    // Twice in a row does not mean two walks back to back: the second waits.
    heard.clear();
    rig.lose_events();
    heard.wait_for(Signal::CoverageLost);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(heard.count(Signal::Restored), 0, "recoveries are spaced");
    assert_eq!(subscription.state(), WatchState::Polling { reason: "coverage_lost" });
    heard.wait_for(Signal::Restored);
}

#[test]
fn a_backend_that_will_not_start_is_polling_with_its_own_reason() {
    let temp = tempfile::tempdir().unwrap();
    let rig = Rigged::new(usize::MAX);
    rig.start.store(false, Ordering::SeqCst);
    let watcher = Watcher::with_backend(WatchMode::Auto, rig.factory());
    let heard = Heard::default();
    let subscription = watcher.subscribe(dir_scope(temp.path(), &["f"]), heard.callback());
    heard.wait_for(Signal::CoverageLost);
    assert_eq!(subscription.state(), WatchState::Polling { reason: "backend_unavailable" });

    std::thread::sleep(QUIET);
    assert_eq!(rig.created.load(Ordering::SeqCst), 1, "not retried on its own");

    rig.start.store(true, Ordering::SeqCst);
    watcher.retry();
    heard.wait_for(Signal::Restored);
    assert_eq!(subscription.state(), WatchState::Native);
}

#[test]
fn poll_mode_holds_no_native_watches_and_says_so() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(temp.path().join("src")).unwrap();
    let watcher = Watcher::new(WatchMode::Poll);
    let heard = Heard::default();
    let subscription = watcher.subscribe(tree_scope(temp.path()), heard.callback());
    assert_eq!(subscription.state(), WatchState::Polling { reason: "configured" });

    std::fs::write(temp.path().join("src/file"), "x").unwrap();
    std::thread::sleep(QUIET);
    assert_eq!(heard.all(), vec![]);
    let stats = watcher.stats();
    assert_eq!((stats.registered_dirs, stats.backend_alive), (0, false));

    // S17 is applied live, both ways.
    watcher.set_mode(WatchMode::Auto);
    heard.wait_for(Signal::Restored);
    assert_eq!(subscription.state(), WatchState::Native);
    assert_eq!(watcher.stats().registered_dirs, 2);
    heard.clear();
    std::fs::write(temp.path().join("src/file"), "y").unwrap();
    heard.wait_for(Signal::Changed);

    watcher.set_mode(WatchMode::Poll);
    heard.wait_for(Signal::CoverageLost);
    assert_eq!(subscription.state(), WatchState::Polling { reason: "configured" });
    wait("the watches to be released", || {
        let stats = watcher.stats();
        stats.registered_dirs == 0 && !stats.backend_alive
    });
}

#[test]
fn reading_a_tree_is_not_a_change() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(temp.path().join("src")).unwrap();
    std::fs::write(temp.path().join("src/file"), "x").unwrap();
    let watcher = Watcher::new(WatchMode::Auto);
    let heard = Heard::default();
    let _subscription = settled(&watcher, tree_scope(temp.path()), &heard);

    // What a status does: list every directory, open and read files.
    for _ in 0..3 {
        for entry in std::fs::read_dir(temp.path().join("src")).unwrap() {
            let _ = std::fs::read(entry.unwrap().path()).unwrap();
        }
    }
    std::thread::sleep(QUIET);
    assert_eq!(heard.all(), vec![]);

    // The executable bit is a change git reports; it must not be filtered out
    // with the reads.
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(temp.path().join("src/file"), std::fs::Permissions::from_mode(0o755)).unwrap();
    heard.wait_for(Signal::Changed);
}
