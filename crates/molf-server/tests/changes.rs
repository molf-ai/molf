//! The Changes panel's calls (D300) against real repositories: a session
//! in a fresh repository, its status, diffs and commits, a push to a bare
//! remote next to it, and the watch that tells a change. Unix: the
//! repositories are made with the `git` on the `PATH`.

#![cfg(unix)]

mod common;

use std::{
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use common::*;
use molf_proto::*;

/// `git` in `dir`, which must succeed; its output.
fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git").args(args).current_dir(dir).output().expect("git");
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// A repository of its own: an identity, no signing, no hooks — whatever
/// the person running the tests has in their global configuration.
fn repository(temp: &Path, name: &str) -> PathBuf {
    let dir = folder(temp, name);
    git(&dir, &["init", "-q", "-b", "main"]);
    let hooks = folder(temp, "no-hooks");
    for (key, value) in [
        ("user.name", "Test"),
        ("user.email", "test@example.com"),
        ("commit.gpgsign", "false"),
        ("core.hooksPath", hooks.to_str().unwrap()),
    ] {
        git(&dir, &["config", key, value]);
    }
    dir
}

fn write(dir: &Path, path: &str, text: &str) {
    let path = dir.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn status_of(peer: &Peer, session: SessionId) -> GitStatus {
    match peer.call(Call::GitStatus { session }) {
        CallResult::GitStatus(GitState::Repository(status)) => status,
        other => panic!("status: {other:?}"),
    }
}

fn failure(peer: &Peer, call: Call) -> GitFailure {
    peer.error(call).git_failure().cloned().expect("a git failure")
}

fn file<'a>(status: &'a GitStatus, path: &str) -> &'a GitFile {
    status.files.iter().find(|file| file.path == path).unwrap_or_else(|| panic!("{path} in {:?}", status.files))
}

/// A session at the prompt of a shell in `dir`.
fn session_in(peer: &Peer, dir: &Path) -> SessionId {
    peer.spawn_program(dir, Some(sh()), &[]).id
}

#[test]
fn a_folder_outside_any_repository_says_so() {
    let daemon = start();
    let peer = connect(&daemon);
    let temp = temp_dir("molf-git");
    let session = session_in(&peer, &folder(temp.path(), "plain"));
    assert!(matches!(peer.call(Call::GitStatus { session }), CallResult::GitStatus(GitState::NotARepository)));
    let commit = Call::GitCommit { session, message: "x".into(), all: true };
    assert_eq!(failure(&peer, commit), GitFailure::NotARepository);
    let error = peer.error(Call::GitStatus { session: SessionId(12345) });
    assert_eq!(error.code, ErrorCode::NoSuchSession);
}

#[test]
fn a_new_repository_lists_its_files_with_their_lines() {
    let daemon = start();
    let peer = connect(&daemon);
    let temp = temp_dir("molf-git");
    let repo = repository(temp.path(), "fresh");
    write(&repo, "README.md", "one\ntwo\nthree\n");
    write(&repo, "src/main.rs", "fn main() {}");
    std::fs::write(repo.join("logo.png"), b"\x89PNG\r\n\x1a\n\0\0\0").unwrap();
    git(&repo, &["add", "src/main.rs"]);
    let session = session_in(&peer, &repo);

    let status = status_of(&peer, session);
    assert_eq!(status.root.as_path(), repo);
    assert_eq!(status.branch.as_deref(), Some("main"));
    assert_eq!((status.head.as_deref(), status.upstream.as_deref(), status.remote), (None, None, false));
    assert_eq!(file(&status, "README.md").unstaged, Some(GitChange::Untracked));
    assert_eq!(file(&status, "README.md").lines, Some((3, 0)));
    assert_eq!(file(&status, "src/main.rs").staged, Some(GitChange::Added));
    assert_eq!(file(&status, "src/main.rs").lines, Some((1, 0)), "against the empty tree");
    assert_eq!(file(&status, "logo.png").lines, None, "binary");
    assert_eq!(status.totals(), (4, 0));

    // Before the first commit a diff is against nothing.
    let CallResult::GitDiff(diff) = peer.call(Call::GitDiff { session, path: "src/main.rs".into(), from: None }) else {
        panic!()
    };
    assert!(diff.text.contains("+fn main() {}"), "{}", diff.text);
}

