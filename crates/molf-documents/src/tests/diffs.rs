//! The two sides of a diff against a real repository (V3, G3 "Источники
//! diff", TS6 "viewing"). Every change to the repository is made by a plain
//! `git` from outside, the way a shell or an agent would make it.

use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    time::Duration,
};

use molf_proto::{
    DiffOp, DiffSide, DiffSideBody, DiffSideLabel, DocumentBody, DocumentSource, DocumentState, DocumentStatus,
    RefusedReason, WirePath,
};
use molf_watch::{Signal, WatchState};

use super::support::{Bench, git_in, quiet_policy};
use crate::{DocKey, DocPolicy, file::content_version};

fn sides(state: &DocumentState) -> (&DiffSideBody, &DiffSideBody, &[DiffOp]) {
    match &state.body {
        Some(DocumentBody::Diff { old, new, ops }) => (old, new, ops),
        other => panic!("not a diff: {other:?}"),
    }
}

fn text(side: &DiffSideBody) -> &str {
    &side.text.as_ref().expect("the side has text").text
}

/// A state with a diff body whose sides read `old` and `new` (`None`: absent).
fn wait_pair(bench: &Bench, key: DocKey, old: Option<&str>, new: Option<&str>) -> DocumentState {
    wait_pair_from(bench, key, 0, old, new)
}

/// The same, looking only at states published after the first `from`.
fn wait_pair_from(bench: &Bench, key: DocKey, from: usize, old: Option<&str>, new: Option<&str>) -> DocumentState {
    let matches = |side: &DiffSideBody, want: Option<&str>| match want {
        None => side.absent && side.text.is_none(),
        Some(want) => !side.absent && side.text.as_ref().is_some_and(|text| text.text == want),
    };
    bench.seen.wait_from(key, from, &format!("{old:?} ↔ {new:?}"), |state| match &state.body {
        Some(DocumentBody::Diff { old: o, new: n, .. }) if matches(o, old) && matches(n, new) => Some(state.clone()),
        _ => None,
    })
}

fn repository() -> Bench {
    let bench = Bench::new();
    bench.init_repository();
    bench
}

#[test]
fn staged_is_head_against_index_and_changes_is_index_against_the_file() {
    let bench = repository();
    bench.write("a.txt", "one\n");
    bench.commit_all("first");
    bench.write("a.txt", "one\ntwo\n");
    bench.git(&["add", "a.txt"]);
    bench.write("a.txt", "one\ntwo\nthree\n");

    let staged_key = bench.open(1, bench.diff_source("a.txt", DiffSide::Staged));
    let staged = wait_pair(&bench, staged_key, Some("one\n"), Some("one\ntwo\n"));
    let (old, new, ops) = sides(&staged);
    assert_eq!((old.label, new.label), (DiffSideLabel::Head, DiffSideLabel::Index));
    assert_eq!(old.version, git_in(&bench.root, &["rev-parse", "HEAD:a.txt"]));
    assert_eq!(new.version, git_in(&bench.root, &["rev-parse", ":a.txt"]));
    assert_eq!((old.size, new.size), (4, 8));
    assert_eq!(ops, [DiffOp(0, 0, 1, 0, 1), DiffOp(2, 1, 0, 1, 1)]);
    assert_eq!((staged.status, staged.revision), (DocumentStatus::Ready, 1));

    let changes_key = bench.open(2, bench.diff_source("a.txt", DiffSide::Changes));
    let changes = wait_pair(&bench, changes_key, Some("one\ntwo\n"), Some("one\ntwo\nthree\n"));
    let (old, new, ops) = sides(&changes);
    assert_eq!((old.label, new.label), (DiffSideLabel::Index, DiffSideLabel::Worktree));
    assert_eq!(old.version, git_in(&bench.root, &["rev-parse", ":a.txt"]));
    assert_eq!(new.version, content_version(b"one\ntwo\nthree\n"));
    assert_eq!(ops, [DiffOp(0, 0, 2, 0, 2), DiffOp(2, 2, 0, 2, 1)]);

    // What Stage in each tab is checked against (G4).
    let captured = bench.docs.captured(changes_key, changes.revision).unwrap();
    assert_eq!(captured.worktree_version, content_version(b"one\ntwo\nthree\n"));
    assert_eq!((captured.side, captured.path.as_path()), (Some(DiffSide::Changes), Path::new("a.txt")));
    assert_eq!(captured.old_version, old.version);
    let captured = bench.docs.captured(staged_key, staged.revision).unwrap();
    assert_eq!(captured.worktree_version, "", "a staged diff never read the working file");
    assert_eq!(captured.index_content_version, content_version(b"one\ntwo\n"));
    assert_eq!(captured.new_version, git_in(&bench.root, &["rev-parse", ":a.txt"]));
}

