//! The list lives in the daemon (DM6, DM12, DM13, S3, S4): names, order, and
//! what comes back after a new daemon.

mod common;

use common::*;
use molf_proto::*;

fn sessions(peer: &Peer) -> Vec<SessionInfo> {
    match peer.call(Call::ListSessions) {
        CallResult::Sessions { sessions } => sessions,
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_folder_names_a_session_until_a_person_does() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.call(Call::SubscribeSessions);
    let temp = tempfile::tempdir().unwrap();
    let project = folder(temp.path(), "proj");
    let session = peer.spawn_program(&project, Some("/bin/sh"), &[]);
    assert_eq!(session.name, "proj");

    peer.ok(Call::Rename { session: session.id, name: Some("  build  ".into()) });
    assert!(until(|| sessions(&peer)[0].name == "build"));
    peer.ok(Call::Rename { session: session.id, name: None });
    assert!(until(|| sessions(&peer)[0].name == "proj"), "Reset name gives the folder back");
}

/// S4: the folder name is live — it follows `cd` once the shell reports it.
#[test]
fn the_folder_name_follows_cd() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.call(Call::SubscribeSessions);
    let temp = tempfile::tempdir().unwrap();
    let (first, second) = (folder(temp.path(), "first"), folder(temp.path(), "second"));
    let session = peer.spawn_program(&first, Some("/bin/sh"), &[]);
    // A shell without integration: the daemon reads the folder from the
    // kernel, twice, before it believes it (T14).
    peer.type_line(&session, &format!("cd {}", second.display()));
    assert!(until(|| sessions(&peer)[0].name == "second"), "{:?}", sessions(&peer)[0]);

    peer.ok(Call::Rename { session: session.id, name: Some("mine".into()) });
    peer.type_line(&session, &format!("cd {}", first.display()));
    std::thread::sleep(std::time::Duration::from_secs(5));
    assert_eq!(sessions(&peer)[0].name, "mine", "a name a person gave is not taken by cd");
}

#[test]
fn the_order_is_creation_then_the_persons() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.call(Call::SubscribeSessions);
    let ids: Vec<SessionId> =
        (0..3).map(|_| peer.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]).id).collect();
    assert_eq!(sessions(&peer).iter().map(|s| s.id).collect::<Vec<_>>(), ids);

    peer.ok(Call::ReorderSession { session: ids[2], index: 0, pinned: false });
    let order = peer.wait_for(|u| match u {
        Update::SessionsReordered { order } => Some(order.clone()),
        _ => None,
    });
    assert_eq!(order, Some(vec![ids[2], ids[0], ids[1]]));
    assert_eq!(sessions(&peer).iter().map(|s| s.id).collect::<Vec<_>>(), vec![ids[2], ids[0], ids[1]]);
    // Past the end is the end.
    peer.ok(Call::ReorderSession { session: ids[2], index: 99, pinned: false });
    assert_eq!(sessions(&peer).iter().map(|s| s.id).collect::<Vec<_>>(), vec![ids[0], ids[1], ids[2]]);
    assert_eq!(
        peer.error(Call::ReorderSession { session: SessionId(7), index: 0, pinned: false }).code,
        ErrorCode::NoSuchSession
    );
}