#[test]
fn status_diff_and_commit_of_what_is_staged_then_of_everything() {
    let daemon = start();
    let peer = connect(&daemon);
    let temp = temp_dir("molf-git");
    let repo = repository(temp.path(), "work");
    write(&repo, "a.txt", "keep\nold\n");
    write(&repo, "b.txt", "b\nb\nb\nb\n");
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    let session = session_in(&peer, &repo);

    write(&repo, "a.txt", "keep\nnew\nnewer\n");
    write(&repo, "b.txt", "b\nb\nb\nb\nstaged\n");
    git(&repo, &["add", "b.txt"]);
    write(&repo, "notes/new file.md", "hello\n");
    git(&repo, &["mv", "b.txt", "c.txt"]);

    let status = status_of(&peer, session);
    assert_eq!(status.head.as_ref().map(String::len), Some(7));
    assert_eq!(file(&status, "a.txt").unstaged, Some(GitChange::Modified));
    assert_eq!(file(&status, "a.txt").lines, Some((2, 1)));
    let renamed = file(&status, "c.txt");
    assert_eq!((renamed.from.as_deref(), renamed.staged), (Some("b.txt"), Some(GitChange::Renamed)));
    assert_eq!(renamed.lines, Some((1, 0)));
    assert_eq!(file(&status, "notes/new file.md").lines, Some((1, 0)));
    assert!(status.has_staged() && status.has_unstaged());

    let diff = |path: &str, from: Option<&str>| match peer.call(Call::GitDiff {
        session,
        path: path.into(),
        from: from.map(str::to_string),
    }) {
        CallResult::GitDiff(diff) => diff,
        other => panic!("diff {path}: {other:?}"),
    };
    let modified = diff("a.txt", None);
    assert!(modified.text.contains("--- a/a.txt\n+++ b/a.txt\n@@"), "{}", modified.text);
    assert!(modified.text.contains("-old\n+new\n+newer\n"), "{}", modified.text);
    assert!(!modified.truncated && !modified.binary);
    let untracked = diff("notes/new file.md", None);
    assert!(untracked.text.contains("+hello"), "{}", untracked.text);
    assert!(diff("c.txt", Some("b.txt")).text.contains("rename from b.txt"));
    let outside = Call::GitDiff { session, path: "../work/a.txt".into(), from: None };
    assert_eq!(failure(&peer, outside), GitFailure::BadPath);

    // What is staged, and only that.
    let empty = Call::GitCommit { session, message: "  \n".into(), all: false };
    assert_eq!(failure(&peer, empty), GitFailure::EmptyMessage);
    let CallResult::GitCommitted { commit } =
        peer.call(Call::GitCommit { session, message: "Rename b\n\n- staged".into(), all: false })
    else {
        panic!()
    };
    assert_eq!(git(&repo, &["rev-parse", "--short", "HEAD"]).trim(), commit);
    assert_eq!(git(&repo, &["log", "-1", "--format=%B"]).trim(), "Rename b\n\n- staged");
    let after = status_of(&peer, session);
    assert!(after.files.iter().all(|file| file.staged.is_none()), "{:?}", after.files);
    let nothing_staged = Call::GitCommit { session, message: "x".into(), all: false };
    assert_eq!(failure(&peer, nothing_staged), GitFailure::NothingToCommit);

    // Everything, untracked files with it.
    assert!(matches!(
        peer.call(Call::GitCommit { session, message: "-leading dash".into(), all: true }),
        CallResult::GitCommitted { .. }
    ));
    assert!(status_of(&peer, session).is_clean());
    assert_eq!(git(&repo, &["log", "-1", "--format=%s"]).trim(), "-leading dash");
    let clean = Call::GitCommit { session, message: "x".into(), all: true };
    assert_eq!(failure(&peer, clean), GitFailure::NothingToCommit);
}

