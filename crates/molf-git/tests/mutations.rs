//! Stage, Unstage, Commit (G4, TS6 "Git").

mod common;

use std::{
    ffi::OsString,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    time::Duration,
};

use common::*;
use molf_git::{Expected, content_hash};
use molf_proto::{CallError, ErrorCode, Freshness, GitChange, GitOperationKind, GitOutcome, RefusedReason};

fn failure(outcome: GitOutcome) -> CallError {
    match outcome {
        GitOutcome::Failed { error } => error,
        other => panic!("expected a failure, got {other:?}"),
    }
}

fn succeeded(outcome: GitOutcome) {
    assert!(matches!(outcome, GitOutcome::Succeeded { .. }), "{outcome:?}");
}

#[test]
fn a_name_is_a_name_whatever_is_in_it() {
    let repo = Repo::new();
    let odd = OsString::from_vec(b"caf\xe9-\xff.txt".to_vec());
    let special: Vec<OsString> = vec![
        ":(glob)*.txt".into(),
        "-dash.txt".into(),
        "--".into(),
        "line\nbreak.txt".into(),
        "юникод ☃.txt".into(),
        "*.txt".into(),
        odd,
    ];
    for name in &special {
        repo.write(name, "special\n");
    }
    // The files a pattern would catch and a name must not.
    for decoy in ["a.txt", "b.txt", "sub/c.txt"] {
        repo.write(decoy, "decoy\n");
    }
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let mut status = bench.settled(&repo.root);
    assert_eq!(status.entries.len(), special.len() + 3);

    // One at a time, by the very path status reported: what went out comes
    // back and means the same file.
    let mut staged: Vec<Vec<u8>> = Vec::new();
    for (n, name) in special.iter().enumerate() {
        let reported = status
            .entries
            .iter()
            .find(|entry| entry.path.as_path().as_os_str() == name.as_os_str())
            .unwrap_or_else(|| panic!("{name:?} is not in the status"))
            .path
            .clone();
        succeeded(bench.stage_listed(&format!("stage-{n}"), &status, &[reported.as_path()]));
        staged.push(name.as_bytes().to_vec());
        let mut expected = staged.clone();
        expected.sort();
        assert_eq!(repo.staged_names(), expected, "after staging {name:?}");
        status = bench.status(&repo.root, "the staged entry", |status| {
            status.freshness == Freshness::Fresh
                && status.entries.iter().any(|e| e.path.as_path().as_os_str() == name.as_os_str() && e.is_staged())
        });
    }

    // And back, on a branch that has commits: only the named one leaves.
    succeeded(bench.unstage_listed("unstage-glob", &status, &[Path::new(":(glob)*.txt")]));
    assert!(!repo.staged_names().contains(&b":(glob)*.txt".to_vec()));
    assert_eq!(repo.staged_names().len(), special.len() - 1);
    let status = bench.status(&repo.root, "the unstaged entry", |status| {
        status.freshness == Freshness::Fresh && !entry(status, ":(glob)*.txt").is_staged()
    });
    succeeded(bench.unstage_listed("unstage-star", &status, &[Path::new("*.txt")]));
    assert_eq!(repo.staged_names().len(), special.len() - 2, "`*.txt` is a file name here, not every text file");
}

#[test]
fn staging_and_unstaging_on_an_unborn_branch() {
    let repo = Repo::unborn();
    repo.write("first.txt", "1\n");
    repo.write("second.txt", "2\n");
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let status = bench.settled(&repo.root);
    succeeded(bench.stage_listed("s", &status, &[Path::new("first.txt"), Path::new("second.txt")]));
    assert_eq!(repo.staged_names().len(), 2);

    let status = bench.status(&repo.root, "both staged", |s| {
        s.freshness == Freshness::Fresh && s.entries.iter().all(|e| e.is_staged())
    });
    succeeded(bench.unstage_listed("u", &status, &[Path::new("first.txt")]));
    assert_eq!(repo.staged_names(), vec![b"second.txt".to_vec()]);
    assert_eq!(std::fs::read_to_string(repo.path("first.txt")).unwrap(), "1\n", "the working file is not touched");

    let status = bench
        .status(&repo.root, "one staged", |s| s.freshness == Freshness::Fresh && !entry(s, "first.txt").is_staged());
    let outcome = bench.commit("c", &status, "the first commit");
    let GitOutcome::Succeeded { commit: Some(commit) } = outcome else { panic!("{outcome:?}") };
    assert_eq!(commit, repo.head());
    assert_eq!(repo.out(&["show", "--name-only", "--format=", "HEAD"]), "second.txt");
}