#[test]
fn a_side_that_does_not_exist_is_absent_not_empty() {
    let bench = repository();
    bench.write("kept.txt", "kept\n");
    bench.write("doomed.txt", "doomed\n");
    bench.write("unstaged-delete.txt", "bye\n");
    bench.commit_all("first");

    // Untracked: nothing in the index.
    bench.write("new.txt", "fresh\n");
    let untracked =
        wait_pair(&bench, bench.open(1, bench.diff_source("new.txt", DiffSide::Changes)), None, Some("fresh\n"));
    let (old, _, ops) = sides(&untracked);
    assert_eq!((old.label, old.version.as_str(), old.size), (DiffSideLabel::Index, "", 0));
    assert_eq!(ops, [DiffOp(2, 0, 0, 0, 1)]);

    // Added: nothing in HEAD.
    bench.git(&["add", "new.txt"]);
    wait_pair(&bench, bench.open(2, bench.diff_source("new.txt", DiffSide::Staged)), None, Some("fresh\n"));

    // Deleted in the working tree only, and deleted in the index.
    fs::remove_file(bench.root.join("unstaged-delete.txt")).unwrap();
    let deleted = wait_pair(
        &bench,
        bench.open(3, bench.diff_source("unstaged-delete.txt", DiffSide::Changes)),
        Some("bye\n"),
        None,
    );
    assert_eq!(sides(&deleted).2, [DiffOp(1, 0, 1, 0, 0)]);
    assert_eq!(
        bench.docs.captured(DocKey { client: 1, document: 3 }, deleted.revision).unwrap().worktree_version,
        "absent"
    );
    bench.git(&["rm", "-q", "doomed.txt"]);
    let staged_key = bench.open(4, bench.diff_source("doomed.txt", DiffSide::Staged));
    let staged = wait_pair(&bench, staged_key, Some("doomed\n"), None);
    assert_eq!(bench.docs.captured(staged_key, staged.revision).unwrap().index_content_version, "absent");

    // On neither side there is no file, which is not an empty diff.
    let nowhere =
        bench.wait_status(bench.open(5, bench.diff_source("never.txt", DiffSide::Changes)), DocumentStatus::Missing);
    assert!(nowhere.body.is_none());
}

#[test]
fn an_unborn_branch_has_no_old_side() {
    let bench = repository();
    bench.write("a.txt", "one\n");
    bench.git(&["add", "a.txt"]);
    wait_pair(&bench, bench.open(1, bench.diff_source("a.txt", DiffSide::Staged)), None, Some("one\n"));
}

#[test]
fn a_rename_reads_its_old_side_under_the_old_name() {
    let bench = repository();
    bench.write("old-name.rs", "fn main() {}\n");
    bench.commit_all("first");
    bench.git(&["mv", "old-name.rs", "new-name.rs"]);

    let source = DocumentSource::Diff {
        root: WirePath::from(bench.root.as_path()),
        path: WirePath::from("new-name.rs"),
        orig_path: Some(WirePath::from("old-name.rs")),
        side: DiffSide::Staged,
    };
    let key = bench.open(1, source);
    let state = wait_pair(&bench, key, Some("fn main() {}\n"), Some("fn main() {}\n"));
    let (old, new, ops) = sides(&state);
    assert_eq!(old.version, new.version);
    assert_eq!(ops, [DiffOp(0, 0, 1, 0, 1)]);
    // Both sides are highlighted, in the language of the file.
    assert_eq!(state.language.as_deref(), Some("rust"));
    for side in [old, new] {
        let body = side.text.as_ref().unwrap();
        assert!(body.highlights.iter().any(|range| body.kinds[range.2 as usize].starts_with("keyword")));
    }
    assert_eq!(bench.docs.captured(key, state.revision).unwrap().orig_path, Some(PathBuf::from("old-name.rs")));
    let captured = bench.docs.captured(key, state.revision).unwrap();
    assert_eq!(captured.reviewed, vec![(PathBuf::from("new-name.rs"), content_version(b"fn main() {}\n")), (PathBuf::from("old-name.rs"), "absent".into())]);
    assert_eq!(state.mutation.as_ref().unwrap().paths, vec![WirePath::from("new-name.rs"), WirePath::from("old-name.rs")]);

    // Without the old name the same tab would call it an addition.
    wait_pair(&bench, bench.open(2, bench.diff_source("new-name.rs", DiffSide::Staged)), None, Some("fn main() {}\n"));
}