/// D115: pinned sessions head the list, whatever index a move names, and
/// the pin outlives the daemon.
#[test]
fn pinned_sessions_come_first_and_stay_pinned() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.call(Call::SubscribeSessions);
    let ids: Vec<SessionId> =
        (0..3).map(|_| peer.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]).id).collect();
    let order = |peer: &Peer| sessions(peer).iter().map(|s| (s.id, s.pinned)).collect::<Vec<_>>();

    // Pinned where it stood: it goes up to the boundary, and says so.
    peer.ok(Call::ReorderSession { session: ids[2], index: 2, pinned: true });
    let changed = peer.wait_for(|u| match u {
        Update::SessionChanged { session } if session.id == ids[2] => Some(session.pinned),
        _ => None,
    });
    assert_eq!(changed, Some(true));
    assert_eq!(order(&peer), vec![(ids[2], true), (ids[0], false), (ids[1], false)]);
    // An unpinned one asked to go above it stops below it.
    peer.ok(Call::ReorderSession { session: ids[1], index: 0, pinned: false });
    assert_eq!(order(&peer), vec![(ids[2], true), (ids[1], false), (ids[0], false)]);
    // A new session joins the unpinned ones.
    let fourth = peer.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]).id;
    assert_eq!(sessions(&peer).last().map(|s| s.id), Some(fourth));

    daemon.hub.flush();
    drop(peer);
    let next = start_in(daemon.into_temp());
    let peer = connect(&next);
    assert_eq!(order(&peer), vec![(ids[2], true), (ids[1], false), (ids[0], false), (fourth, false)]);
}

/// DM13: a new daemon brings every session back with its id, folder, name and
/// place in the list, as a clean shell — and the output is nowhere on disk.
#[test]
fn metadata_survives_a_new_daemon_and_the_output_does_not() {
    let daemon = start();
    let peer = connect(&daemon);
    let temp = tempfile::tempdir().unwrap();
    let (kept, other) = (folder(temp.path(), "kept"), folder(temp.path(), "other"));
    let first = peer.spawn_program(&other, Some("/bin/sh"), &[]);
    let session = peer.spawn_program(&kept, Some("/bin/sh"), &[]);
    peer.ok(Call::Rename { session: session.id, name: Some("named by hand".into()) });
    peer.ok(Call::ReorderSession { session: session.id, index: 0, pinned: false });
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

    drop(peer);
    let temp_dirs = daemon.into_temp();
    let next = start_in(temp_dirs);
    let peer = connect(&next);
    let restored = sessions(&peer);
    assert_eq!(restored.iter().map(|s| s.id).collect::<Vec<_>>(), vec![session.id, first.id], "ids and order kept");
    assert_eq!(restored[0].name, "named by hand");
    assert_eq!(restored[0].cwd, WirePath::new(std::fs::canonicalize(&kept).unwrap()));
    assert!(restored[0].lifecycle.is_running(), "{:?}", restored[0].lifecycle);
    assert!(restored[0].history_lost, "the lost output is said, not hidden");
    let replica = peer.attach(restored[0].id);
    assert!(!text_of(&replica).contains("only-in-the-terminal"));
}

/// DM13: a folder that is gone is never replaced by another; the session waits
/// for Retry or another folder.
#[test]
fn a_restored_session_whose_folder_is_gone_waits_for_another() {
    let daemon = start();
    let peer = connect(&daemon);
    let temp = tempfile::tempdir().unwrap();
    let doomed = folder(temp.path(), "doomed");
    let session = peer.spawn_program(&doomed, Some("/bin/sh"), &[]);
    daemon.hub.flush();
    drop(peer);
    let temp_dirs = daemon.into_temp();
    // The daemon is gone; its sessions with it. The folder goes too.
    std::fs::remove_dir_all(&doomed).unwrap();

    let next = start_in(temp_dirs);
    let peer = connect(&next);
    let restored = sessions(&peer);
    assert_eq!(restored[0].id, session.id);
    assert_eq!(restored[0].lifecycle, Lifecycle::MissingCwd);
    assert_eq!(
        peer.error(Call::RestartSession { session: session.id, incarnation: restored[0].incarnation, cwd: None }).code,
        ErrorCode::Missing,
        "Retry into a folder that is still gone"
    );
    let chosen = folder(temp.path(), "chosen");
    let CallResult::Spawned { session: running } = peer.call(Call::RestartSession {
        session: session.id,
        incarnation: restored[0].incarnation,
        cwd: Some(WirePath::new(&chosen)),
    }) else {
        panic!("Choose folder did not start the session")
    };
    assert!(running.lifecycle.is_running());
    assert_eq!(running.name, "chosen");
    assert_eq!(
        peer.error(Call::RestartSession { session: session.id, incarnation: running.incarnation, cwd: None }).reason(),
        Some(RefusedReason::SessionRunning)
    );
}