#[test]
fn a_push_to_a_bare_remote_tracks_it_and_a_draft_names_the_commit() {
    let daemon = start();
    let peer = connect(&daemon);
    let temp = temp_dir("molf-git");
    let remote = folder(temp.path(), "remote.git");
    git(&remote, &["init", "-q", "--bare", "-b", "main"]);
    let repo = repository(temp.path(), "clone");
    write(&repo, "a.txt", "a\n");
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    let session = session_in(&peer, &repo);

    assert_eq!(failure(&peer, Call::GitPush { session }), GitFailure::NoRemote);
    git(&repo, &["remote", "add", "origin", remote.to_str().unwrap()]);
    assert!(status_of(&peer, session).remote);

    let pushed = peer.call(Call::GitPush { session });
    assert!(matches!(&pushed, CallResult::GitPushed { upstream } if upstream == "origin/main"), "{pushed:?}");
    let status_after = status_of(&peer, session);
    assert_eq!(status_after.upstream.as_deref(), Some("origin/main"));
    assert_eq!((status_after.ahead, status_after.behind), (0, 0));

    // A branch cut from `origin/main` and tracking it goes to its own name.
    git(&repo, &["checkout", "-q", "-b", "feature/changes-panel", "--track", "origin/main"]);
    write(&repo, "b.txt", "b\n");
    peer.call(Call::GitCommit { session, message: "Add the panel\n\nWith a body.".into(), all: true });
    let ahead = status_of(&peer, session);
    assert_eq!((ahead.upstream.as_deref(), ahead.ahead), (Some("origin/main"), 1));
    // Not pushed to a branch of its own yet: a pull request would be
    // from `main`.
    let CallResult::GitPrDraft { title, body } = peer.call(Call::GitPrDraft { session }) else { panic!() };
    assert_eq!((title.as_str(), body.as_str()), ("Add the panel", "With a body."));

    let pushed = peer.call(Call::GitPush { session });
    assert!(
        matches!(&pushed, CallResult::GitPushed { upstream } if upstream == "origin/feature/changes-panel"),
        "{pushed:?}"
    );
    assert_eq!(git(&remote, &["rev-parse", "main"]), git(&repo, &["rev-parse", "main"]), "main untouched");
    assert_eq!(git(&remote, &["rev-parse", "feature/changes-panel"]), git(&repo, &["rev-parse", "HEAD"]));
    assert_eq!(status_of(&peer, session).upstream.as_deref(), Some("origin/feature/changes-panel"));

    // Two commits: the branch's name, and their subjects.
    write(&repo, "c.txt", "c\n");
    peer.call(Call::GitCommit { session, message: "Add c".into(), all: true });
    let CallResult::GitPrDraft { title, body } = peer.call(Call::GitPrDraft { session }) else { panic!() };
    assert_eq!(title, "Changes panel");
    assert_eq!(body, "- Add the panel\n- Add c");
}