#[test]
fn a_binary_side_is_named_binary_and_carries_no_text() {
    let bench = repository();
    bench.write("blob.bin", b"\0\x01\x02old");
    bench.write("was-text.txt", "text\n");
    bench.commit_all("first");
    bench.write("blob.bin", b"\0\x01\x02newer");
    bench.write("was-text.txt", b"caf\xe9\n");

    let state =
        bench.wait_status(bench.open(1, bench.diff_source("blob.bin", DiffSide::Changes)), DocumentStatus::Ready);
    let (old, new, ops) = sides(&state);
    assert!(old.binary && new.binary && !old.absent && !new.absent);
    assert!(old.text.is_none() && new.text.is_none() && ops.is_empty());
    assert_eq!((old.size, new.size), (6, 8));
    assert_eq!(new.version, content_version(b"\0\x01\x02newer"));

    // One side is enough: no line of mojibake is compared with a line of text.
    let state =
        bench.wait_status(bench.open(2, bench.diff_source("was-text.txt", DiffSide::Changes)), DocumentStatus::Ready);
    let (old, new, ops) = sides(&state);
    assert_eq!(text(old), "text\n");
    assert!(new.binary && new.text.is_none() && ops.is_empty());
}

#[test]
fn add_commit_and_reset_from_outside_republish_both_sides_as_one_revision() {
    let bench = repository();
    bench.write("a.txt", "one\n");
    bench.commit_all("first");
    let key = bench.open(1, bench.diff_source("a.txt", DiffSide::Staged));
    let clean = wait_pair(&bench, key, Some("one\n"), Some("one\n"));
    bench.settle();

    // The git dir is watched by name, never recursively, and never the
    // object store.
    let git_dir = bench.git_dir();
    for name in ["index", "HEAD", "packed-refs"] {
        assert!(bench.fake.watches(&git_dir, Some(name)), "{name}: {:?}", bench.fake.scopes());
    }
    assert!(bench.fake.watches(&git_dir.join("refs/heads"), Some("main")));
    assert!(bench.fake.scopes().iter().all(|scope| matches!(scope, molf_watch::Scope::Dir { names: Some(_), .. })));
    // A staged diff has no business with the working file.
    assert!(!bench.fake.watches(&bench.root, Some("a.txt")));

    bench.write("a.txt", "two\n");
    bench.git(&["add", "a.txt"]);
    assert_eq!(bench.fake.fire_entry(&git_dir, "index"), 1);
    let added = wait_pair(&bench, key, Some("one\n"), Some("two\n"));
    assert_eq!(added.revision, clean.revision + 1);

    bench.git(&["commit", "-q", "-m", "second"]);
    bench.fake.fire(Signal::Changed);
    let committed = wait_pair(&bench, key, Some("two\n"), Some("two\n"));
    assert_eq!(committed.revision, added.revision + 1);

    let before = bench.seen.of(key).len();
    bench.git(&["reset", "-q", "--hard", "HEAD~1"]);
    bench.fake.fire(Signal::Changed);
    let reset = wait_pair_from(&bench, key, before, Some("one\n"), Some("one\n"));
    // HEAD and the index moved together, and so did the sides: one revision,
    // and no state in between that pairs a new side with an old one.
    assert_eq!(reset.revision, committed.revision + 1);
    bench.settle();
    let pairs: Vec<(String, String)> = bench
        .seen
        .of(key)
        .iter()
        .filter(|state| state.body.is_some())
        .map(|state| (text(sides(state).0).to_string(), text(sides(state).1).to_string()))
        .collect();
    let pair = |old: &str, new: &str| (old.to_string(), new.to_string());
    assert_eq!(pairs, [pair("one\n", "one\n"), pair("one\n", "two\n"), pair("two\n", "two\n"), pair("one\n", "one\n")]);
}

