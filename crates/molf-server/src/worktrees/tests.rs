//! The worktree calls against real repositories in a temporary folder: a
//! bare one as `origin`, a clone of it as the main checkout, and a second
//! clone that pushes behind its back.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use molf_proto::{NewWorktree, SessionId, WirePath, WorktreeFailure};

use super::*;

/// `git` as the tests run it: the test's identity, none of the person's
/// configuration.
fn sh_git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main", "-c", "core.hooksPath=/dev/null"])
        .args(args)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn commit(dir: &Path, file: &str, text: &str) -> String {
    std::fs::write(dir.join(file), text).unwrap();
    sh_git(dir, &["add", file]);
    sh_git(dir, &["commit", "-q", "-m", file]);
    sh_git(dir, &["rev-parse", "HEAD"])
}

struct Repos {
    _temp: tempfile::TempDir,
    top: PathBuf,
    /// The main checkout, `shop`.
    main: PathBuf,
    /// Another clone, pushing to `origin` meanwhile.
    other: PathBuf,
}

/// `origin` (bare), `shop` cloned from it with a tracked `.env.example`,
/// two untracked `.env` files, one deeper, a `node_modules` with an `.env`
/// of its own, and an `orca.yaml`.
fn repos() -> Repos {
    let temp = tempfile::tempdir().unwrap();
    let top = std::fs::canonicalize(temp.path()).unwrap();
    let origin = top.join("origin.git");
    std::fs::create_dir_all(&origin).unwrap();
    sh_git(&origin, &["init", "-q", "--bare"]);
    let seed = top.join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    sh_git(&seed, &["init", "-q"]);
    commit(&seed, "README", "shop\n");
    std::fs::create_dir_all(seed.join("apps/web")).unwrap();
    commit(&seed, "apps/web/index.js", "\n");
    commit(&seed, ".env.example", "KEY=\n");
    commit(&seed, ".gitignore", ".env\n.env.local\nnode_modules/\n");
    commit(&seed, "orca.yaml", "scripts:\n  setup: |\n    echo set-up > setup-ran\n");
    sh_git(&seed, &["remote", "add", "origin", origin.to_str().unwrap()]);
    sh_git(&seed, &["push", "-q", "origin", "main"]);
    let main = top.join("shop");
    sh_git(&top, &["clone", "-q", origin.to_str().unwrap(), "shop"]);
    std::fs::write(main.join(".env"), "KEY=secret\n").unwrap();
    std::fs::write(main.join(".env.local"), "LOCAL=1\n").unwrap();
    std::fs::write(main.join("apps/web/.env"), "WEB=1\n").unwrap();
    std::fs::create_dir_all(main.join("node_modules/pkg")).unwrap();
    std::fs::write(main.join("node_modules/pkg/.env"), "not ours\n").unwrap();
    let other = top.join("other");
    sh_git(&top, &["clone", "-q", origin.to_str().unwrap(), "other"]);
    Repos { _temp: temp, top, main, other }
}

fn new(repo: &Path, branch: &str) -> NewWorktree {
    NewWorktree {
        repo: WirePath::new(repo),
        branch: branch.into(),
        base: None,
        path: None,
        fetch: false,
        copy_env: false,
        setup: false,
    }
}

#[test]
fn the_sheet_is_offered_the_remote_s_branch_the_env_files_and_the_setup() {
    let repos = repos();
    sh_git(&repos.main, &["branch", "feat-old"]);
    let bases = bases(&repos.main.join("apps/web")).unwrap();
    assert_eq!(bases.repo.as_path(), repos.main, "the main checkout, from a folder inside it");
    assert_eq!(bases.default, "origin/main");
    assert_eq!(bases.branches[0], "origin/main", "the default first");
    assert!(bases.branches.contains(&"main".to_string()) && bases.branches.contains(&"feat-old".to_string()));
    assert_eq!(bases.env_files, [".env", ".env.local", "apps/web/.env"], "untracked, not node_modules'");
    assert_eq!(bases.setup.as_deref(), Some("orca.yaml"));

    let plain = repos.top.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    assert!(matches!(bases_err(&plain), WorktreeFailure::NotARepository { .. }));
}