#[test]
fn a_list_that_moved_on_refuses_the_press() {
    let repo = Repo::new();
    repo.write("base.txt", "one\n");
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let seen = bench.settled(&repo.root);

    repo.write("another.txt", "x");
    bench.status(&repo.root, "the newer list", |status| status.revision > seen.revision);
    let error = bench.service.stage(listed("late", &seen, &[Path::new("base.txt")])).unwrap_err();
    assert_eq!(error.code, ErrorCode::Stale);
    assert_eq!(error.details.as_ref().unwrap().expected.as_deref(), Some(seen.revision.to_string().as_str()));
    assert!(repo.staged_names().is_empty());
    assert_eq!(bench.service.outcome("late"), None, "a refused press is not an operation");

    // Nobody watching means there is no list to have pressed in.
    let unwatched = Repo::new();
    unwatched.write("base.txt", "one\n");
    let mut request = listed("blind", &seen, &[Path::new("base.txt")]);
    request.root = unwatched.root.clone();
    assert_eq!(bench.service.stage(request).unwrap_err().code, ErrorCode::Stale);
}

#[test]
fn reviewed_content_that_changed_is_stale_and_nothing_is_staged() {
    let repo = Repo::new();
    repo.write("base.txt", "reviewed\n");
    let bench = Bench::new();
    // From a diff tab the panel may be hidden: no watcher is needed.
    let status = {
        let id = bench.service.watch(&repo.root);
        let status = bench.settled(&repo.root);
        bench.service.unwatch(id);
        status
    };
    let reviewed_hash = content_hash(b"reviewed\n");

    repo.write("base.txt", "an agent was here\n");
    bench.service.stage(reviewed("changed", &status, "base.txt", reviewed_hash.clone())).expect("accepted");
    assert_eq!(failure(bench.finished("changed")).code, ErrorCode::Stale);
    assert!(repo.staged_names().is_empty());
    assert_eq!(std::fs::read_to_string(repo.path("base.txt")).unwrap(), "an agent was here\n");

    // Reviewed as present, now deleted — and the other way round.
    std::fs::remove_file(repo.path("base.txt")).unwrap();
    bench.service.stage(reviewed("deleted", &status, "base.txt", reviewed_hash.clone())).expect("accepted");
    assert_eq!(failure(bench.finished("deleted")).code, ErrorCode::Stale);
    repo.write("base.txt", "back\n");
    bench.service.stage(reviewed("undeleted", &status, "base.txt", "absent".into())).expect("accepted");
    assert_eq!(failure(bench.finished("undeleted")).code, ErrorCode::Stale);
    assert!(repo.staged_names().is_empty());

    // What was reviewed is what is there: it goes in.
    repo.write("base.txt", "reviewed\n");
    bench.service.stage(reviewed("same", &status, "base.txt", reviewed_hash)).expect("accepted");
    succeeded(bench.finished("same"));
    assert_eq!(repo.staged("base.txt").unwrap().1, b"reviewed\n");

    // A reviewed deletion.
    std::fs::remove_file(repo.path("base.txt")).unwrap();
    bench.service.stage(reviewed("gone", &status, "base.txt", "absent".into())).expect("accepted");
    succeeded(bench.finished("gone"));
    assert_eq!(repo.staged("base.txt"), None);
}

