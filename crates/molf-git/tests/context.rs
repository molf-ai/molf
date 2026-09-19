//! The list of repositories (PR18, G10): nearest worktree plus pins, checked,
//! never searched for.

mod common;

use std::path::PathBuf;

use common::*;
use molf_proto::GitRootState;

#[test]
fn the_nearest_worktree_wins_and_a_nested_repository_is_its_own() {
    let outer = Repo::new();
    let inner = outer.path("vendor/inner");
    std::fs::create_dir_all(inner.join("src/deep")).unwrap();
    init(&inner);
    std::fs::create_dir_all(outer.path("src/deep")).unwrap();
    let bench = Bench::new();

    let from_outer = bench.service.context(Some(&outer.path("src/deep")), &[]);
    assert_eq!(from_outer.len(), 1);
    assert_eq!(from_outer[0].root.as_path(), outer.root);
    assert_eq!(
        (from_outer[0].state, from_outer[0].automatic, from_outer[0].pinned),
        (GitRootState::Ready, true, false)
    );
    assert_eq!(from_outer[0].branch.as_deref(), Some("main"));
    assert!(!from_outer[0].identity.is_empty());

    // A terminal that walked into the nested repository is in that one.
    let from_inner = bench.service.context(Some(&inner.join("src/deep")), &[]);
    assert_eq!(from_inner[0].root.as_path(), inner);
    assert_ne!(from_inner[0].identity, from_outer[0].identity);

    // A file's path works as a source just as a folder does.
    let from_file = bench.service.context(Some(&outer.path("base.txt")), &[]);
    assert_eq!(from_file[0].root.as_path(), outer.root);

    // Nothing is found by looking around: the nested repository is not listed
    // because it happens to be inside.
    assert_eq!(bench.service.context(Some(&outer.root), &[]).len(), 1);
    assert_eq!(bench.service.stats().git_processes, 0, "three files, no git process");
}

#[test]
fn pins_are_checked_kept_in_order_and_not_doubled() {
    use std::os::unix::fs::PermissionsExt;
    let first = Repo::new();
    let second = Repo::new();
    let plain = first.temp.path().canonicalize().unwrap().join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let missing = first.temp.path().join("was-here-yesterday");
    let locked = first.temp.path().canonicalize().unwrap().join("locked");
    std::fs::create_dir_all(locked.join(".git")).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    // A subfolder of a repository is not a worktree root.
    let subfolder = second.path("src");
    std::fs::create_dir_all(&subfolder).unwrap();
    // A stray `.git` folder with no HEAD in it is not a repository.
    let stray = first.temp.path().canonicalize().unwrap().join("stray");
    std::fs::create_dir_all(stray.join(".git")).unwrap();

    let pins: Vec<PathBuf> = vec![
        second.root.clone(),
        plain.clone(),
        missing.clone(),
        locked.clone(),
        subfolder.clone(),
        stray.clone(),
        second.root.clone(),
    ];
    let bench = Bench::new();
    let roots = bench.service.context(Some(&first.root), &pins);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();

    let states: Vec<(PathBuf, GitRootState, bool, bool)> =
        roots.iter().map(|root| (root.root.as_path().to_path_buf(), root.state, root.automatic, root.pinned)).collect();
    // Root reads everything; the check below is what an ordinary user sees.
    let locked_state = if unsafe_is_root() { GitRootState::NotRepository } else { GitRootState::Inaccessible };
    assert_eq!(
        states,
        vec![
            (first.root.clone(), GitRootState::Ready, true, false),
            (second.root.clone(), GitRootState::Ready, false, true),
            (plain, GitRootState::NotRepository, false, true),
            (missing, GitRootState::Missing, false, true),
            (locked, locked_state, false, true),
            (subfolder, GitRootState::NotRepository, false, true),
            (stray, GitRootState::NotRepository, false, true),
        ]
    );

    // The automatic root that is also a pin stays where it was pinned.
    let roots = bench.service.context(Some(&second.path("src")), &[first.root.clone(), second.root.clone()]);
    let flags: Vec<(bool, bool)> = roots.iter().map(|root| (root.automatic, root.pinned)).collect();
    assert_eq!(flags, vec![(false, true), (true, true)]);

    // No source: an empty window has its pins and nothing else.
    assert_eq!(bench.service.context(None, std::slice::from_ref(&first.root)).len(), 1);
    assert!(bench.service.context(None, &[]).is_empty());
    assert_eq!(bench.watcher.stats().subscriptions, 0, "a pin nobody looks at starts no work");
    assert_eq!(bench.service.stats().git_processes, 0);
}

fn unsafe_is_root() -> bool {
    std::fs::metadata("/proc/self").map(|meta| std::os::unix::fs::MetadataExt::uid(&meta) == 0).unwrap_or(false)
}

#[test]
fn a_linked_worktree_is_a_root_of_its_own() {
    let repo = Repo::new();
    let linked = repo.temp.path().canonicalize().unwrap().join("linked");
    repo.git(&["worktree", "add", "-q", "-b", "side", linked.to_str().unwrap()]);
    std::fs::create_dir_all(linked.join("src")).unwrap();
    let bench = Bench::new();
    let roots = bench.service.context(Some(&linked.join("src")), std::slice::from_ref(&repo.root));
    assert_eq!(roots.len(), 2);
    assert_eq!((roots[0].root.as_path(), roots[0].branch.as_deref()), (linked.as_path(), Some("side")));
    assert_eq!((roots[1].root.as_path(), roots[1].branch.as_deref()), (repo.root.as_path(), Some("main")));
    assert_ne!(roots[0].identity, roots[1].identity, "one repository, two worktrees, two identities");
}
