//! The map lives in the daemon (DM17, P29): projects, homes, names, marks.

mod common;

use common::*;
use molf_proto::*;

fn git(dir: &std::path::Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("git");
    assert!(status.success(), "git {args:?}");
}

fn projects(peer: &Peer) -> Vec<ProjectInfo> {
    match peer.call(Call::ListSessions) {
        CallResult::Sessions { map, .. } => map.projects,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_project_exists_only_because_a_person_made_it() {
    let daemon = start();
    let peer = connect(&daemon);
    let temp = tempfile::tempdir().unwrap();
    let repo = folder(temp.path(), "zeta");
    git(&repo, &["init", "-q", "-b", "main"]);
    let sub = folder(&repo, "pkg/a");
    let plain = folder(temp.path(), "alpha");

    // A session in a repository, and a cd: neither makes a project (P2).
    peer.spawn_program(&sub, Some("/bin/sh"), &[]);
    assert!(projects(&peer).is_empty());

    // The check says what the dialog will say (P1).
    let check = |path: &std::path::Path| match peer.call(Call::CheckProjectPath { path: path.display().to_string() }) {
        CallResult::PathCheck(check) => check,
        other => panic!("{other:?}"),
    };
    assert_eq!(check(&sub), PathCheck::Git { root: WirePath::new(&repo), branch: Some("main".into()) });
    assert_eq!(check(&plain), PathCheck::Folder { root: WirePath::new(&plain) });
    assert_eq!(check(&temp.path().join("nope")), PathCheck::NoFolder);

    // A subfolder of a repository registers the repository: one repository,
    // one project.
    peer.ok(Call::CreateProject { root: WirePath::new(&sub) });
    peer.ok(Call::CreateProject { root: WirePath::new(&plain) });
    let listed = projects(&peer);
    assert_eq!(listed.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), vec!["alpha", "zeta"], "by name (P4)");
    assert_eq!(listed[1].root, WirePath::new(&repo));
    assert_eq!(listed[1].branch.as_deref(), Some("main"));
    assert_ne!(listed[0].color, listed[1].color);

    assert_eq!(check(&sub), PathCheck::Exists { name: "zeta".into() });
    let inner = folder(&plain, "deep");
    assert_eq!(check(&inner), PathCheck::Inside { name: "alpha".into(), root: WirePath::new(&plain) });
    assert_eq!(peer.error(Call::CreateProject { root: WirePath::new(&inner) }).reason(), Some(RefusedReason::ProjectExists));

    // A repository of its own nested in a registered folder is another
    // object, not a subfolder of that project (D58).
    let nested = folder(&plain, "vendor/lib");
    git(&nested, &["init", "-q", "-b", "trunk"]);
    assert_eq!(check(&nested), PathCheck::Git { root: WirePath::new(&nested), branch: Some("trunk".into()) });

    peer.ok(Call::RenameProject { root: WirePath::new(&repo), name: Some("  Molf  ".into()) });
    assert_eq!(projects(&peer)[1].name, "Molf");
    peer.ok(Call::RenameProject { root: WirePath::new(&repo), name: None });
    assert_eq!(projects(&peer)[1].name, "zeta");
}

#[test]
fn a_home_is_moved_by_hand_and_removing_a_project_frees_its_sessions() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.call(Call::SubscribeSessions);
    let temp = tempfile::tempdir().unwrap();
    let project = folder(temp.path(), "proj");
    peer.ok(Call::CreateProject { root: WirePath::new(&project) });

    let session = peer.spawn_program(&project, Some("/bin/sh"), &[]);
    assert_eq!(session.home, None, "a session is free unless its source had a home (P5)");
    assert_eq!(session.name, "proj", "the folder names it until somebody else does (P10)");

    peer.ok(Call::MoveSession { session: session.id, home: Some(WirePath::new(&project)) });
    let moved = peer.wait_for(|u| match u {
        Update::SessionChanged { session } if session.home.is_some() => Some(session.clone()),
        _ => None,
    });
    assert_eq!(moved.unwrap().home, Some(WirePath::new(&project)));
    assert_eq!(
        peer.error(Call::MoveSession { session: session.id, home: Some(WirePath::from("/tmp")) }).code,
        ErrorCode::Missing,
        "only into a registered project"
    );

    peer.ok(Call::Rename { session: session.id, name: Some("build".into()) });
    peer.ok(Call::RemoveProject { root: WirePath::new(&project) });
    assert!(until(|| {
        let CallResult::Sessions { sessions, map } = peer.call(Call::ListSessions) else { return false };
        map.projects.is_empty() && sessions[0].home.is_none() && sessions[0].name == "build" && sessions[0].lifecycle.is_running()
    }));
}

#[test]
fn metadata_survives_a_new_daemon_and_the_output_does_not() {
    let daemon = start();
    let peer = connect(&daemon);
    let temp = tempfile::tempdir().unwrap();
    let project = folder(temp.path(), "kept");
    peer.ok(Call::CreateProject { root: WirePath::new(&project) });
    let session = peer.spawn_program(&project, Some("/bin/sh"), &[]);
    peer.ok(Call::Rename { session: session.id, name: Some("named by hand".into()) });
    peer.ok(Call::MoveSession { session: session.id, home: Some(WirePath::new(&project)) });
    let mut replica = peer.attach(session.id);
    peer.type_line(&session, "echo only-in-the-te''rminal");
    assert!(peer.wait_for_text(session.id, &mut replica, "only-in-the-terminal"));
    daemon.hub.flush();

    // Neither what was typed nor what was printed is anywhere on disk (D62).
    let mut files = Vec::new();
    collect(daemon.dirs.state.as_path(), &mut files);
    collect(daemon.dirs.runtime.as_path(), &mut files);
    assert!(!files.is_empty());
    for file in &files {
        let content = std::fs::read(file).unwrap_or_default();
        let text = String::from_utf8_lossy(&content);
        assert!(!text.contains("only-in-the-te"), "{} holds terminal content", file.display());
    }

    // The next daemon on the same directories: the same session, a clean
    // shell, and it says that the history is gone.
    drop(peer);
    let temp_dirs = daemon.into_temp();
    let next = start_in(temp_dirs);
    let peer = connect(&next);
    let CallResult::Sessions { sessions, map } = peer.call(Call::ListSessions) else { panic!() };
    assert_eq!(map.projects.len(), 1);
    let restored = &sessions[0];
    assert_eq!(restored.id, session.id, "the identity is kept (ST3)");
    assert_eq!(restored.name, "named by hand");
    assert_eq!(restored.home, Some(WirePath::new(&project)));
    assert!(restored.lifecycle.is_running(), "{:?}", restored.lifecycle);
    assert!(restored.history_lost);
    let replica = peer.attach(restored.id);
    assert!(!text_of(&replica).contains("only-in-the-terminal"));
}

fn collect(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, out);
        } else if path.is_file() {
            out.push(path);
        }
    }
}
