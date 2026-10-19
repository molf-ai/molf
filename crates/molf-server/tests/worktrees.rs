//! The worktree calls over the wire (D315, D317): a worktree the window
//! asks for, a session working in it, and its removal stopping that
//! session — the daemon's own, in this process. What git does in every
//! case is tested beside the code (`src/worktrees/tests.rs`).

// The repository is made with the system's git and a POSIX shell runs in it.
#![cfg(unix)]

mod common;

use std::{path::Path, process::Command};

use common::*;
use molf_proto::*;

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "init.defaultBranch=main",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

#[test]
fn a_worktree_is_made_and_removed_with_the_sessions_in_it() {
    let daemon = start();
    let peer = connect(&daemon);
    let top = std::fs::canonicalize(daemon._temp.path()).unwrap();
    let repo = top.join("shop");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join("README"), "shop\n").unwrap();
    git(&repo, &["add", "README"]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    std::fs::write(repo.join(".env"), "KEY=1\n").unwrap();

    let CallResult::WorktreeBases(bases) = peer.call(Call::WorktreeBases { folder: WirePath::new(&repo) }) else {
        panic!("bases")
    };
    assert_eq!((bases.default.as_str(), bases.env_files.as_slice()), ("main", [".env".to_string()].as_slice()));

    let new = NewWorktree {
        repo: WirePath::new(&repo),
        branch: "feat/sound".into(),
        base: Some(bases.default.clone()),
        path: None,
        fetch: true,
        copy_env: true,
        setup: true,
    };
    let made = match peer.call(Call::CreateWorktree(new.clone())) {
        CallResult::WorktreeCreated(made) => made,
        other => panic!("create: {other:?}"),
    };
    let path = top.join("shop-feat-sound");
    assert_eq!((made.path.as_path(), made.copied.as_slice()), (path.as_path(), [".env".to_string()].as_slice()));
    assert_eq!(made.setup, None, "nothing to set up");
    // Listed under the project with its branch, sessions or none (D332).
    let CallResult::Worktrees { repos } = peer.call(Call::Worktrees { folders: vec![WirePath::new(&repo)] }) else {
        panic!("worktrees")
    };
    let listed: Vec<_> = repos[0].worktrees.iter().map(|w| (w.path.as_path(), w.branch.as_deref())).collect();
    assert_eq!(listed, [(repo.as_path(), Some("main")), (path.as_path(), Some("feat/sound"))]);
    // Taken: refused in its own terms, nothing overwritten.
    let refused = peer.call(Call::CreateWorktree(new));
    assert!(matches!(refused, CallResult::WorktreeRefused(WorktreeFailure::Exists { path: p }) if p.as_path() == path));

    let session = peer.spawn_program(&path, Some(sh()), &[]);
    let elsewhere = peer.spawn_program(&repo, Some(sh()), &[]);
    let CallResult::WorktreeState(state) = peer.call(Call::WorktreeState { path: made.path.clone() }) else {
        panic!("state")
    };
    assert_eq!(state.sessions, [session.id], "the session in it, not the one in the main checkout");
    // What the window's card says of it (D351): asked of that one only.
    let asked = Call::WorktreeFacts { folder: WirePath::new(&repo), paths: vec![made.path.clone()] };
    let CallResult::WorktreeFacts(facts) = peer.call(asked) else { panic!("facts") };
    assert_eq!((facts.repo.as_path(), facts.remotes), (repo.as_path(), false));
    assert_eq!(facts.worktrees.len(), 1);
    let worktree = &facts.worktrees[0];
    assert_eq!((worktree.branch.as_deref(), worktree.sessions, worktree.changes), (Some("feat/sound"), 1, Some(1)));
    assert_eq!((worktree.subject.as_deref(), worktree.unpushed), (Some("first"), None), "no remote, nothing to say");
    assert_eq!((state.changes, state.unpushed, state.merged), (1, None, true), "the .env is not ignored here");

    let refused = peer.call(Call::RemoveWorktree(RemoveWorktree { path: made.path.clone(), discard: false }));
    assert!(matches!(refused, CallResult::WorktreeRefused(WorktreeFailure::Dirty { changes: 1 })), "{refused:?}");
    assert!(path.is_dir(), "refused, it stays");

    let removed = match peer.call(Call::RemoveWorktree(RemoveWorktree { path: made.path.clone(), discard: true })) {
        CallResult::WorktreeRemoved(removed) => removed,
        other => panic!("remove: {other:?}"),
    };
    assert_eq!(removed.stopped, [session.id]);
    assert!(removed.branch_deleted, "merged, so it went too");
    assert!(!path.exists());
    let CallResult::Sessions { sessions } = peer.call(Call::ListSessions) else { panic!("list") };
    assert_eq!(sessions.iter().map(|s| s.id).collect::<Vec<_>>(), [elsewhere.id], "its session stopped");
}