fn bases_err(folder: &Path) -> WorktreeFailure {
    bases(folder).expect_err("not a repository")
}

#[test]
fn a_new_worktree_starts_from_the_remote_s_latest_with_env_and_setup() {
    let repos = repos();
    // Pushed after the main checkout last fetched.
    let latest = commit(&repos.other, "news", "new\n");
    sh_git(&repos.other, &["push", "-q", "origin", "main"]);

    let made = create(&NewWorktree {
        base: Some("origin/main".into()),
        fetch: true,
        copy_env: true,
        setup: true,
        ..new(&repos.main, "feat/sound")
    })
    .unwrap();
    let path = repos.top.join("shop-feat-sound");
    assert_eq!(made.path.as_path(), path, "beside the main checkout");
    assert_eq!(made.repo.as_path(), repos.main);
    assert!(made.new_branch);
    assert_eq!(sh_git(&path, &["rev-parse", "HEAD"]), latest, "fetched first");
    assert_eq!(sh_git(&path, &["symbolic-ref", "--short", "HEAD"]), "feat/sound");
    let upstream = Command::new("git").arg("-C").arg(&path).args(["rev-parse", "--abbrev-ref", "@{u}"]).output();
    assert!(!upstream.unwrap().status.success(), "the base is not its upstream");

    assert_eq!(made.copied, [".env", ".env.local", "apps/web/.env"]);
    assert_eq!(std::fs::read_to_string(path.join(".env")).unwrap(), "KEY=secret\n");
    assert!(!path.join("node_modules").exists());

    let script = made.setup.expect("orca.yaml has a setup").as_path().to_path_buf();
    assert!(script.starts_with(repos.main.join(".git/worktrees")), "in the worktree's own git directory");
    assert!(Command::new("bash").arg(&script).status().unwrap().success());
    assert_eq!(std::fs::read_to_string(path.join("setup-ran")).unwrap(), "set-up\n");

    let state = state(&path, Vec::new()).unwrap();
    assert_eq!((state.changes, state.unpushed), (1, Some(0)), "the env files are ignored, what the setup made not");
}

#[test]
fn a_worktree_is_not_made_over_a_folder_with_a_bad_name_or_outside_a_repository() {
    let repos = repos();
    create(&new(&repos.main, "fix")).unwrap();
    let again = create(&new(&repos.main, "fix")).unwrap_err();
    assert_eq!(again, WorktreeFailure::Exists { path: WirePath::new(repos.top.join("shop-fix")) });
    let bad = create(&new(&repos.main, "a..b")).unwrap_err();
    assert_eq!(bad, WorktreeFailure::BadBranch { branch: "a..b".into() });
    let plain = repos.top.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    assert!(matches!(create(&new(&plain, "x")).unwrap_err(), WorktreeFailure::NotARepository { .. }));
    // From inside a worktree, the next one still lies beside the main
    // checkout; an existing branch is checked out, not made.
    sh_git(&repos.main, &["branch", "kept"]);
    let next = create(&new(&repos.top.join("shop-fix"), "kept")).unwrap();
    assert_eq!(next.path.as_path(), repos.top.join("shop-kept"));
    assert!(!next.new_branch);
}

