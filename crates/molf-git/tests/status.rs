//! Status, its scheduling and its observation (G3, TS6 "watcher").

mod common;

use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use common::*;
use molf_git::{GitEvent, GitPolicy, GitService};
use molf_proto::{ErrorCode, Freshness, GitChange, Observation};
use molf_watch::{Callback, Observe, Scope, Signal, Subscription, SubscriptionHandle, WatchMode, WatchState};

#[test]
fn the_first_watcher_starts_the_read_and_the_second_shares_it() {
    let repo = Repo::new();
    repo.write("new.txt", "x");
    let bench = Bench::new();

    let first = bench.service.watch(&repo.root);
    assert_eq!(bench.service.last_status(&repo.root).unwrap().freshness, Freshness::Loading);
    let second = bench.service.watch(&repo.root);
    let status = bench.settled(&repo.root);
    assert!(has_entry(&status, "new.txt"));
    assert_eq!(status.branch.as_deref(), Some("main"));
    assert_eq!(status.head.as_deref(), Some(repo.head().as_str()));
    assert_eq!(status.observation, Observation::Native);

    let published = bench.heard.statuses(&repo.root);
    assert_eq!(published[0].freshness, Freshness::Loading, "the first thing said is that nothing is known yet");
    assert_eq!(published.iter().filter(|s| s.freshness == Freshness::Loading).count(), 1);
    // The initial read and the reconcile after the watches landed — for two
    // watchers exactly as for one.
    let runs = bench.service.stats().status_runs;
    assert!(runs <= 3, "{runs} status runs for two watchers");
    assert_eq!(bench.service.stats().watched_roots, 1);

    // One leaves; the other is still served.
    bench.service.unwatch(first);
    repo.write("later.txt", "x");
    bench.status(&repo.root, "the new file", |status| has_entry(status, "later.txt"));

    // The last one leaves: no watches, no reads, nothing remembered.
    bench.service.unwatch(second);
    wait("the watches to be released", || {
        let stats = bench.watcher.stats();
        (stats.subscriptions == 0 && stats.registered_dirs == 0 && !stats.worker_running).then_some(())
    });
    assert_eq!(bench.service.last_status(&repo.root), None);
    let before = bench.service.stats();
    repo.write("unseen.txt", "x");
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(bench.service.stats(), before, "nobody watches, nothing runs");
    assert_eq!(before.watched_roots, 0);
}

#[test]
fn unborn_detached_renamed_and_conflicted_are_told_apart() {
    let repo = Repo::unborn();
    repo.write("first.txt", "1\n");
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let status = bench.settled(&repo.root);
    assert_eq!((status.branch.as_deref(), status.head.clone(), status.detached), (Some("main"), None, false));
    assert_eq!(entry(&status, "first.txt").worktree, GitChange::Untracked);

    repo.git(&["add", "--", "first.txt"]);
    repo.git(&["commit", "-q", "-m", "one"]);
    let head = repo.head();
    let status = bench.status(&repo.root, "the first commit", |status| status.head.as_deref() == Some(head.as_str()));
    assert_eq!(status.branch.as_deref(), Some("main"));

    // A rename keeps both names.
    repo.git(&["mv", "first.txt", "renamed.txt"]);
    let status = bench.status(&repo.root, "the rename", |status| has_entry(status, "renamed.txt"));
    let renamed = entry(&status, "renamed.txt");
    assert_eq!(renamed.index, GitChange::Renamed);
    assert_eq!(renamed.orig_path.as_ref().map(|p| p.display()), Some("first.txt".to_string()));
    repo.git(&["commit", "-q", "-m", "renamed"]);

    // Detached: no branch, still a commit.
    repo.git(&["checkout", "-q", "--detach"]);
    let status = bench.status(&repo.root, "the detached head", |status| status.detached);
    assert_eq!((status.branch.clone(), status.head.clone()), (None, Some(repo.head())));
    repo.git(&["checkout", "-q", "main"]);

    // A conflict: both sides changed the same line.
    repo.git(&["checkout", "-q", "-b", "side"]);
    repo.write("renamed.txt", "side\n");
    repo.git(&["commit", "-q", "-am", "side"]);
    repo.git(&["checkout", "-q", "main"]);
    repo.write("renamed.txt", "main\n");
    repo.git(&["commit", "-q", "-am", "main"]);
    assert!(!repo.git_ok(&["merge", "-q", "side"]), "the merge must conflict");
    let status = bench.status(&repo.root, "the conflict", |status| status.in_progress.is_some());
    assert_eq!(status.in_progress.as_deref(), Some("merge"));
    let conflicted = entry(&status, "renamed.txt");
    assert!(conflicted.conflicted && conflicted.is_changed() && !conflicted.is_staged());
    assert_eq!((conflicted.index, conflicted.worktree), (GitChange::Unmerged, GitChange::Unmerged));
}