/// A11: a folder whose name is not UTF-8 is written down byte for byte: it
/// neither costs every other session its state nor comes back as a folder
/// that does not exist. Linux only: APFS refuses to make such a folder
/// (`EILSEQ`), so on macOS there is none to survive.
#[cfg(target_os = "linux")]
#[test]
fn a_folder_that_is_not_utf8_survives_a_new_daemon() {
    use std::os::unix::ffi::OsStrExt;

    let daemon = start();
    let peer = connect(&daemon);
    let temp = tempfile::tempdir().unwrap();
    let odd = temp.path().join(std::ffi::OsStr::from_bytes(b"caf\xe9"));
    std::fs::create_dir(&odd).unwrap();
    let odd = std::fs::canonicalize(odd).unwrap();
    let plain = folder(temp.path(), "plain");
    let first = peer.spawn_program(&odd, Some("/bin/sh"), &[]);
    let second = peer.spawn_program(&plain, Some("/bin/sh"), &[]);
    daemon.hub.flush();
    drop(peer);

    let next = start_in(daemon.into_temp());
    let peer = connect(&next);
    let restored = sessions(&peer);
    assert_eq!(restored.iter().map(|s| s.id).collect::<Vec<_>>(), vec![first.id, second.id]);
    assert_eq!(restored[0].cwd, WirePath::new(&odd));
    assert!(restored[0].lifecycle.is_running(), "{:?}", restored[0].lifecycle);
}

/// ST8: a state file that cannot be read is kept as evidence, and the window
/// hears of it — at subscribing, as data it puts into words itself.
#[test]
fn an_unreadable_state_file_is_told_to_the_window() {
    let temp = tempfile::Builder::new().prefix("molf-t").tempdir_in("/tmp").unwrap();
    let dirs = molf_platform::Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    let path = dirs.daemon_state_file();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "not json").unwrap();

    let daemon = start_in(temp);
    let peer = connect(&daemon);
    peer.call(Call::SubscribeSessions);
    let problems = peer.wait_for(|u| match u {
        Update::Problems { problems } => Some(problems.clone()),
        _ => None,
    });
    let Some([DaemonProblem::StateSetAside { kept_as, detail }]) = problems.as_deref() else { panic!("{problems:?}") };
    assert_eq!(std::fs::read_to_string(kept_as.as_path()).unwrap(), "not json");
    assert!(!detail.is_empty());
}

/// A state file that stops being written is told to the window, and so is
/// the end of it.
#[test]
fn a_failing_write_and_its_recovery_are_told_to_the_window() {
    use std::os::unix::fs::PermissionsExt;

    let daemon = start();
    let peer = connect(&daemon);
    peer.call(Call::SubscribeSessions);
    let problems = |peer: &Peer| {
        peer.wait_for(|u| match u {
            Update::Problems { problems } => Some(problems.clone()),
            _ => None,
        })
    };
    assert_eq!(problems(&peer), Some(vec![]), "nothing wrong at first");
    let first = peer.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
    daemon.hub.flush();

    let dir = daemon.dirs.daemon_state_file().parent().unwrap().to_path_buf();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    if std::fs::File::create(dir.join("probe")).is_ok() {
        return; // root: the directory is writable whatever its mode
    }
    peer.ok(Call::Rename { session: first.id, name: Some("unsaved".into()) });
    daemon.hub.flush();
    let failed = problems(&peer);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(matches!(failed.as_deref(), Some([DaemonProblem::StateNotWritten { .. }])), "{failed:?}");

    peer.ok(Call::Rename { session: first.id, name: Some("saved".into()) });
    daemon.hub.flush();
    assert_eq!(problems(&peer), Some(vec![]), "a write that works again clears it");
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