#[test]
fn removing_says_what_is_lost_first_and_keeps_a_branch_that_is_not_merged() {
    let repos = repos();
    let made = create(&new(&repos.main, "work")).unwrap();
    let path = made.path.as_path().to_path_buf();
    let head = commit(&path, "work.txt", "done\n");
    std::fs::write(path.join("README"), "changed\n").unwrap();
    std::fs::write(path.join("scratch"), "new\n").unwrap();

    let session = (SessionId(7), 1);
    let state = state(&path, vec![session.0]).unwrap();
    assert_eq!(state.branch.as_deref(), Some("work"));
    assert_eq!((state.changes, state.unpushed, state.merged), (2, Some(1), false));
    assert_eq!(state.sessions, [session.0]);
    assert!(!state.main);

    let mut stopped = Vec::new();
    let refused = remove(&path, false, vec![session], |s| stopped.extend_from_slice(s)).unwrap_err();
    assert_eq!(refused, WorktreeFailure::Dirty { changes: 2 });
    assert!(stopped.is_empty() && path.is_dir(), "a refusal stops nothing and removes nothing");

    let removed = remove(&path, true, vec![session], |s| stopped.extend_from_slice(s)).unwrap();
    assert_eq!(stopped, [session], "its sessions stopped first");
    assert!(!path.exists());
    assert_eq!(
        (removed.branch.as_deref(), removed.head.as_str(), removed.branch_deleted),
        (Some("work"), head.as_str(), false)
    );
    assert_eq!(sh_git(&repos.main, &["rev-parse", "work"]), head, "an unmerged branch is kept");

    // The undo: the same folder, from the kept branch.
    let back = create(&NewWorktree {
        base: Some(removed.head.clone()),
        path: Some(removed.path.clone()),
        ..new(&repos.main, "work")
    })
    .unwrap();
    assert_eq!(back.path, removed.path);
    assert_eq!(sh_git(&path, &["rev-parse", "HEAD"]), head);
}

#[test]
fn a_merged_branch_goes_with_its_worktree_and_comes_back_with_the_undo() {
    let repos = repos();
    let made = create(&NewWorktree { base: Some("origin/main".into()), ..new(&repos.main, "done") }).unwrap();
    let path = made.path.as_path().to_path_buf();
    let state = state(&path, Vec::new()).unwrap();
    assert!(state.merged, "nothing on it beyond the default branch");
    let removed = remove(&path, false, Vec::new(), |_| {}).unwrap();
    assert!(removed.branch_deleted);
    assert!(!sh_git(&repos.main, &["branch", "--list", "done"]).contains("done"), "deleted");

    let back = create(&NewWorktree {
        base: Some(removed.head.clone()),
        path: Some(removed.path.clone()),
        ..new(&repos.main, "done")
    })
    .unwrap();
    assert!(back.new_branch, "made again from the commit");
    assert_eq!(sh_git(&path, &["rev-parse", "HEAD"]), removed.head);
}

#[test]
fn the_main_checkout_and_the_default_branch_are_never_removed() {
    let repos = repos();
    let state = state(&repos.main, Vec::new()).unwrap();
    assert!(state.main && !state.merged);
    assert_eq!(remove(&repos.main, true, Vec::new(), |_| {}).unwrap_err(), WorktreeFailure::Main);

    // A worktree on the default branch's local name: removed, the branch
    // kept.
    sh_git(&repos.main, &["checkout", "-q", "-b", "elsewhere"]);
    let on_main = create(&new(&repos.main, "main")).unwrap();
    let removed = remove(on_main.path.as_path(), false, Vec::new(), |_| {}).unwrap();
    assert!(!removed.branch_deleted);
}

#[test]
fn without_a_remote_nothing_is_said_to_be_unpushed() {
    let temp = tempfile::tempdir().unwrap();
    let main = std::fs::canonicalize(temp.path()).unwrap().join("solo");
    std::fs::create_dir_all(&main).unwrap();
    sh_git(&main, &["init", "-q"]);
    commit(&main, "a", "a\n");
    let bases = bases(&main).unwrap();
    assert_eq!(bases.default, "main", "the main checkout's branch");
    let made = create(&new(&main, "x")).unwrap();
    commit(made.path.as_path(), "b", "b\n");
    let state = state(made.path.as_path(), Vec::new()).unwrap();
    assert_eq!(state.unpushed, None);
    assert!(!state.merged);
}