#[test]
fn a_burst_of_writes_is_a_few_reads_and_the_last_write_is_in_the_answer() {
    let repo = Repo::new();
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    bench.settled(&repo.root);
    let before = bench.service.stats().status_runs;

    let started = Instant::now();
    let mut writes = 0;
    while started.elapsed() < Duration::from_millis(1500) {
        repo.write("base.txt", format!("{writes}\n"));
        writes += 1;
        std::thread::sleep(Duration::from_millis(5));
    }
    repo.write("last.txt", "the last write of the burst");

    let status = bench.status(&repo.root, "the last write", |status| {
        status.freshness == Freshness::Fresh && has_entry(status, "last.txt")
    });
    assert_eq!(entry(&status, "base.txt").worktree, GitChange::Modified);
    bench.settled(&repo.root);
    let runs = bench.service.stats().status_runs - before;
    // 1.5 s of continuous writing: a read at most once a second while it lasts
    // (max_wait), one after it, and slack for a slow machine.
    assert!(writes > 50, "the burst was only {writes} writes");
    assert!((1..=5).contains(&runs), "{runs} status runs for {writes} writes");
}

#[test]
fn our_own_reads_do_not_cause_the_next_one() {
    let repo = Repo::new();
    for dir in ["src/a", "src/b", "docs"] {
        repo.write(Path::new(dir).join("file.txt"), "x");
    }
    repo.write("base.txt", "changed\n");
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    bench.settled(&repo.root);

    let before = bench.service.stats();
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(bench.service.stats(), before, "an idle worktree starts no git process");

    // Somebody else's plain `git status` takes `index.lock` and rewrites the
    // index. That is a real change of the index and is read once — and then it
    // is quiet again, instead of the two of us waking each other forever.
    repo.git(&["status"]);
    bench.settled(&repo.root);
    let after_theirs = bench.service.stats();
    assert!(after_theirs.status_runs - before.status_runs <= 2, "{after_theirs:?} after {before:?}");
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(bench.service.stats(), after_theirs);
}

#[test]
fn what_other_git_processes_do_is_seen_through_the_git_directory() {
    let repo = Repo::new();
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let status = bench.settled(&repo.root);

    // Touches the branch ref and nothing in the worktree, not even the index.
    repo.git(&["commit", "-q", "--allow-empty", "-m", "empty"]);
    let head = repo.head();
    let moved = bench.status(&repo.root, "the new head", |status| status.head.as_deref() == Some(head.as_str()));
    assert!(moved.revision > status.revision);

    // The index alone.
    repo.write("base.txt", "staged elsewhere\n");
    repo.git(&["add", "--", "base.txt"]);
    let staged = bench.status(&repo.root, "their add", |status| {
        status.entries.iter().any(|entry| entry.is_staged()) && status.freshness == Freshness::Fresh
    });
    assert_ne!(staged.index_version, status.index_version);

    // Packed refs, then a branch whose folder does not exist yet.
    repo.git(&["pack-refs", "--all"]);
    repo.git(&["checkout", "-q", "-b", "feature/x"]);
    bench.status(&repo.root, "the new branch", |status| status.branch.as_deref() == Some("feature/x"));
    bench.settled(&repo.root);
    repo.git(&["commit", "-q", "-m", "on the feature"]);
    let head = repo.head();
    bench.status(&repo.root, "the commit on it", |status| status.head.as_deref() == Some(head.as_str()));

    // `.gitignore` and `info/exclude` change the answer without changing a
    // single tracked file.
    repo.write("noise.log", "x");
    bench.status(&repo.root, "the untracked file", |status| has_entry(status, "noise.log"));
    std::fs::write(repo.path(".git/info/exclude"), "*.log\n").unwrap();
    bench.status(&repo.root, "the exclusion", |status| !has_entry(status, "noise.log"));
}