#[test]
fn a_push_the_remote_turns_away_says_why() {
    let daemon = start();
    let peer = connect(&daemon);
    let temp = temp_dir("molf-git");
    let remote = folder(temp.path(), "remote.git");
    git(&remote, &["init", "-q", "--bare", "-b", "main"]);
    let one = repository(temp.path(), "one");
    write(&one, "a.txt", "a\n");
    git(&one, &["add", "-A"]);
    git(&one, &["commit", "-q", "-m", "init"]);
    git(&one, &["remote", "add", "origin", remote.to_str().unwrap()]);
    git(&one, &["push", "-q", "-u", "origin", "main"]);
    let two = temp.path().join("two");
    git(temp.path(), &["clone", "-q", remote.to_str().unwrap(), two.to_str().unwrap()]);
    let two = molf_platform::system::canonical(two).unwrap();
    for (key, value) in [("user.name", "T"), ("user.email", "t@e.com"), ("commit.gpgsign", "false")] {
        git(&two, &["config", key, value]);
    }
    write(&one, "a.txt", "from one\n");
    git(&one, &["commit", "-q", "-am", "one"]);
    git(&one, &["push", "-q"]);

    let session = session_in(&peer, &two);
    write(&two, "b.txt", "from two\n");
    peer.call(Call::GitCommit { session, message: "two".into(), all: true });
    match failure(&peer, Call::GitPush { session }) {
        GitFailure::Rejected { message } => assert!(message.contains("rejected"), "{message}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_pull_request_wants_a_pushed_branch() {
    let daemon = start();
    let peer = connect(&daemon);
    let temp = temp_dir("molf-git");
    let repo = repository(temp.path(), "local");
    write(&repo, "a.txt", "a\n");
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    let session = session_in(&peer, &repo);
    let pr = |title: &str| Call::GitPr { session, title: title.into(), body: String::new(), draft: true };
    assert_eq!(failure(&peer, pr("")), GitFailure::EmptyMessage);
    assert_eq!(failure(&peer, pr("Title")), GitFailure::NotPushed);
    git(&repo, &["checkout", "-q", "--detach"]);
    assert_eq!(failure(&peer, pr("Title")), GitFailure::Detached);
    assert_eq!(failure(&peer, Call::GitPush { session }), GitFailure::Detached);
}

#[test]
fn a_watch_tells_the_first_state_and_then_each_change() {
    let daemon = start();
    let peer = connect(&daemon);
    let temp = temp_dir("molf-git");
    let repo = repository(temp.path(), "watched");
    write(&repo, "a.txt", "a\n");
    let session = session_in(&peer, &repo);
    let plain = session_in(&peer, &folder(temp.path(), "plain"));
    peer.ok(Call::GitWatch { sessions: vec![plain], focused: vec![session] });

    // The state of `want` once `accept` takes it; states before are passed.
    let state_of = |want: SessionId, accept: fn(&GitState) -> bool| {
        move |update: &Update| match update {
            Update::GitStatus { session, state } if *session == want && accept(state) => Some(state.clone()),
            _ => None,
        }
    };
    let first = peer.wait_for(state_of(session, |_| true)).expect("the first state");
    assert_eq!(first.status().unwrap().files.len(), 1);
    assert_eq!(peer.wait_for(state_of(plain, |_| true)), Some(GitState::NotARepository));

    write(&repo, "b.txt", "b\nb\n");
    let has_b = |state: &GitState| state.status().is_some_and(|s| s.files.iter().any(|f| f.path == "b.txt"));
    let next = peer.wait_for(state_of(session, has_b)).expect("the change, at the focused pace");
    assert_eq!(file(next.status().unwrap(), "b.txt").lines, Some((2, 0)));

    // A commit is told at once, not at the next look.
    let started = Instant::now();
    peer.call(Call::GitCommit { session, message: "both".into(), all: true });
    let clean = |state: &GitState| state.status().is_some_and(GitStatus::is_clean);
    peer.wait_for(state_of(session, clean)).expect("after the commit");
    assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());

    // Watching nothing: nothing more is told.
    peer.ok(Call::GitWatch { sessions: vec![], focused: vec![] });
    write(&repo, "c.txt", "c\n");
    assert!(!told_within(&peer, session, Duration::from_secs(4)));
}

/// Whether a state of `session` arrives within `wait`.
fn told_within(peer: &Peer, session: SessionId, wait: Duration) -> bool {
    let deadline = Instant::now() + wait;
    while Instant::now() < deadline {
        if let Ok(molf_client::Event::Update(update)) = peer.events.recv_timeout(Duration::from_millis(50))
            && matches!(*update, Update::GitStatus { session: told, .. } if told == session)
        {
            return true;
        }
    }
    false
}