#[test]
fn a_session_is_in_a_worktree_by_its_folder() {
    let info = |id: u64, cwd: &str, worktree: Option<&str>| SessionInfo {
        id: SessionId(id),
        incarnation: 2,
        name: String::new(),
        user_name: None,
        cwd: WirePath::from(cwd),
        title: String::new(),
        cols: 80,
        rows: 24,
        lifecycle: Default::default(),
        agent: None,
        pinned: false,
        repo: worktree.map(|w| {
            Box::new(molf_proto::Repo { root: WirePath::from("/g/app"), worktree: WirePath::from(w), branch: None })
        }),
        ports: None,
        port_details: None,
        queued: Vec::new(),
        last_reply: None,
    };
    let sessions = [
        info(1, "/g/app-x/src", Some("/g/app-x")),
        info(2, "/g/app-xy", Some("/g/app-xy")),
        info(3, "/g/app-x", None),
        info(4, "/g/app", Some("/g/app")),
    ];
    assert_eq!(sessions_in(Path::new("/g/app-x"), &sessions), [(SessionId(1), 2), (SessionId(3), 2)]);
}

#[test]
fn backups_of_env_files_are_not_copied() {
    for name in [".env", ".env.local", ".env.development", ".env.production.local"] {
        assert!(super::is_env_file(name), "{name}");
    }
    for name in
        [".env.bak-2026-08-26-acctfix", ".env.pre-ahrefs-20260912.bak", ".env.backup", ".env~", ".env.orig", "env"]
    {
        assert!(!super::is_env_file(name), "{name}");
    }
}

#[test]
fn the_list_of_worktrees_is_read_as_git_writes_it() {
    let porcelain = "worktree /g/app\nHEAD 1111\nbranch refs/heads/main\n\n\
                     worktree /g/app-feed\nHEAD 2222\nbranch refs/heads/feat/feed\n\n\
                     worktree /g/app-check\nHEAD 3333\ndetached\n\n\
                     worktree /g/app/.claude/worktrees/wf_1\nHEAD 4444\nbranch refs/heads/wf_1\nlocked claude agent\n\n\
                     worktree /tmp/gone\nHEAD 5555\nbranch refs/heads/gone\nprunable gitdir file points to non-existent location\n";
    let listed = parse_list(porcelain);
    let shape: Vec<(&str, Option<&str>, bool, bool)> = listed
        .iter()
        .map(|w| (w.path.as_path().to_str().unwrap(), w.branch.as_deref(), w.locked, w.prunable))
        .collect();
    assert_eq!(
        shape,
        [
            ("/g/app", Some("main"), false, false),
            ("/g/app-feed", Some("feat/feed"), false, false),
            ("/g/app-check", None, false, false),
            ("/g/app/.claude/worktrees/wf_1", Some("wf_1"), true, false),
            ("/tmp/gone", Some("gone"), false, true),
        ]
    );
    let bare = parse_list("worktree /g/app.git\nbare\n\nworktree /g/app-x\nHEAD 1\nbranch refs/heads/x\n");
    assert_eq!(bare.len(), 1, "a bare repository's own entry is no checkout");
    assert_eq!(bare[0].path.as_path(), Path::new("/g/app-x"));
    assert!(parse_list("").is_empty());
}

#[test]
fn every_worktree_of_a_project_is_listed_from_any_folder_of_it() {
    let repos = repos();
    let made = create(&new(&repos.main, "feed")).unwrap();
    let plain = repos.top.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let folders =
        [WirePath::new(repos.main.join("apps/web")), WirePath::new(&plain), WirePath::new(made.path.as_path())];
    let lists = lists(&folders);
    assert_eq!(lists.len(), 2, "the plain folder is in no repository");
    for list in &lists {
        assert_eq!(list.repo.as_path(), repos.main, "the main checkout");
        let paths: Vec<&Path> = list.worktrees.iter().map(|w| w.path.as_path()).collect();
        assert_eq!(paths, [repos.main.as_path(), made.path.as_path()]);
        assert_eq!(list.worktrees[1].branch.as_deref(), Some("feed"));
    }
    assert_eq!(lists[0].folder, folders[0], "each answer names the folder asked");
}