#[test]
fn a_linked_worktree_has_its_own_index_and_shares_the_refs() {
    let repo = Repo::new();
    let linked = repo.temp.path().canonicalize().unwrap().join("linked");
    repo.git(&["worktree", "add", "-q", "-b", "side", linked.to_str().unwrap()]);
    let bench = Bench::new();
    bench.service.watch(&linked);
    let status = bench.settled(&linked);
    assert_eq!(status.branch.as_deref(), Some("side"));

    std::fs::write(linked.join("base.txt"), "in the linked worktree\n").unwrap();
    git(&linked, &["add", "--", "base.txt"]);
    bench.status(&linked, "the add in the linked worktree", |status| status.entries.iter().any(|e| e.is_staged()));
    git(&linked, &["commit", "-q", "-m", "side"]);
    let head = String::from_utf8(git(&linked, &["rev-parse", "HEAD"]).stdout).unwrap().trim().to_string();
    let after = bench.status(&linked, "the commit", |status| status.head.as_deref() == Some(head.as_str()));
    assert!(after.entries.is_empty());

    // The main worktree is another worktree: another identity, its own status.
    let main = bench.service.context(Some(&repo.root), &[]);
    assert_ne!(main[0].identity, status.identity);
}

#[test]
fn a_failed_read_keeps_what_was_shown_and_is_not_a_clean_tree() {
    let repo = Repo::new();
    repo.write("base.txt", "changed\n");
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let good = bench.settled(&repo.root);
    assert_eq!(good.entries.len(), 1);

    let hidden = repo.temp.path().join("hidden-git");
    std::fs::rename(repo.path(".git"), &hidden).unwrap();
    let broken = bench.status(&repo.root, "the error", |status| status.freshness == Freshness::Error);
    assert_eq!(broken.entries, good.entries, "an error never looks like a clean tree");
    assert_eq!(broken.revision, good.revision);
    assert_eq!(broken.error.as_ref().map(|error| error.code), Some(ErrorCode::Missing));

    // And it does not spin: the next attempt waits for an event or the timer.
    let before = bench.service.stats();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(bench.service.stats(), before);

    std::fs::rename(&hidden, repo.path(".git")).unwrap();
    let back = bench.status(&repo.root, "the recovery", |status| status.freshness == Freshness::Fresh);
    assert_eq!((back.entries, back.error), (good.entries, None));
}

#[test]
fn a_worktree_replaced_by_another_repository_is_another_identity() {
    let repo = Repo::new();
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let old = bench.settled(&repo.root);

    std::fs::remove_dir_all(&repo.root).unwrap();
    bench.status(&repo.root, "the missing root", |status| status.freshness == Freshness::Error);
    std::fs::create_dir_all(&repo.root).unwrap();
    init(&repo.root);
    repo.write("other.txt", "another repository\n");

    let new = bench.status(&repo.root, "the new repository", |status| {
        status.freshness == Freshness::Fresh && has_entry(status, "other.txt")
    });
    assert_ne!(new.identity, old.identity);
    assert_eq!(new.head, None);
    assert!(new.revision > old.revision);

    // An action aimed at the old worktree does not land in the new one.
    let mut request = listed("stale-identity", &new, &[Path::new("other.txt")]);
    request.identity = old.identity.clone();
    bench.service.stage(request).expect("accepted");
    match bench.finished("stale-identity") {
        molf_proto::GitOutcome::Failed { error } => assert_eq!(error.code, ErrorCode::Stale),
        other => panic!("{other:?}"),
    }
    assert!(repo.staged_names().is_empty());
}

// ---- a watcher that can be told to fail ---------------------------------

type ScriptedSub = (Scope, Callback, Arc<Mutex<WatchState>>);

#[derive(Default)]
struct Scripted {
    subs: Mutex<Vec<ScriptedSub>>,
}

struct ScriptedHandle(Arc<Mutex<WatchState>>);

impl SubscriptionHandle for ScriptedHandle {
    fn state(&self) -> WatchState {
        self.0.lock().unwrap().clone()
    }
}

impl Observe for Scripted {
    fn subscribe(&self, scope: Scope, callback: Callback) -> Subscription {
        let state = Arc::new(Mutex::new(WatchState::Native));
        self.subs.lock().unwrap().push((scope, callback, state.clone()));
        Box::new(ScriptedHandle(state))
    }
}

impl Scripted {
    fn tell(&self, state: WatchState, signal: Signal) {
        for (_, callback, cell) in self.subs.lock().unwrap().iter() {
            *cell.lock().unwrap() = state.clone();
            callback(signal);
        }
    }
}