#[test]
fn a_write_right_after_the_capture_stays_unstaged() {
    let repo = Repo::new();
    // The clean filter runs inside `hash-object`, after our one read of the
    // file has been handed over. It passes the content through and then does
    // what an agent would: writes the file again. `git add` in this position
    // is between its own check and its own read.
    repo.write(".gitattributes", "watched.txt filter=late\n");
    // Once: status runs the same filter to compare, and must not write again.
    repo.git(&[
        "config",
        "filter.late.clean",
        "sh -c 'cat; [ -e .git/late-ran ] || { : > .git/late-ran; printf \"written later\\n\" > watched.txt; }'",
    ]);
    repo.write("watched.txt", "captured\n");
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let status = bench.settled(&repo.root);

    let mut request = reviewed("race", &status, "watched.txt", content_hash(b"captured\n"));
    request.paths.push(PathBuf::from(".gitattributes"));
    if let Expected::Content(pairs) = &mut request.expected {
        pairs.push((PathBuf::from(".gitattributes"), content_hash(b"watched.txt filter=late\n")));
    }
    bench.service.stage(request).expect("accepted");
    succeeded(bench.finished("race"));

    assert_eq!(repo.staged("watched.txt").unwrap().1, b"captured\n", "the index holds what was captured");
    assert_eq!(
        std::fs::read_to_string(repo.path("watched.txt")).unwrap(),
        "written later\n",
        "the later write is not lost"
    );
    let status = bench.status(&repo.root, "both sections", |status| {
        status.freshness == Freshness::Fresh
            && has_entry(status, "watched.txt")
            && entry(status, "watched.txt").is_changed()
    });
    let watched = entry(&status, "watched.txt");
    assert_eq!((watched.index, watched.worktree), (GitChange::Added, GitChange::Modified), "and it shows as unstaged");
}

#[test]
fn git_converts_what_it_would_convert_on_add() {
    let repo = Repo::new();
    repo.write(".gitattributes", "*.txt text\n*.bin -text\n");
    repo.write("dos.txt", "one\r\ntwo\r\n");
    repo.write("raw.bin", b"\x00\r\n\xff");
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let status = bench.settled(&repo.root);
    succeeded(bench.stage_listed("crlf", &status, &[Path::new("dos.txt"), Path::new("raw.bin")]));
    assert_eq!(repo.staged("dos.txt").unwrap().1, b"one\ntwo\n", "line endings are normalised by git, as `add` would");
    assert_eq!(repo.staged("raw.bin").unwrap().1, b"\x00\r\n\xff", "and binary content is left alone");
}