/// A commit made at `at` (seconds since the epoch), as if long ago.
fn commit_at(dir: &Path, file: &str, at: u64) {
    std::fs::write(dir.join(file), file).unwrap();
    sh_git(dir, &["add", file]);
    let date = format!("@{at} +0000");
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null", "commit", "-q", "-m", file])
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .status()
        .unwrap();
    assert!(status.success());
}

/// D351: every worktree of the repository with what the host knows of it —
/// merged into `origin/main` or not, its upstream ahead or gone, what is
/// not pushed and not committed, a detached one's last commit — from any
/// folder of it, all of them or those asked for.
#[test]
fn the_facts_of_every_worktree_say_what_is_merged_pushed_and_committed() {
    let repos = repos();
    let main = &repos.main;
    let long_ago = 1_700_000_000;
    let path = |name: &str| repos.top.join(format!("shop-{name}"));

    // Merged: its commit is on origin/main.
    create(&new(main, "done")).unwrap();
    commit_at(&path("done"), "done-file", long_ago);
    sh_git(main, &["merge", "-q", "--ff-only", "done"]);
    sh_git(main, &["push", "-q", "origin", "main"]);
    // Not pushed, and a file not committed.
    create(&new(main, "wip")).unwrap();
    commit_at(&path("wip"), "wip-file", long_ago + 10);
    std::fs::write(path("wip").join("loose"), "x").unwrap();
    // Pushed and tracked, then one ahead.
    create(&new(main, "ahead")).unwrap();
    commit_at(&path("ahead"), "ahead-1", long_ago);
    sh_git(&path("ahead"), &["push", "-q", "-u", "origin", "ahead"]);
    commit_at(&path("ahead"), "ahead-2", long_ago + 20);
    // Tracked, and its branch deleted on the remote.
    create(&new(main, "gone")).unwrap();
    commit_at(&path("gone"), "gone-file", long_ago);
    sh_git(&path("gone"), &["push", "-q", "-u", "origin", "gone"]);
    sh_git(&path("gone"), &["push", "-q", "origin", "--delete", "gone"]);
    // On no branch.
    sh_git(main, &["worktree", "add", "-q", "--detach", path("loose").to_str().unwrap()]);

    let wip = path("wip");
    let sessions_of = |at: &Path| u32::from(at == wip.as_path());
    let facts = facts::facts(&path("ahead"), &[], sessions_of, None).unwrap();
    assert_eq!((facts.repo.as_path(), facts.default.as_str(), facts.remotes), (main.as_path(), "origin/main", true));
    let of = |name: &str| {
        let at = if name == "main" { main.clone() } else { path(name) };
        facts.worktrees.iter().find(|w| w.path.as_path() == at).unwrap_or_else(|| panic!("{name}")).clone()
    };
    assert_eq!(facts.worktrees.len(), 6, "{:?}", facts.worktrees);

    let main_facts = of("main");
    assert!(main_facts.main && !main_facts.merged, "the main checkout is merged into nothing");
    let done = of("done");
    assert!(done.merged && !done.main);
    assert_eq!((done.committed, done.subject.as_deref()), (Some(long_ago), Some("done-file")));
    assert_eq!((done.changes, done.unpushed), (Some(0), Some(0)));
    assert!(done.used.is_some(), "its HEAD moved when it was made");
    let loose_used = facts.worktrees.iter().all(|w| w.used >= w.committed);
    assert!(loose_used, "a commit is a sign of life: never used before committed");

    let wip_facts = of("wip");
    assert!(!wip_facts.merged);
    assert_eq!((wip_facts.changes, wip_facts.unpushed, wip_facts.sessions), (Some(1), Some(1), 1));
    assert_eq!(wip_facts.upstream, None, "a new branch tracks nothing (D315)");

    let ahead = of("ahead").upstream.expect("tracked");
    assert_eq!((ahead.name.as_str(), ahead.ahead, ahead.behind, ahead.gone), ("origin/ahead", 1, 0, false));
    assert_eq!(of("ahead").unpushed, Some(1));
    assert!(of("gone").upstream.is_some_and(|upstream| upstream.gone), "merged by squash, say");

    let loose = of("loose");
    assert_eq!(loose.branch, None);
    assert!(loose.committed.is_some() && loose.subject.is_some(), "a detached HEAD's commit from its log");
    assert!(!loose.merged);

    let one = facts::facts(main, &[WirePath::new(path("wip"))], |_| 0, None).unwrap();
    let paths: Vec<_> = one.worktrees.iter().map(|w| w.path.as_path().to_path_buf()).collect();
    assert_eq!(paths, [path("wip")], "only what was asked for");

    let plain = repos.top.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let refused = facts::facts(&plain, &[], |_| 0, None).expect_err("not a repository");
    assert!(matches!(refused, WorktreeFailure::NotARepository { .. }));
}