#[test]
fn lost_coverage_is_stale_at_once_and_polled_until_it_is_back() {
    let repo = Repo::new();
    let scripted = Arc::new(Scripted::default());
    let events: Arc<Mutex<Vec<GitEvent>>> = Arc::default();
    let sink = events.clone();
    let policy = GitPolicy { poll: Duration::from_millis(300), ..GitPolicy::default() };
    let service = GitService::new(scripted.clone(), policy, Arc::new(move |event| sink.lock().unwrap().push(event)));
    service.watch(&repo.root);
    let fresh = wait("the first status", || {
        service.last_status(&repo.root).filter(|status| status.freshness == Freshness::Fresh)
    });
    assert_eq!(fresh.observation, Observation::Native);

    // No event will ever come from this watcher: what follows is found by
    // polling alone.
    events.lock().unwrap().clear();
    scripted.tell(WatchState::Polling { reason: "coverage_lost" }, Signal::CoverageLost);
    let first = wait("the stale status", || {
        events.lock().unwrap().iter().find_map(|event| match event {
            GitEvent::Status(status) => Some(status.clone()),
            _ => None,
        })
    });
    assert_eq!(first.freshness, Freshness::Stale, "stale is said before anything is re-read");
    assert_eq!(first.observation, Observation::Polling { reason: "coverage_lost".into() });

    let polled = wait("a fresh status while polling", || {
        service.last_status(&repo.root).filter(|status| status.freshness == Freshness::Fresh)
    });
    assert_eq!(polled.observation, Observation::Polling { reason: "coverage_lost".into() });

    repo.write("unannounced.txt", "x");
    wait("the file nobody announced", || {
        service.last_status(&repo.root).filter(|status| has_entry(status, "unannounced.txt"))
    });
    let runs = service.stats().status_runs;
    std::thread::sleep(Duration::from_millis(1300));
    let polled_runs = service.stats().status_runs - runs;
    assert!((2..=5).contains(&polled_runs), "{polled_runs} reads in 1.3 s at a 300 ms poll");

    scripted.tell(WatchState::Native, Signal::Restored);
    wait("native again", || service.last_status(&repo.root).filter(|status| status.observation == Observation::Native));
    wait("fresh again", || service.last_status(&repo.root).filter(|status| status.freshness == Freshness::Fresh));
    std::thread::sleep(Duration::from_millis(500));
    let runs = service.stats().status_runs;
    std::thread::sleep(Duration::from_millis(1300));
    assert_eq!(service.stats().status_runs, runs, "no polling once events are back");
}

#[test]
fn poll_mode_is_shown_and_still_finds_changes() {
    let repo = Repo::new();
    let policy = GitPolicy { poll: Duration::from_millis(300), ..GitPolicy::default() };
    let bench = Bench::with(policy, WatchMode::Poll);
    bench.service.watch(&repo.root);
    let status = bench.status(&repo.root, "the first status", |status| status.freshness == Freshness::Fresh);
    assert_eq!(status.observation, Observation::Polling { reason: "configured".into() });
    assert_eq!(bench.watcher.stats().registered_dirs, 0);

    repo.write("found-by-polling.txt", "x");
    bench.status(&repo.root, "the polled change", |status| has_entry(status, "found-by-polling.txt"));

    // S17 live: the interval can be changed under a running service.
    bench.service.set_intervals(Duration::from_secs(60), Duration::from_secs(60));
    std::thread::sleep(Duration::from_millis(400));
    let runs = bench.service.stats().status_runs;
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(bench.service.stats().status_runs, runs);
}

#[test]
fn refresh_joins_the_scheduler_instead_of_starting_a_second_read() {
    let repo = Repo::new();
    let policy = GitPolicy { reconcile: Duration::from_secs(600), ..GitPolicy::default() };
    let bench = Bench::with(policy, WatchMode::Poll);
    bench.service.watch(&repo.root);
    bench.status(&repo.root, "the first status", |status| status.freshness == Freshness::Fresh);
    bench.service.set_intervals(Duration::from_secs(600), Duration::from_secs(600));
    std::thread::sleep(Duration::from_millis(300));

    repo.write("only-refresh-finds-this.txt", "x");
    let runs = bench.service.stats().status_runs;
    for _ in 0..20 {
        bench.service.refresh(&repo.root);
    }
    bench.status(&repo.root, "the refreshed status", |status| has_entry(status, "only-refresh-finds-this.txt"));
    std::thread::sleep(Duration::from_millis(600));
    let started = bench.service.stats().status_runs - runs;
    assert!((1..=2).contains(&started), "{started} reads for twenty presses of Refresh");
}