#[test]
fn modes_links_deletions_renames_and_a_file_staged_in_part() {
    use std::os::unix::fs::PermissionsExt;
    let repo = Repo::new();
    repo.write("tool.sh", "#!/bin/sh\n");
    repo.write("moved-from.txt", "the same content under two names\n");
    repo.write("doomed.txt", "x\n");
    repo.git(&["add", "--", "tool.sh", "moved-from.txt", "doomed.txt"]);
    repo.git(&["commit", "-q", "-m", "fixtures"]);

    std::fs::set_permissions(repo.path("tool.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink("base.txt", repo.path("link")).unwrap();
    std::fs::remove_file(repo.path("doomed.txt")).unwrap();
    std::fs::rename(repo.path("moved-from.txt"), repo.path("moved-to.txt")).unwrap();
    repo.write("base.txt", "first version\n");

    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let status = bench.settled(&repo.root);
    assert_eq!(entry(&status, "doomed.txt").worktree, GitChange::Deleted);
    let names = ["tool.sh", "link", "doomed.txt", "moved-from.txt", "moved-to.txt", "base.txt"];
    let paths: Vec<&Path> = names.iter().map(Path::new).collect();
    succeeded(bench.stage_listed("all", &status, &paths));

    assert_eq!(repo.staged("tool.sh").unwrap().0, "100755", "only the mode changed, and it is staged");
    assert_eq!(repo.staged("link").unwrap(), ("120000".to_string(), b"base.txt".to_vec()), "a link is its text");
    assert_eq!(repo.staged("doomed.txt"), None);
    assert_eq!(repo.staged("moved-from.txt"), None);
    let status = bench
        .status(&repo.root, "the staged rename", |s| s.freshness == Freshness::Fresh && has_entry(s, "moved-to.txt"));
    let moved = entry(&status, "moved-to.txt");
    assert_eq!(moved.index, GitChange::Renamed, "both names staged together are a rename again");
    assert_eq!(moved.orig_path.as_ref().map(|p| p.display()), Some("moved-from.txt".into()));

    // Staged in part: the index has the first version, the file has moved on.
    repo.write("base.txt", "second version\n");
    let status =
        bench.status(&repo.root, "MM", |s| s.freshness == Freshness::Fresh && entry(s, "base.txt").is_changed());
    let base = entry(&status, "base.txt");
    assert!(base.is_staged() && base.is_changed(), "one file, both sections");
    assert_eq!(repo.staged("base.txt").unwrap().1, b"first version\n");
    succeeded(bench.stage_listed("again", &status, &[Path::new("base.txt")]));
    assert_eq!(repo.staged("base.txt").unwrap().1, b"second version\n");

    // Unstage of the rename, both names: HEAD's entries are back.
    let status = bench
        .status(&repo.root, "fully staged", |s| s.freshness == Freshness::Fresh && !entry(s, "base.txt").is_changed());
    succeeded(bench.unstage_listed(
        "unrename",
        &status,
        &[Path::new("moved-to.txt"), Path::new("moved-from.txt"), Path::new("tool.sh")],
    ));
    assert_eq!(repo.staged("moved-to.txt"), None);
    assert!(repo.staged("moved-from.txt").is_some());
    assert_eq!(repo.staged("tool.sh").unwrap().0, "100644");
    assert!(repo.path("moved-to.txt").exists() && !repo.path("moved-from.txt").exists(), "the worktree is not touched");
}

#[test]
fn what_cannot_be_staged_safely_is_refused_out_loud() {
    let repo = Repo::new();
    let nested = repo.path("nested");
    std::fs::create_dir_all(&nested).unwrap();
    init(&nested);
    std::fs::write(nested.join("inner.txt"), "x").unwrap();
    git(&nested, &["add", "."]);
    git(&nested, &["commit", "-q", "-m", "inner"]);
    let outside = repo.temp.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), "x").unwrap();
    std::os::unix::fs::symlink(&outside, repo.path("way-out")).unwrap();

    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let status = bench.settled(&repo.root);

    assert_eq!(failure(bench.stage_listed("nested", &status, &[Path::new("nested")])).code, ErrorCode::Unsupported);
    assert_eq!(
        failure(bench.stage_listed("beyond", &status, &[Path::new("way-out/secret.txt")])).code,
        ErrorCode::Unsupported
    );
    for (id, path) in [("dotdot", "../outside/secret.txt"), ("gitdir", ".git/config"), ("abs", "/etc/hostname")] {
        let error = failure(bench.stage_listed(id, &status, &[Path::new(path)]));
        assert_eq!((error.code, error.reason()), (ErrorCode::Refused, Some(RefusedReason::OutsideRoot)), "{path}");
    }
    assert_eq!(repo.staged_names(), Vec::<Vec<u8>>::new());
    // Gone from the worktree and never in the index: the list was out of date.
    assert_eq!(failure(bench.stage_listed("ghost", &status, &[Path::new("never-existed.txt")])).code, ErrorCode::Stale);
}

#[test]
fn a_merge_under_way_blocks_our_mutations() {
    let repo = Repo::new();
    repo.git(&["checkout", "-q", "-b", "side"]);
    repo.write("base.txt", "side\n");
    repo.git(&["commit", "-q", "-am", "side"]);
    repo.git(&["checkout", "-q", "main"]);
    repo.write("base.txt", "main\n");
    repo.git(&["commit", "-q", "-am", "main"]);
    assert!(!repo.git_ok(&["merge", "-q", "side"]));

    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let status = bench.settled(&repo.root);
    let error = failure(bench.stage_listed("s", &status, &[Path::new("base.txt")]));
    assert_eq!((error.code, error.reason()), (ErrorCode::Refused, Some(RefusedReason::Conflicted)));
    let error = failure(bench.commit("c", &status, "conclude somebody's merge"));
    assert_eq!(error.reason(), Some(RefusedReason::Conflicted));
    assert!(repo.path(".git/MERGE_HEAD").exists());
}

#[test]
fn a_long_list_does_not_ride_on_the_command_line() {
    let repo = Repo::new();
    // Past 2 MiB of path bytes — more than a process may be given as
    // arguments — out of few files, because every staged file is a
    // `hash-object` process and the list's length in files is not the point.
    let folder = "d".repeat(250);
    let deep: PathBuf = std::iter::repeat_n(folder.as_str(), 14).collect();
    let count = 640;
    assert!(count * deep.as_os_str().len() > 2 * 1024 * 1024);
    for n in 0..count {
        repo.write(deep.join(format!("{n:03}.txt")), "x");
    }
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let status = bench.settled(&repo.root);
    assert_eq!(status.entries.len(), count);
    let paths: Vec<&Path> = status.entries.iter().map(|entry| entry.path.as_path()).collect();
    let started = std::time::Instant::now();
    succeeded(bench.stage_listed("many", &status, &paths));
    println!("staged {count} files in {:?}", started.elapsed());
    assert_eq!(repo.staged_names().len(), count);

    let status = bench.status(&repo.root, "all staged", |s| {
        s.freshness == Freshness::Fresh && s.entries.iter().all(|e| e.is_staged())
    });
    let paths: Vec<&Path> = status.entries.iter().map(|entry| entry.path.as_path()).collect();
    succeeded(bench.unstage_listed("none", &status, &paths));
    assert!(repo.staged_names().is_empty());
}

