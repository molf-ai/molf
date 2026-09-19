//! Following a file as it changes on disk (V4, D64): nothing here involves an
//! agent, a hook or a git status — only the file system and the watcher.

use std::{
    fs,
    os::unix::fs::symlink,
    thread,
    time::{Duration, Instant},
};

use molf_proto::{DocumentStatus, Observation};
use molf_watch::{Signal, WatchState};

use super::support::{Bench, assert_quiet, quiet_policy, text_of};
use crate::DocPolicy;

#[test]
fn the_parent_directory_is_watched_for_the_name_so_a_save_through_rename_is_seen() {
    let bench = Bench::new();
    bench.write("src/lib.rs", "one\n");
    let key = bench.open_file(1, "src/lib.rs");
    let first = bench.wait_text(key, "one\n");
    bench.settle();

    // Not the file: its directory, for its name — and the directories above,
    // each for the name that leads down.
    assert!(bench.fake.watches(&bench.root.join("src"), Some("lib.rs")), "{:?}", bench.fake.scopes());
    assert!(bench.fake.watches(&bench.root, Some("src")));

    bench.save_atomically("src/lib.rs", "two\n");
    assert_eq!(bench.fake.fire_entry(&bench.root.join("src"), "lib.rs"), 1);
    let second = bench.wait_text(key, "two\n");
    assert_eq!(second.revision, first.revision + 1);

    // Stale came between the two, without a body and under the old revision.
    let states = bench.seen.of(key);
    let stale = states.iter().find(|state| state.status == DocumentStatus::Stale).expect("stale was announced");
    assert!(stale.body.is_none());
    assert_eq!(stale.revision, first.revision);
}

#[test]
fn a_signal_without_a_change_costs_two_small_states_and_no_revision() {
    let bench = Bench::new();
    bench.write("a.txt", "same");
    let key = bench.open_file(1, "a.txt");
    let ready = bench.wait_status(key, DocumentStatus::Ready);
    let before = bench.seen.of(key).len();

    // A burst, as a real save produces.
    for _ in 0..5 {
        bench.fake.fire(Signal::Changed);
    }
    let again =
        bench.seen.wait_from(key, before, "ready again", |s| (s.status == DocumentStatus::Ready).then(|| s.clone()));
    assert_eq!(again.revision, ready.revision);
    assert!(again.body.is_none(), "the text did not travel a second time");
    bench.settle();
    let after: Vec<_> = bench.seen.of(key).split_off(before);
    assert_eq!(after.iter().map(|s| s.status).collect::<Vec<_>>(), vec![DocumentStatus::Stale, DocumentStatus::Ready]);
}

#[test]
fn after_close_a_signal_publishes_nothing() {
    let bench = Bench::new();
    bench.write("a.txt", "one");
    let key = bench.open_file(1, "a.txt");
    bench.wait_status(key, DocumentStatus::Ready);
    bench.settle();
    assert!(bench.fake.live() > 0);

    bench.docs.close(key);
    assert_eq!(bench.fake.live(), 0, "the last consumer's watches are released");
    bench.write("a.txt", "two");
    bench.fake.fire(Signal::Changed);
    assert_quiet(&bench.seen, "a closed document stays closed");
    assert!(!bench.docs.has_work());
}

#[test]
fn a_removed_parent_is_followed_through_the_ancestor_that_still_exists() {
    let bench = Bench::new();
    bench.write("a/b/file.txt", "one");
    let key = bench.open_file(1, "a/b/file.txt");
    bench.wait_text(key, "one");
    bench.settle();
    let parent = bench.root.join("a/b");
    assert!(bench.fake.watches(&parent, Some("file.txt")));

    fs::remove_dir_all(bench.root.join("a")).unwrap();
    bench.fake.fire_entry(&parent, "file.txt");
    bench.wait_status(key, DocumentStatus::Missing);
    bench.settle();
    // Nothing is left to watch below the root, so the root is watched for `a`.
    assert!(bench.fake.watches(&bench.root, Some("a")));
    assert!(!bench.fake.watches(&parent, Some("file.txt")), "{:?}", bench.fake.scopes());

    // It comes back as another directory; the watch finds its way down again.
    bench.write("a/b/file.txt", "two");
    assert_eq!(bench.fake.fire_entry(&bench.root, "a"), 1);
    bench.wait_text(key, "two");
    bench.settle();
    assert!(bench.fake.watches(&parent, Some("file.txt")));
}