/// D317, D351: a merge target git cannot answer for — `origin/HEAD` left
/// on a branch the remote renamed and a fetch pruned — leaves the other
/// target to say what is merged: the card agrees with "Remove worktree…".
#[test]
fn a_target_git_cannot_answer_for_leaves_the_others_to_say_what_is_merged() {
    let repos = repos();
    let main = &repos.main;
    let done = repos.top.join("shop-done");
    create(&new(main, "done")).unwrap();
    commit(&done, "done-file", "x");
    sh_git(main, &["merge", "-q", "--ff-only", "done"]);
    sh_git(main, &["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/master"]);
    assert_eq!(default_base(main), "origin/master", "a target that is not there");
    let facts = facts::facts(main, &[WirePath::new(&done)], |_| 0, None).unwrap();
    assert!(facts.worktrees[0].merged, "merged into the main checkout's branch");
    assert!(state(&done, Vec::new()).unwrap().merged, "as the removal says");
}

#[test]
fn branches_and_their_upstreams_are_read_as_for_each_ref_writes_them() {
    let text = "main\x001760000000\x00origin/main\x00\x00Start\n\
                feat\x001760000100\x00origin/feat\x00ahead 2, behind 3\x00Add: a, b\n\
                old\x001750000000\x00origin/old\x00gone\x00Old\n\
                local\x001760000200\x00\x00\x00\n";
    let branches = facts::parse_refs(text);
    assert_eq!(branches.len(), 4);
    assert_eq!(branches[0].upstream.as_ref().map(|u| (u.ahead, u.behind, u.gone)), Some((0, 0, false)));
    let feat = &branches[1];
    assert_eq!((feat.committed, feat.subject.as_str()), (Some(1_760_000_100), "Add: a, b"));
    assert_eq!(feat.upstream.as_ref().map(|u| (u.name.as_str(), u.ahead, u.behind)), Some(("origin/feat", 2, 3)));
    assert!(branches[2].upstream.as_ref().is_some_and(|u| u.gone));
    assert_eq!((branches[3].upstream.as_ref(), branches[3].subject.as_str()), (None, ""));
    assert_eq!(facts::parse_track("o/x".into(), "behind 4").behind, 4);
    assert_eq!(facts::parse_track("o/x".into(), "ahead 1").ahead, 1);
}

#[test]
fn git_that_does_not_answer_is_given_up_on() {
    let temp = tempfile::tempdir().unwrap();
    let env = git::quiet_env();
    let started = std::time::Instant::now();
    let said = git::output_for(temp.path(), &["-c", "alias.nap=!sleep 30", "nap"], &env, Duration::from_millis(300));
    assert_eq!(said, None);
    assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    assert!(git::output_for(temp.path(), &["--version"], &env, Duration::from_secs(5)).is_some());
}