#[test]
fn a_commit_is_the_index_as_it_is_and_reports_the_commit_that_exists() {
    let repo = Repo::new();
    repo.write("staged.txt", "in\n");
    repo.write("unstaged.txt", "out\n");
    repo.git(&["add", "--", "staged.txt"]);
    // A hook that changes the outcome: the message is not what was typed.
    repo.hook("commit-msg", "echo 'rewritten by the hook' > \"$1\"");
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let status = bench.settled(&repo.root);

    let outcome = bench.commit("c", &status, "typed by the person");
    let GitOutcome::Succeeded { commit: Some(commit) } = outcome else { panic!("{outcome:?}") };
    assert_eq!(commit, repo.head());
    assert_eq!(repo.out(&["log", "-1", "--format=%s"]), "rewritten by the hook", "hooks are not bypassed");
    assert_eq!(repo.out(&["show", "--name-only", "--format=", "HEAD"]), "staged.txt", "nothing was staged on the way");

    let operations = bench.heard.operations("c");
    assert_eq!(
        operations.first().map(|o| (o.kind, o.outcome.clone())),
        Some((GitOperationKind::Commit, GitOutcome::Running))
    );
    assert_eq!(operations.len(), 2, "accepted, then finished: {operations:?}");
    let after = bench.status(&repo.root, "the status after", |s| {
        s.head.as_deref() == Some(commit.as_str()) && s.freshness == Freshness::Fresh
    });
    assert!(has_entry(&after, "unstaged.txt") && !has_entry(&after, "staged.txt"));
    assert!(!bench.service.has_work());
}

#[test]
fn a_failing_hook_is_a_failure_with_its_words_and_is_not_tried_again() {
    let repo = Repo::new();
    repo.write("staged.txt", "in\n");
    repo.git(&["add", "--", "staged.txt"]);
    repo.hook(
        "pre-commit",
        "echo run >> \"$(git rev-parse --git-dir)/hook-runs\"\necho 'lint: trailing whitespace' >&2\nexit 1",
    );
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let status = bench.settled(&repo.root);
    let head = repo.head();

    let error = failure(bench.commit("hooked", &status, "will not pass"));
    assert_eq!(error.code, ErrorCode::Failed);
    assert!(error.message.as_deref().unwrap_or_default().contains("lint: trailing whitespace"), "{error:?}");
    assert_eq!(repo.head(), head);
    assert_eq!(repo.staged_names(), vec![b"staged.txt".to_vec()], "the index is as it was");

    // The same press again (a client that lost the reply) starts nothing.
    bench.service.commit(commit_request("hooked", &status, "will not pass")).expect("known");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(std::fs::read_to_string(repo.path(".git/hook-runs")).unwrap().lines().count(), 1);
    assert_eq!(bench.heard.operations("hooked").len(), 3, "and what is known about it is said again");
}

#[test]
fn a_commit_against_a_head_or_an_index_that_moved_is_stale() {
    let repo = Repo::new();
    repo.write("staged.txt", "in\n");
    repo.git(&["add", "--", "staged.txt"]);
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let seen = bench.settled(&repo.root);

    // Somebody staged more after the person looked.
    repo.write("sneaked.txt", "in too\n");
    repo.git(&["add", "--", "sneaked.txt"]);
    let error = failure(bench.commit("index-moved", &seen, "what I saw"));
    assert_eq!(error.code, ErrorCode::Stale);
    assert_eq!(error.details.as_ref().unwrap().expected.as_deref(), Some(seen.index_version.as_str()));

    // Somebody committed.
    repo.git(&["commit", "-q", "-m", "theirs"]);
    repo.write("mine.txt", "x\n");
    repo.git(&["add", "--", "mine.txt"]);
    let mut request = commit_request("head-moved", &bench.settled(&repo.root), "mine");
    request.expected_head = seen.head.clone();
    bench.service.commit(request).expect("accepted");
    let error = failure(bench.finished("head-moved"));
    assert_eq!(error.code, ErrorCode::Stale);
    assert_eq!(error.details.as_ref().unwrap().actual.as_deref(), Some(repo.head().as_str()));
    assert_eq!(repo.out(&["log", "-1", "--format=%s"]), "theirs");
}