#[test]
fn two_edits_under_the_same_status_line_are_two_revisions() {
    let bench = repository();
    bench.write("a.txt", "one\n");
    bench.commit_all("first");
    bench.write("a.txt", "two\n");
    let key = bench.open(1, bench.diff_source("a.txt", DiffSide::Changes));
    let first = wait_pair(&bench, key, Some("one\n"), Some("two\n"));
    let status = git_in(&bench.root, &["status", "--porcelain=v1"]);

    bench.write("a.txt", "three\n");
    assert_eq!(git_in(&bench.root, &["status", "--porcelain=v1"]), status, "git says the same thing about both edits");
    assert_eq!(bench.fake.fire_entry(&bench.root, "a.txt"), 1);
    let second = wait_pair(&bench, key, Some("one\n"), Some("three\n"));
    assert_eq!(second.revision, first.revision + 1);
    assert_ne!(sides(&second).1.version, sides(&first).1.version);
}

#[test]
fn names_that_look_like_pathspecs_or_are_not_utf8_are_taken_literally() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};

    let bench = repository();
    let mut names: Vec<PathBuf> = [":(top)magic.txt", "*.txt", "with\nnewline.txt", "dir/[a-z].txt", "-dash.txt"]
        .into_iter()
        .map(PathBuf::from)
        .collect();
    // Filesystems that insist on UTF-8 names (APFS) cannot hold this one.
    let odd = PathBuf::from(OsString::from_vec(b"caf\xe9.txt".to_vec()));
    if fs::write(bench.root.join(&odd), "x").is_ok() {
        names.push(odd);
    }
    // A decoy the glob would match if it were read as one.
    bench.write("decoy.txt", "decoy\n");
    bench.write("dir/q.txt", "decoy\n");
    for name in &names {
        let path = bench.root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "committed\n").unwrap();
    }
    bench.commit_all("odd names");
    for name in &names {
        fs::write(bench.root.join(name), "staged\n").unwrap();
    }
    bench.git(&["add", "-A"]);
    for name in &names {
        fs::write(bench.root.join(name), "working\n").unwrap();
    }

    for (index, name) in names.iter().enumerate() {
        let source = |side| DocumentSource::Diff {
            root: WirePath::from(bench.root.as_path()),
            path: WirePath::new(name.clone()),
            orig_path: None,
            side,
        };
        wait_pair(
            &bench,
            bench.open(index as u64 * 2, source(DiffSide::Staged)),
            Some("committed\n"),
            Some("staged\n"),
        );
        wait_pair(
            &bench,
            bench.open(index as u64 * 2 + 1, source(DiffSide::Changes)),
            Some("staged\n"),
            Some("working\n"),
        );
    }
}

#[test]
fn a_folder_that_is_not_a_repository_says_so_and_recovers_after_git_init() {
    let bench = Bench::new();
    bench.write("a.txt", "one\n");
    let key = bench.open(1, bench.diff_source("a.txt", DiffSide::Changes));
    let failed = bench.wait_status(key, DocumentStatus::Error);
    assert_eq!(failed.error.unwrap().message.as_deref(), Some("not_a_repository"));
    bench.settle();

    bench.init_repository();
    assert_eq!(bench.fake.fire_entry(&bench.root, ".git"), 1);
    wait_pair(&bench, key, None, Some("one\n"));
}

#[test]
fn a_linked_worktree_watches_its_own_index_and_the_shared_refs() {
    let bench = repository();
    bench.write("a.txt", "one\n");
    bench.commit_all("first");
    let linked = bench.outside().join("linked");
    bench.git(&["worktree", "add", "-q", "-b", "feature", linked.to_str().unwrap()]);
    fs::write(linked.join("a.txt"), "two\n").unwrap();
    git_in(&linked, &["add", "a.txt"]);

    let source = DocumentSource::Diff {
        root: WirePath::from(linked.as_path()),
        path: WirePath::from("a.txt"),
        orig_path: None,
        side: DiffSide::Staged,
    };
    wait_pair(&bench, bench.open(1, source), Some("one\n"), Some("two\n"));
    bench.settle();
    let own = bench.git_dir().join("worktrees/linked");
    assert!(bench.fake.watches(&own, Some("index")), "{:?}", bench.fake.scopes());
    assert!(bench.fake.watches(&own, Some("HEAD")));
    assert!(bench.fake.watches(&bench.git_dir().join("refs/heads"), Some("feature")));
    assert!(bench.fake.watches(&bench.git_dir(), Some("packed-refs")));
    assert!(!bench.fake.watches(&bench.git_dir(), Some("index")), "the main worktree's index is not this diff's");
}