#[test]
fn a_parent_swapped_by_rename_is_noticed_and_watched_anew() {
    let bench = Bench::new();
    bench.write("dir/file.txt", "old tree");
    bench.write("next/file.txt", "new tree");
    let key = bench.open_file(1, "dir/file.txt");
    bench.wait_text(key, "old tree");
    bench.settle();
    let placed = bench.fake.placed();

    // No event happens *inside* `dir`: only its parent sees the swap.
    fs::rename(bench.root.join("dir"), bench.root.join("previous")).unwrap();
    fs::rename(bench.root.join("next"), bench.root.join("dir")).unwrap();
    assert_eq!(bench.fake.fire_entry(&bench.root, "dir"), 1);
    bench.wait_text(key, "new tree");
    bench.settle();
    assert!(bench.fake.placed() > placed, "same path, another directory: the watch was placed again");
    assert!(bench.fake.watches(&bench.root.join("dir"), Some("file.txt")));
}

#[test]
fn a_file_read_through_a_link_follows_the_link_and_its_target() {
    let bench = Bench::new();
    bench.write("real/one.txt", "one");
    bench.write("real/two.txt", "two");
    symlink("real/one.txt", bench.root.join("current.txt")).unwrap();
    let key = bench.open_file(1, "current.txt");
    bench.wait_text(key, "one");
    bench.settle();
    assert!(bench.fake.watches(&bench.root, Some("current.txt")));
    assert!(bench.fake.watches(&bench.root.join("real"), Some("one.txt")), "{:?}", bench.fake.scopes());

    // The target changes.
    bench.write("real/one.txt", "one!");
    bench.fake.fire_entry(&bench.root.join("real"), "one.txt");
    bench.wait_text(key, "one!");

    // The link changes.
    fs::remove_file(bench.root.join("current.txt")).unwrap();
    symlink("real/two.txt", bench.root.join("current.txt")).unwrap();
    bench.fake.fire_entry(&bench.root, "current.txt");
    bench.wait_text(key, "two");
    bench.settle();
    assert!(bench.fake.watches(&bench.root.join("real"), Some("two.txt")));
    assert!(!bench.fake.watches(&bench.root.join("real"), Some("one.txt")));

    // Pointed out of the root: shown as refused, and the outside is not watched.
    fs::write(bench.outside().join("secret.txt"), "secret").unwrap();
    fs::remove_file(bench.root.join("current.txt")).unwrap();
    symlink(bench.outside().join("secret.txt"), bench.root.join("current.txt")).unwrap();
    bench.fake.fire_entry(&bench.root, "current.txt");
    let refused = bench.wait_status(key, DocumentStatus::Error);
    assert!(refused.body.is_none());
    bench.settle();
    assert!(!bench.fake.watches(&bench.outside(), Some("secret.txt")), "{:?}", bench.fake.scopes());
}

#[test]
fn without_native_events_the_document_polls_its_own_file() {
    let policy = DocPolicy { poll: Duration::from_millis(40), ..quiet_policy() };
    let bench = Bench::with_policy(policy);
    bench.fake.set_state(WatchState::Polling { reason: "backend_unavailable" });
    bench.write("a.txt", "one");
    let key = bench.open_file(1, "a.txt");
    let first = bench.wait_text(key, "one");
    assert_eq!(first.observation, Observation::Polling { reason: "backend_unavailable".into() });

    // No signal at all.
    bench.write("a.txt", "two");
    let second = bench.wait_text(key, "two");
    assert_eq!(second.revision, first.revision + 1);

    // Polling an unchanged file says nothing.
    thread::sleep(Duration::from_millis(150));
    bench.settle();
    assert_quiet(&bench.seen, "identical content is not published again");
}