#[test]
fn nothing_to_commit_is_said_before_git_is_asked() {
    let repo = Repo::new();
    repo.write("unstaged.txt", "x\n");
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let status = bench.settled(&repo.root);

    let error = bench.service.commit(commit_request("empty-message", &status, "  \n")).unwrap_err();
    assert_eq!(error.reason(), Some(RefusedReason::NothingToCommit));
    let error = failure(bench.commit("empty-index", &status, "a message"));
    assert_eq!((error.code, error.reason()), (ErrorCode::Refused, Some(RefusedReason::NothingToCommit)));
    assert_eq!(repo.out(&["log", "--format=%s"]), "base");
}

#[test]
fn one_mutation_per_worktree_and_one_run_per_operation() {
    let repo = Repo::new();
    let other = Repo::new();
    repo.write("staged.txt", "in\n");
    repo.git(&["add", "--", "staged.txt"]);
    other.write("base.txt", "changed\n");
    repo.hook("pre-commit", "echo run >> \"$(git rev-parse --git-dir)/hook-runs\"\nsleep 2");
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    bench.service.watch(&other.root);
    let status = bench.settled(&repo.root);
    let other_status = bench.settled(&other.root);

    bench.service.commit(commit_request("slow", &status, "slow hook")).expect("accepted");
    assert!(bench.service.has_work(), "accepted is not finished");
    assert_eq!(bench.service.outcome("slow").unwrap().outcome, GitOutcome::Running);

    // The same worktree is busy — with ours. Another worktree is not.
    let error = bench.service.stage(listed("second", &status, &[Path::new("staged.txt")])).unwrap_err();
    assert_eq!((error.code, error.reason()), (ErrorCode::Refused, Some(RefusedReason::Busy)));
    succeeded(bench.stage_listed("elsewhere", &other_status, &[Path::new("base.txt")]));
    assert_eq!(bench.service.outcome("slow").unwrap().outcome, GitOutcome::Running, "and nobody waited for the hook");

    // A second click with the same id does not become a second commit.
    bench.service.commit(commit_request("slow", &status, "slow hook")).expect("already known");
    succeeded(bench.finished("slow"));
    assert_eq!(std::fs::read_to_string(repo.path(".git/hook-runs")).unwrap().lines().count(), 1);
    assert_eq!(repo.out(&["rev-list", "--count", "HEAD"]), "2");
    assert!(!bench.service.has_work());

    // The window may have gone away meanwhile: the record outlives the watch.
    assert!(bench.service.outcome("slow").is_some());
    assert_eq!(bench.service.outcome("never-heard-of"), None);
}

#[test]
fn unstage_checks_the_staged_side_it_was_pressed_against() {
    let repo = Repo::new();
    repo.write("base.txt", "staged version\n");
    repo.git(&["add", "--", "base.txt"]);
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let status = bench.settled(&repo.root);

    // The index moved after the Staged diff was opened.
    repo.write("base.txt", "a newer staged version\n");
    repo.git(&["add", "--", "base.txt"]);
    bench.service.unstage(reviewed("late", &status, "base.txt", content_hash(b"staged version\n"))).expect("accepted");
    assert_eq!(failure(bench.finished("late")).code, ErrorCode::Stale);
    assert_eq!(repo.staged("base.txt").unwrap().1, b"a newer staged version\n");

    bench
        .service
        .unstage(reviewed("now", &status, "base.txt", content_hash(b"a newer staged version\n")))
        .expect("accepted");
    succeeded(bench.finished("now"));
    assert_eq!(repo.staged("base.txt").unwrap().1, b"base\n", "HEAD's version is back in the index");
    assert_eq!(std::fs::read_to_string(repo.path("base.txt")).unwrap(), "a newer staged version\n");
}