#[test]
fn the_working_side_is_read_the_way_git_reads_it() {
    let bench = repository();
    bench.write("target.txt", "target\n");
    symlink("target.txt", bench.root.join("link")).unwrap();
    bench.commit_all("first");
    fs::remove_file(bench.root.join("link")).unwrap();
    symlink("elsewhere.txt", bench.root.join("link")).unwrap();

    // A link is its text and is never followed — not even out of the root.
    wait_pair(
        &bench,
        bench.open(1, bench.diff_source("link", DiffSide::Changes)),
        Some("target.txt"),
        Some("elsewhere.txt"),
    );

    // A linked *directory* on the way out of the root is a boundary.
    fs::write(bench.outside().join("secret.txt"), "secret\n").unwrap();
    symlink(bench.outside(), bench.root.join("up")).unwrap();
    let refused =
        bench.wait_status(bench.open(2, bench.diff_source("up/secret.txt", DiffSide::Changes)), DocumentStatus::Error);
    assert_eq!(refused.error.unwrap().reason(), Some(RefusedReason::OutsideRoot));
    assert!(refused.body.is_none());

    let key = DocKey { client: 1, document: 3 };
    let climbing = bench.diff_source("../secret.txt", DiffSide::Changes);
    assert_eq!(bench.docs.open(key, climbing, None).unwrap_err().reason(), Some(RefusedReason::OutsideRoot));
    let orig = DocumentSource::Diff {
        root: WirePath::from(bench.root.as_path()),
        path: WirePath::from("target.txt"),
        orig_path: Some(WirePath::from("/etc/passwd")),
        side: DiffSide::Staged,
    };
    assert_eq!(bench.docs.open(key, orig, None).unwrap_err().reason(), Some(RefusedReason::OutsideRoot));
}

#[test]
fn without_native_events_a_diff_polls_its_git_base() {
    let bench = Bench::with_policy(DocPolicy { poll: Duration::from_millis(40), ..quiet_policy() });
    bench.fake.set_state(WatchState::Polling { reason: "configured" });
    bench.init_repository();
    bench.write("a.txt", "one\n");
    bench.commit_all("first");
    let key = bench.open(1, bench.diff_source("a.txt", DiffSide::Staged));
    wait_pair(&bench, key, Some("one\n"), Some("one\n"));

    bench.write("a.txt", "two\n");
    bench.git(&["add", "a.txt"]);
    wait_pair(&bench, key, Some("one\n"), Some("two\n"));
    bench.git(&["commit", "-q", "-m", "second"]);
    wait_pair(&bench, key, Some("two\n"), Some("two\n"));
}

#[test]
fn staged_review_hashes_raw_bytes_before_decoding() {
    let bench = repository();
    let encoded = b"\xff\xfea\0\n\0";
    let binary = b"\0\x01\x02binary";
    bench.write("encoded.txt", encoded);
    bench.write("binary.bin", binary);
    bench.git(&["add", "."]);
    for (id, path, bytes) in [(1, "encoded.txt", encoded.as_slice()), (2, "binary.bin", binary.as_slice())] {
        let key = bench.open(id, bench.diff_source(path, DiffSide::Staged));
        let ready = bench.wait_status(key, DocumentStatus::Ready);
        assert_eq!(bench.docs.captured(key, ready.revision).unwrap().index_content_version, content_version(bytes));
    }
}

#[test]
fn a_copy_diff_does_not_include_its_source_in_the_mutation() {
    let bench = repository();
    bench.write("source.txt", "unchanged source\n");
    bench.commit_all("initial");
    bench.write("copy.txt", "unchanged source\n");
    bench.git(&["add", "copy.txt"]);
    let key = bench.open(1, DocumentSource::Diff {
        root: WirePath::new(&bench.root), path: WirePath::from("copy.txt"),
        orig_path: Some(WirePath::from("source.txt")), side: DiffSide::Staged,
    });
    let state = wait_pair(&bench, key, Some("unchanged source\n"), Some("unchanged source\n"));
    assert_eq!(state.mutation.unwrap().paths, vec![WirePath::from("copy.txt")]);
}
