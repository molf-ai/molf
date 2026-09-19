//! Listings for Files, and following an expanded folder (V11, V12, TS6
//! "files"). No test here needs a repository: Files works outside git.

use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use molf_proto::{DirEntry, DirectoryStatus, EntryKind, RefusedReason};
use molf_watch::{Signal, WatchState};

use super::support::{Bench, QUIET, quiet_policy};
use crate::{DocPolicy, PORTION, continuation_revision};

fn names(entries: &[DirEntry]) -> Vec<String> {
    entries.iter().map(|entry| entry.name.display()).collect()
}

fn counter() -> (Arc<AtomicUsize>, Arc<dyn Fn() + Send + Sync>) {
    let count = Arc::new(AtomicUsize::new(0));
    let bump = count.clone();
    (
        count,
        Arc::new(move || {
            bump.fetch_add(1, Ordering::SeqCst);
        }),
    )
}

fn wait_count(count: &AtomicUsize, at_least: usize) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while count.load(Ordering::SeqCst) < at_least {
        assert!(
            Instant::now() < deadline,
            "on_change was called {} times, expected {at_least}",
            count.load(Ordering::SeqCst)
        );
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn only_the_requested_directory_folders_first_then_by_name() {
    let bench = Bench::new();
    for file in
        ["b.txt", "A.txt", "a.txt", ".hidden", "Makefile", "main.rs", "zeta/deep/file.txt", "Beta/x", ".git-like/x"]
    {
        bench.write(file, "");
    }
    let listing = bench.docs.list_directory(&bench.root, Path::new(""), 7, None);
    assert_eq!((listing.status, listing.request), (DirectoryStatus::Ready, 7));
    assert_eq!(listing.root.as_path(), bench.root);
    assert!(listing.continuation.is_none() && !listing.revision.is_empty());
    // Hidden entries are listed — hiding them is the window's setting — and
    // case does not split the alphabet in two.
    assert_eq!(
        names(&listing.entries),
        [".git-like", "Beta", "zeta", ".hidden", "A.txt", "a.txt", "b.txt", "main.rs", "Makefile"]
    );
    assert!(listing.entries[..3].iter().all(|entry| entry.kind == EntryKind::Directory));
    assert!(listing.entries[3..].iter().all(|entry| entry.kind == EntryKind::File && !entry.symlink));

    // One level: `zeta/deep` is reached only by asking for it.
    let nested = bench.docs.list_directory(&bench.root, Path::new("zeta"), 8, None);
    assert_eq!(names(&nested.entries), ["deep"]);
    assert_ne!(nested.revision, listing.revision);
}

#[test]
fn a_large_directory_comes_in_portions_and_a_changed_one_starts_over() {
    let bench = Bench::new();
    let total = PORTION * 2 + 10;
    for index in 0..total {
        bench.write(&format!("big/f{index:05}.txt"), "");
    }
    let big = Path::new("big");

    let first = bench.docs.list_directory(&bench.root, big, 1, None);
    assert_eq!(first.entries.len(), PORTION);
    let token = first.continuation.clone().expect("the listing says it is partial");
    assert_eq!(continuation_revision(&token), Some(first.revision.as_str()));

    let second = bench.docs.list_directory(&bench.root, big, 2, Some(&token));
    let third = bench.docs.list_directory(&bench.root, big, 3, second.continuation.as_deref());
    assert_eq!((second.revision.as_str(), third.revision.as_str()), (first.revision.as_str(), first.revision.as_str()));
    assert_eq!((second.entries.len(), third.entries.len()), (PORTION, 10));
    assert!(third.continuation.is_none());
    let all: Vec<String> = [&first, &second, &third].into_iter().flat_map(|listing| names(&listing.entries)).collect();
    let expected: Vec<String> = (0..total).map(|index| format!("f{index:05}.txt")).collect();
    assert_eq!(all, expected, "the portions are one ordered listing, nothing twice and nothing skipped");

    // The directory changes between two portions. The continuation is not
    // honoured against another state: the answer is the first portion of the
    // new one, under its new revision, and the window starts over.
    bench.write("big/a-new-first.txt", "");
    let restarted = bench.docs.list_directory(&bench.root, big, 4, Some(&token));
    assert_eq!(restarted.status, DirectoryStatus::Ready);
    assert_ne!(restarted.revision, first.revision);
    assert_ne!(continuation_revision(&token), Some(restarted.revision.as_str()));
    assert_eq!(restarted.entries[0].name.display(), "a-new-first.txt");
    assert_eq!(restarted.entries.len(), PORTION);

    // A token that is not one of ours is the same case.
    let garbage = bench.docs.list_directory(&bench.root, big, 5, Some("not-a-token"));
    assert_eq!(names(&garbage.entries), names(&restarted.entries));

    // Content is not part of a directory's state; names are.
    bench.write("big/a-new-first.txt", "now with content");
    assert_eq!(bench.docs.list_directory(&bench.root, big, 6, None).revision, restarted.revision);
}

#[test]
fn links_special_files_and_loops_are_flagged_and_nothing_outside_is_listed() {
    let bench = Bench::new();
    bench.write("dir/file.txt", "");
    fs::write(bench.outside().join("secret.txt"), "").unwrap();
    symlink("dir", bench.root.join("to-dir")).unwrap();
    symlink("dir/file.txt", bench.root.join("to-file")).unwrap();
    symlink("nowhere", bench.root.join("broken")).unwrap();
    symlink(bench.outside(), bench.root.join("escape")).unwrap();
    symlink(bench.outside().join("secret.txt"), bench.root.join("escape-file")).unwrap();
    symlink("..", bench.root.join("dir/loop")).unwrap();
    let _socket = std::os::unix::net::UnixListener::bind(bench.root.join("sock")).unwrap();

    let listing = bench.docs.list_directory(&bench.root, Path::new(""), 1, None);
    let entry = |name: &str| {
        listing.entries.iter().find(|entry| entry.name.display() == name).unwrap_or_else(|| panic!("{name}")).clone()
    };
    let flags = |name: &str| {
        let entry = entry(name);
        (entry.kind, entry.symlink, entry.outside_root, entry.broken)
    };
    assert_eq!(flags("dir"), (EntryKind::Directory, false, false, false));
    // The kind is the target's, so a linked folder sorts with the folders.
    assert_eq!(flags("to-dir"), (EntryKind::Directory, true, false, false));
    assert_eq!(flags("to-file"), (EntryKind::File, true, false, false));
    assert_eq!(flags("broken"), (EntryKind::File, true, false, true));
    assert_eq!(flags("escape"), (EntryKind::Directory, true, true, false));
    assert_eq!(flags("escape-file"), (EntryKind::File, true, true, false));
    assert_eq!(flags("sock"), (EntryKind::Special, false, false, false));
    assert_eq!(names(&listing.entries)[..3], ["dir", "escape", "to-dir"]);

    // Inside the root a link is just a folder.
    assert_eq!(
        names(&bench.docs.list_directory(&bench.root, Path::new("to-dir"), 2, None).entries),
        ["loop", "file.txt"]
    );

    // Out of the root: by link, by `..`, by an absolute path. Never listed.
    for path in ["escape", "..", "dir/../..", bench.outside().to_str().unwrap()] {
        let refused = bench.docs.list_directory(&bench.root, Path::new(path), 3, None);
        assert_eq!(refused.status, DirectoryStatus::Error, "{path}");
        assert!(refused.entries.is_empty(), "{path}");
    }

    // A link to its own ancestor is listed as a row and never expanded.
    let looped = bench.docs.list_directory(&bench.root, Path::new("dir/loop"), 4, None);
    assert_eq!((looped.status, looped.entries.len()), (DirectoryStatus::Error, 0));
    let beyond = bench.docs.list_directory(&bench.root, Path::new("dir/loop/dir"), 5, None);
    assert_eq!(beyond.status, DirectoryStatus::Error);
}

#[test]
fn what_cannot_be_listed_says_why() {
    let bench = Bench::new();
    bench.write("file.txt", "");
    bench.write("locked/inside.txt", "");

    assert_eq!(bench.docs.list_directory(&bench.root, Path::new("nope"), 1, None).status, DirectoryStatus::Missing);
    assert_eq!(
        bench.docs.list_directory(&bench.root, Path::new("file.txt"), 2, None).status,
        DirectoryStatus::NotDirectory
    );
    assert_eq!(
        bench.docs.list_directory(&bench.root.join("gone"), Path::new(""), 3, None).status,
        DirectoryStatus::Missing
    );
    assert_eq!(bench.docs.list_directory(Path::new("relative"), Path::new(""), 4, None).status, DirectoryStatus::Error);
    bench.write("empty/.keep", "");
    fs::remove_file(bench.root.join("empty/.keep")).unwrap();
    let empty = bench.docs.list_directory(&bench.root, Path::new("empty"), 5, None);
    assert_eq!((empty.status, empty.entries.len()), (DirectoryStatus::Ready, 0), "empty is not missing");

    if unsafe { libc::geteuid() } != 0 {
        let locked = bench.root.join("locked");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let denied = bench.docs.list_directory(&bench.root, Path::new("locked"), 6, None);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!((denied.status, denied.entries.len()), (DirectoryStatus::PermissionDenied, 0));
    }
}

#[test]
fn a_watched_folder_reports_new_rows_once_per_client_and_stops_when_unwatched() {
    let bench = Bench::new();
    bench.write("src/a.rs", "");
    let src = bench.root.join("src");
    let (count, on_change) = counter();

    bench.docs.watch_directory(1, &bench.root, Path::new("src"), on_change.clone()).unwrap();
    // The first check always reports: whatever happened between the window's
    // listing and this watch has no event of its own.
    wait_count(&count, 1);
    bench.settle();
    assert!(bench.fake.watches(&src, None), "{:?}", bench.fake.scopes());
    let live = bench.fake.live();

    // The same folder again, also spelled differently: still one watch.
    bench.docs.watch_directory(1, &bench.root, Path::new("src"), on_change.clone()).unwrap();
    bench.docs.watch_directory(1, &bench.root, Path::new("./src/"), on_change.clone()).unwrap();
    bench.settle();
    assert_eq!(bench.fake.live(), live);
    assert_eq!(count.load(Ordering::SeqCst), 1);

    // A burst of events about one new row is one report.
    bench.write("src/b.rs", "");
    for _ in 0..5 {
        bench.fake.fire_entry(&src, "b.rs");
    }
    wait_count(&count, 2);
    bench.settle();
    thread::sleep(QUIET);
    assert_eq!(count.load(Ordering::SeqCst), 2);

    // A file growing inside the folder changes no row.
    bench.write("src/b.rs", "fn main() {}");
    bench.fake.fire_entry(&src, "b.rs");
    bench.settle();
    thread::sleep(QUIET);
    assert_eq!(count.load(Ordering::SeqCst), 2);

    // Another client watching the same folder is a separate interest.
    let (other_count, other) = counter();
    bench.docs.watch_directory(2, &bench.root, Path::new("src"), other).unwrap();
    wait_count(&other_count, 1);
    bench.settle();

    bench.docs.unwatch_directory(1, &bench.root, Path::new("src"));
    fs::remove_file(src.join("a.rs")).unwrap();
    bench.fake.fire_entry(&src, "a.rs");
    wait_count(&other_count, 2);
    bench.settle();
    assert_eq!(count.load(Ordering::SeqCst), 2, "one unwatch ends it, however often it was watched");

    bench.docs.unwatch_directory(2, &bench.root, Path::new("src"));
    assert_eq!(bench.fake.live(), 0);

    let error = bench.docs.watch_directory(1, &bench.root, Path::new("../x"), on_change).unwrap_err();
    assert_eq!(error.reason(), Some(RefusedReason::OutsideRoot));
}

#[test]
fn a_folder_outside_the_root_is_never_observed() {
    let bench = Bench::new();
    symlink(bench.outside(), bench.root.join("escape")).unwrap();
    let (count, on_change) = counter();
    bench.docs.watch_directory(1, &bench.root, Path::new("escape"), on_change).unwrap();
    wait_count(&count, 1);
    bench.settle();
    assert!(!bench.fake.watches(&bench.outside(), None), "{:?}", bench.fake.scopes());
    // The link itself is inside, and is watched: it may be pointed back in.
    assert!(bench.fake.watches(&bench.root, Some("escape")));
}

#[test]
fn without_native_events_a_watched_folder_compares_listings() {
    let bench = Bench::with_policy(DocPolicy { poll: Duration::from_millis(40), ..quiet_policy() });
    bench.fake.set_state(WatchState::Polling { reason: "configured" });
    bench.write("src/a.rs", "");
    let (count, on_change) = counter();
    bench.docs.watch_directory(1, &bench.root, Path::new("src"), on_change).unwrap();
    wait_count(&count, 1);

    // Polling an unchanged folder reports nothing.
    thread::sleep(QUIET);
    assert_eq!(count.load(Ordering::SeqCst), 1);

    bench.write("src/new.rs", "");
    wait_count(&count, 2);
    fs::rename(bench.root.join("src/new.rs"), bench.root.join("src/renamed.rs")).unwrap();
    wait_count(&count, 3);

    // The folder goes away and comes back: both are states of the listing.
    fs::remove_dir_all(bench.root.join("src")).unwrap();
    wait_count(&count, 4);
}

#[test]
fn lost_coverage_makes_a_watched_folder_check_itself() {
    let bench = Bench::with_policy(DocPolicy { poll: Duration::from_millis(40), ..quiet_policy() });
    bench.write("src/a.rs", "");
    let (count, on_change) = counter();
    bench.docs.watch_directory(1, &bench.root, Path::new("src"), on_change).unwrap();
    wait_count(&count, 1);
    bench.settle();

    bench.write("src/missed.rs", "");
    thread::sleep(QUIET);
    assert_eq!(count.load(Ordering::SeqCst), 1, "native and silent: nothing is polled");
    bench.fake.fire(Signal::CoverageLost);
    wait_count(&count, 2);
    bench.write("src/polled.rs", "");
    wait_count(&count, 3);
}