#[test]
fn a_hook_that_leaves_something_running_does_not_hold_the_worktree() {
    let repo = Repo::new();
    repo.write("staged.txt", "in\n");
    repo.git(&["add", "--", "staged.txt"]);
    // The background process inherits the hook's stdout and stderr — ours —
    // and keeps them open long after git has exited.
    repo.hook("post-commit", "sleep 60 &");
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let status = bench.settled(&repo.root);

    let started = std::time::Instant::now();
    succeeded(bench.commit("c", &status, "with a lingering child"));
    assert!(started.elapsed() < Duration::from_secs(10), "waited {:?} for somebody else's process", started.elapsed());
    assert!(!bench.service.has_work());
}

#[test]
fn an_external_add_cannot_replace_the_index_during_capture() {
    let repo = Repo::new();
    repo.write(".gitattributes", "captured.txt filter=competing\n");
    repo.write("captured.txt", "reviewed\n");
    repo.write("other.txt", "external\n");
    repo.git(&[
        "config", "filter.competing.clean",
        r#"sh -c 'if [ -n "$GIT_INDEX_FILE" ]; then if env -u GIT_INDEX_FILE git add other.txt 2>.git/competing-error; then echo admitted >.git/competing-result; else echo blocked >.git/competing-result; fi; fi; cat'"#,
    ]);
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let status = bench.settled(&repo.root);
    bench.service.stage(reviewed("locked-capture", &status, "captured.txt", content_hash(b"reviewed\n"))).unwrap();
    succeeded(bench.finished("locked-capture"));
    assert_eq!(std::fs::read_to_string(repo.path(".git/competing-result")).unwrap(), "blocked\n");
    let diagnostic = std::fs::read_to_string(repo.path(".git/competing-error")).unwrap();
    assert!(diagnostic.contains("index.lock"), "{diagnostic}");
    assert!(repo.staged("other.txt").is_none());
    assert_eq!(repo.staged("captured.txt").unwrap().1, b"reviewed\n");
    assert!(!repo.path(".git/index.lock").exists());
    assert!(!repo.path(".git/index.lock.lock").exists());
}

#[test]
fn stage_and_unstage_leave_somebody_elses_lock_untouched() {
    let repo = Repo::new();
    repo.write("base.txt", "candidate\n");
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let status = bench.settled(&repo.root);
    repo.write(".git/index.lock", "another process owns this\n");
    for (id, unstage) in [("locked-stage", false), ("locked-unstage", true)] {
        let request = reviewed(id, &status, "base.txt", content_hash(b"candidate\n"));
        if unstage {
            bench.service.unstage(request).unwrap();
        } else {
            bench.service.stage(request).unwrap();
        }
        let error = failure(bench.finished(id));
        assert_eq!(error.reason(), Some(RefusedReason::Busy));
        assert_eq!(std::fs::read_to_string(repo.path(".git/index.lock")).unwrap(), "another process owns this\n");
    }
}

#[test]
fn commit_excludes_external_add_but_preserves_hook_index_changes() {
    let repo = Repo::new();
    repo.write("selected.txt", "selected\n");
    repo.write("external.txt", "external\n");
    repo.write("hook.txt", "hook\n");
    repo.git(&["add", "selected.txt"]);
    repo.hook("pre-commit", "if env -u GIT_INDEX_FILE git add external.txt 2>.git/external-error; then exit 9; fi\ngit add hook.txt");
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let status = bench.settled(&repo.root);
    succeeded(bench.commit("isolated", &status, "with hook"));
    assert!(std::fs::read_to_string(repo.path(".git/external-error")).unwrap().contains("index.lock"));
    assert_eq!(repo.out(&["show", "HEAD:hook.txt"]), "hook");
    assert!(!try_git(&repo.root, &["show", "HEAD:external.txt"]).status.success());
    assert!(repo.staged_names().is_empty());
    assert!(!repo.path(".git/index.lock").exists());
}