#[test]
fn lost_coverage_is_shown_polled_through_and_ends_with_restored() {
    let policy = DocPolicy { poll: Duration::from_millis(40), ..quiet_policy() };
    let bench = Bench::with_policy(policy);
    bench.write("a.txt", "one");
    let key = bench.open_file(1, "a.txt");
    bench.wait_text(key, "one");

    bench.fake.fire(Signal::CoverageLost);
    let lost = Observation::Polling { reason: "coverage_lost".into() };
    let stale = bench.seen.wait(key, "stale under lost coverage", |s| (s.observation == lost).then(|| s.clone()));
    assert_eq!(stale.status, DocumentStatus::Stale, "marked at once, before any re-read");

    bench.write("a.txt", "two");
    let polled = bench.wait_text(key, "two");
    assert_eq!(polled.observation, lost);

    bench.fake.fire(Signal::Restored);
    bench.seen.wait(key, "native again", |s| {
        (s.observation == Observation::Native && s.status == DocumentStatus::Ready).then_some(())
    });

    // Native again: the poll timer is gone, and only a signal brings news.
    bench.settle();
    bench.write("a.txt", "three");
    assert_quiet(&bench.seen, "no polling while native");
    bench.fake.fire_entry(&bench.root, "a.txt");
    bench.wait_text(key, "three");
}

#[test]
fn a_missed_event_is_caught_by_the_reconcile_check() {
    let policy = DocPolicy { reconcile: Duration::from_millis(60), ..quiet_policy() };
    let bench = Bench::with_policy(policy);
    bench.write("a.txt", "one");
    let key = bench.open_file(1, "a.txt");
    bench.wait_text(key, "one");

    bench.write("a.txt", "two");
    let caught = bench.wait_text(key, "two");
    assert_eq!(caught.observation, Observation::Native);
}

#[test]
fn new_intervals_apply_to_what_is_already_open() {
    let bench = Bench::new();
    bench.write("a.txt", "one");
    let key = bench.open_file(1, "a.txt");
    bench.wait_text(key, "one");
    bench.settle();

    bench.write("a.txt", "two");
    assert_quiet(&bench.seen, "an hour between checks");
    bench.docs.set_intervals(Duration::from_millis(40), Duration::from_millis(40));
    bench.wait_text(key, "two");
}

#[test]
fn refresh_reads_now_and_places_the_watches_again() {
    let bench = Bench::new();
    bench.write("a.txt", "one");
    let key = bench.open_file(1, "a.txt");
    bench.wait_text(key, "one");
    bench.settle();
    let placed = bench.fake.placed();

    bench.write("a.txt", "two");
    bench.docs.refresh(key);
    bench.wait_text(key, "two");
    bench.settle();
    assert!(bench.fake.placed() > placed, "an explicit Refresh is when a failed watch gets another attempt");
    assert_eq!(bench.fake.live(), bench.fake.scopes().len());
}

#[test]
fn a_file_written_without_pause_still_refreshes_and_never_runs_two_reads_at_once() {
    let bench = Bench::new();
    bench.write("log.txt", "0\n");
    let key = bench.open_file(1, "log.txt");
    bench.wait_text(key, "0\n");

    // Signals closer together than the debounce, for much longer than it.
    let end = Instant::now() + Duration::from_millis(400);
    let mut line = 0;
    while Instant::now() < end {
        line += 1;
        bench.write("log.txt", format!("{line}\n"));
        bench.fake.fire_entry(&bench.root, "log.txt");
        thread::sleep(Duration::from_millis(2));
    }
    bench.wait_text(key, &format!("{line}\n"));
    bench.settle();

    let states = bench.seen.of(key);
    let bodies = states.iter().filter(|state| text_of(state).is_some()).count();
    assert!(bodies > 2, "updates arrived during the burst, not only after it ({bodies})");
    assert!(bodies < line, "and the burst was coalesced ({bodies} reads for {line} writes)");
    assert!(states.windows(2).all(|pair| pair[0].revision <= pair[1].revision));
    let mut revisions: Vec<u64> = states.iter().filter(|s| s.body.is_some()).map(|s| s.revision).collect();
    let total = revisions.len();
    revisions.dedup();
    assert_eq!(revisions.len(), total, "a revision never carries two bodies");
}
