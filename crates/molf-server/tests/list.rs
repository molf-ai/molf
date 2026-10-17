//! The list lives in the daemon (DM6, S3, S4): names, order and pins, for as
//! long as the daemon runs (DM13).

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
    peer.call(Call::Subscribe);
    let temp = tempfile::tempdir().unwrap();
    let project = folder(temp.path(), "proj");
    let session = peer.spawn_program(&project, Some(common::sh()), &[]);
    assert_eq!(session.name, "proj");

    peer.ok(Call::Rename { session: session.id, name: Some("  build  ".into()) });
    assert!(until(|| sessions(&peer)[0].name == "build"));
    peer.ok(Call::Rename { session: session.id, name: None });
    assert!(until(|| sessions(&peer)[0].name == "proj"), "Reset name gives the folder back");
}

/// S4: the folder name is live — it follows `cd` once the shell reports it.
#[test]
fn the_folder_name_follows_cd() {
    let poll = std::time::Duration::from_millis(200);
    let daemon = start_timed(molf_server::Timing { proc_poll: poll, ..Default::default() });
    let peer = connect(&daemon);
    peer.call(Call::Subscribe);
    let temp = tempfile::tempdir().unwrap();
    let (first, second) = (folder(temp.path(), "first"), folder(temp.path(), "second"));
    let session = peer.spawn_program(&first, Some(common::sh()), &[]);
    // A shell without integration: the daemon reads the folder from the
    // kernel, twice, before it believes it (T14).
    peer.type_line(&session, &format!("cd {}", common::sh_path(&second)));
    assert!(until(|| sessions(&peer)[0].name == "second"), "{:?}", sessions(&peer)[0]);

    peer.ok(Call::Rename { session: session.id, name: Some("mine".into()) });
    peer.type_line(&session, &format!("cd {}", common::sh_path(&first)));
    // Two equal readings are what the daemon believes; five polls are past
    // any lag it is allowed.
    std::thread::sleep(poll * 5);
    assert_eq!(sessions(&peer)[0].name, "mine", "a name a person gave is not taken by cd");
}

#[test]
fn the_order_is_creation() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.call(Call::Subscribe);
    let ids: Vec<SessionId> = (0..3).map(|_| peer.spawn_program(&common::tmp(), Some(common::sh()), &[]).id).collect();
    assert_eq!(sessions(&peer).iter().map(|s| s.id).collect::<Vec<_>>(), ids);
    assert_eq!(peer.error(Call::SetPinned { session: SessionId(7), pinned: true }).code, ErrorCode::NoSuchSession);
}

/// D115, D233: a pin is the session's flag, told to every client; the
/// daemon's list stays in creation order — where a row stands, the line
/// between the sections included, is its client's (D210).
#[test]
fn a_pin_is_a_flag_and_moves_no_row() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.call(Call::Subscribe);
    let ids: Vec<SessionId> = (0..3).map(|_| peer.spawn_program(&common::tmp(), Some(common::sh()), &[]).id).collect();
    let order = |peer: &Peer| sessions(peer).iter().map(|s| (s.id, s.pinned)).collect::<Vec<_>>();

    peer.ok(Call::SetPinned { session: ids[2], pinned: true });
    let changed = peer.wait_for(|u| match u {
        Update::SessionChanged { session } if session.id == ids[2] => Some(session.pinned),
        _ => None,
    });
    assert_eq!(changed, Some(true));
    assert_eq!(order(&peer), vec![(ids[0], false), (ids[1], false), (ids[2], true)]);
    peer.ok(Call::SetPinned { session: ids[1], pinned: true });
    peer.ok(Call::SetPinned { session: ids[1], pinned: false });
    assert_eq!(order(&peer), vec![(ids[0], false), (ids[1], false), (ids[2], true)]);
    // A new session: at the end.
    let fourth = peer.spawn_program(&common::tmp(), Some(common::sh()), &[]).id;
    assert_eq!(sessions(&peer).last().map(|s| s.id), Some(fourth));
}

/// On Windows the folder comes from the shell's integration: PowerShell's
/// `Set-Location` moves no folder of the process, and `cmd`'s `cd` is read
/// from its prompt as well (OSC 9;9).
#[cfg(windows)]
#[test]
fn powershell_and_cmd_tell_their_folder() {
    // The default is PowerShell 7 where it is installed; Windows PowerShell
    // 5.1 is on every Windows and takes the same script.
    for shell in [None, Some("powershell.exe"), Some("cmd.exe")] {
        let temp = common::temp_dir("molf-t");
        if let Some(shell) = shell {
            let config = temp.path().join("config");
            std::fs::create_dir_all(&config).unwrap();
            std::fs::write(config.join("daemon.json"), format!(r#"{{ "terminal": {{ "shell": "{shell}" }} }}"#))
                .unwrap();
        }
        let daemon = common::start_in(temp);
        let peer = connect(&daemon);
        peer.call(Call::Subscribe);
        let places = tempfile::tempdir().unwrap();
        let (first, second) = (folder(places.path(), "first"), folder(places.path(), "second"));
        // The session's shell: PowerShell 7 by default, or the one set.
        let session = peer.spawn(&first);
        let go = match shell {
            Some("cmd.exe") => format!("cd /d \"{}\"", second.display()),
            _ => format!("Set-Location '{}'", second.display()),
        };
        peer.type_line(&session, &go);
        assert!(until(|| sessions(&peer)[0].name == "second"), "{shell:?}: {:?}", sessions(&peer)[0]);
    }
}