#[test]
fn a_rejected_hook_keeps_its_staged_edits() {
    let repo = Repo::new();
    repo.write("selected.txt", "selected\n");
    repo.write("hook.txt", "hook\n");
    repo.git(&["add", "selected.txt"]);
    let before = repo.head();
    repo.hook("pre-commit", "git add hook.txt\necho 'review the formatter changes' >&2\nexit 1");
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let status = bench.settled(&repo.root);
    let error = failure(bench.commit("refused-with-edits", &status, "not yet"));
    assert!(format!("{error:?}").contains("review the formatter changes"));
    assert_eq!(repo.head(), before);
    assert_eq!(repo.staged("hook.txt").unwrap().1, b"hook\n");
    assert!(!repo.path(".git/index.lock").exists());
}

#[test]
fn an_external_ref_update_during_commit_is_not_overwritten_or_retried() {
    let repo = Repo::new();
    repo.write("selected.txt", "selected\n");
    repo.git(&["add", "selected.txt"]);
    let external = repo.out(&["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "external"]);
    repo.hook("pre-commit", &format!("echo run >>.git/ref-hook-runs\ngit update-ref HEAD {external}"));
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let status = bench.settled(&repo.root);
    assert_eq!(bench.commit("moving-ref", &status, "ours"), GitOutcome::Unknown);
    assert_eq!(repo.head(), external);
    bench.service.commit(commit_request("moving-ref", &status, "ours")).unwrap();
    assert_eq!(std::fs::read_to_string(repo.path(".git/ref-hook-runs")).unwrap(), "run\n");
}

#[test]
fn failure_to_publish_after_commit_is_unknown_and_keeps_recovery_data() {
    let repo = Repo::new();
    repo.write("selected.txt", "selected\n");
    repo.git(&["add", "selected.txt"]);
    let before = repo.head();
    // Inject a rename failure after Git has updated HEAD and its private
    // index. Keep that index alongside the obstructing directory as evidence.
    repo.hook("post-commit", "mv \"$GIT_INDEX_FILE\" \"$GIT_INDEX_FILE.saved\"\nmkdir \"$GIT_INDEX_FILE\"");
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let status = bench.settled(&repo.root);
    assert_eq!(bench.commit("publication-failure", &status, "written"), GitOutcome::Unknown);
    assert_ne!(repo.head(), before);
    assert!(repo.path(".git/index.lock").is_dir());
    assert!(repo.path(".git/index.lock.saved").is_file());
}

#[test]
fn a_document_refuses_a_changed_index_even_when_its_file_is_unchanged() {
    let repo = Repo::new();
    repo.write("base.txt", "reviewed\n");
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let status = bench.settled(&repo.root);
    let mut request = reviewed("document-index", &status, "base.txt", content_hash(b"reviewed\n"));
    request.expected = Expected::Document {
        paths: vec![(PathBuf::from("base.txt"), content_hash(b"reviewed\n"))],
        index_version: status.index_version.clone(), head: status.head.clone(),
    };
    repo.write("other.txt", "another staged file\n");
    repo.git(&["add", "other.txt"]);
    bench.service.stage(request).expect("accepted");
    assert_eq!(failure(bench.finished("document-index")).code, ErrorCode::Stale);
    assert_eq!(repo.staged("base.txt").unwrap().1, b"base\n");
}

#[test]
fn a_document_unstage_refuses_a_new_head_with_the_same_index() {
    let repo = Repo::new();
    repo.write("base.txt", "staged version\n");
    repo.git(&["add", "base.txt"]);
    let bench = Bench::new();
    bench.service.watch(&repo.root);
    let status = bench.settled(&repo.root);
    let mut request = reviewed("document-head", &status, "base.txt", content_hash(b"staged version\n"));
    request.expected = Expected::Document {
        paths: vec![(PathBuf::from("base.txt"), content_hash(b"staged version\n"))],
        index_version: status.index_version.clone(), head: status.head.clone(),
    };
    // A new commit with the same tree changes HEAD without touching the index.
    let tree = String::from_utf8(repo.git(&["rev-parse", "HEAD^{tree}"]).stdout).unwrap();
    let commit = String::from_utf8(repo.git(&["commit-tree", tree.trim(), "-p", status.head.as_deref().unwrap(), "-m", "new head"]).stdout).unwrap();
    repo.git(&["update-ref", "HEAD", commit.trim()]);
    bench.service.unstage(request).expect("accepted");
    assert_eq!(failure(bench.finished("document-head")).code, ErrorCode::Stale);
    assert_eq!(repo.staged("base.txt").unwrap().1, b"staged version\n");
}
