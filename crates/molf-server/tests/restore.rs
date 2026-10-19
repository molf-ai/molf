//! Sessions outlive the daemon (D296): stopped and started again on the
//! same directories, a daemon brings back every session the person did not
//! close — in its folder, under its id, name and pin, and Claude Code with
//! its conversation on its account — against the stand-in `claude`.

#![cfg(unix)]

mod common;

use std::path::Path;

use common::{claude::*, *};
use molf_agents::{HookEvent, Signal};
use molf_proto::*;

/// Stops the daemon as `molf --stop` or an update does, and starts the
/// next one on the same directories.
fn restart(daemon: Daemon, peer: Peer) -> (Daemon, std::path::PathBuf) {
    peer.ok(Call::Shutdown);
    assert!(until(|| daemon.hub.has_left()), "the daemon left");
    drop(peer);
    start_at_home_in(daemon.into_temp())
}

fn sessions(peer: &Peer) -> Vec<SessionInfo> {
    let CallResult::Sessions { sessions } = peer.call(Call::ListSessions) else { panic!() };
    sessions
}

fn kept_file(daemon: &Daemon) -> String {
    std::fs::read_to_string(daemon.dirs.state.join("sessions.json")).unwrap_or_default()
}

#[test]
fn a_shell_comes_back_in_its_folder_under_its_name_and_a_closed_one_does_not() {
    let (daemon, _) = start_at_home();
    let peer = connect(&daemon);
    let root = daemon._temp.path().to_path_buf();
    let (project, other) = (folder(&root, "project"), folder(&root, "other"));
    let kept = peer.spawn_program(&project, Some(sh()), &[]);
    let closed = peer.spawn_program(&other, Some(sh()), &[]);
    peer.ok(Call::Rename { session: kept.id, name: Some("build".into()) });
    peer.ok(Call::SetPinned { session: kept.id, pinned: true });
    peer.ok(Call::Kill { session: closed.id, incarnation: closed.incarnation, if_idle: false });
    assert!(until(|| kept_file(&daemon).contains("\"build\"") && !kept_file(&daemon).contains("other")));

    let (next, _) = restart(daemon, peer);
    let peer = connect(&next);
    let back = sessions(&peer);
    assert_eq!(back.len(), 1, "{back:?}");
    assert_eq!((back[0].id, back[0].name.as_str(), back[0].pinned), (kept.id, "build", true));
    assert_eq!(back[0].cwd.as_path(), project);
    assert_eq!(back[0].incarnation, 1, "a new process");
    // It works: a shell, typed into.
    let mut replica = peer.attach(kept.id);
    peer.type_line(&back[0], "echo back-$((40+2))");
    assert!(peer.wait_for_text(kept.id, &mut replica, "back-42"), "{}", text_of(&replica));
}

#[test]
fn claude_comes_back_with_its_conversation_on_its_account() {
    let (daemon, home) = start_at_home();
    let peer = connect(&daemon);
    let root = daemon._temp.path().to_path_buf();
    let (bin, reports) = (root.join("fake bin"), root.join("reports"));
    stand_in(&bin, &reports);
    shims_for(&daemon, &bin);
    let project = folder(&root, "project");
    let shell = shell_in_front(&bin, &daemon.dirs.shim_dir());
    let session = peer.spawn_program(&project, Some(shell.to_str().unwrap()), &[]);
    peer.type_line(&session, "claude --model opus 'fix it'");
    assert!(until(|| launches(&reports).len() == 1), "the stand-in never started");
    let (pid, _) = launches(&reports).remove(0);

    // Its `SessionStart`: a conversation of the second account.
    let transcript = home.join(".claude-secondary/projects/-project").join(format!("{ID}.jsonl"));
    std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    std::fs::write(&transcript, "{}\n").unwrap();
    for signal in [Signal::Started, Signal::Conversation { id: ID.into(), transcript }, Signal::Done] {
        daemon.hub.agent_event(HookEvent {
            session: session.id.0,
            incarnation: session.incarnation,
            agent: molf_agents::Agent::Claude,
            run: format!("{pid}-1"),
            signal,
        });
    }
    assert!(until(|| kept_file(&daemon).contains(ID)), "{}", kept_file(&daemon));

    let (next, _) = restart(daemon, peer);
    let peer = connect(&next);
    assert_eq!(sessions(&peer).iter().map(|s| s.id).collect::<Vec<_>>(), [session.id]);
    assert!(until(|| launches(&reports).len() == 2), "Claude Code never came back: {:?}", launches(&reports));
    let (_, report) = launches(&reports).into_iter().find(|(p, _)| *p != pid).unwrap();
    assert_eq!(report[0], format!("config={}", home.join(".claude-secondary").display()));
    let words = words(&report);
    let resumed = words.iter().position(|w| *w == "--resume").expect("resumed");
    assert_eq!(words[resumed..], ["--resume", ID, "--model", "opus"], "the prompt is not sent again: {words:?}");
}

/// DM13 as it was, with `terminal.restore` off: the next daemon starts with
/// none, and nothing is written down.
#[test]
fn with_restore_off_the_next_daemon_starts_with_none() {
    let (daemon, _) = start_at_home();
    std::fs::create_dir_all(&daemon.dirs.config).unwrap();
    std::fs::write(daemon.dirs.daemon_file(), r#"{ "terminal": { "restore": false } }"#).unwrap();
    let peer = connect(&daemon);
    peer.spawn_program(&tmp(), Some(sh()), &[]);
    let (next, _) = restart(daemon, peer);
    let peer = connect(&next);
    assert!(sessions(&peer).is_empty());
    assert!(until(|| !kept_file(&next).contains("\"id\"")), "and the next stop has nothing to keep");
}

#[test]
fn a_folder_that_is_gone_is_home() {
    let (daemon, home) = start_at_home();
    let peer = connect(&daemon);
    let gone = folder(daemon._temp.path(), "gone");
    peer.spawn_program(&gone, Some(sh()), &[]);
    assert!(until(|| kept_file(&daemon).contains("gone")));
    std::fs::remove_dir(&gone).unwrap();
    let (next, _) = restart(daemon, peer);
    let back = sessions(&connect(&next));
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].cwd.as_path(), Path::new(&home));
}

#[test]
fn pending_messages_and_their_ids_survive_a_daemon_restart() {
    let (daemon, _) = start_at_home();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&tmp(), Some(sh()), &[]);
    let mut ids = Vec::new();
    for text in ["first\nmessage", "second message"] {
        let CallResult::Enqueued { id } = peer.call(Call::Enqueue {
            session: session.id,
            incarnation: session.incarnation,
            text: text.into(),
            attachments: Vec::new(),
        }) else {
            panic!()
        };
        ids.push(id);
    }
    let (next, _) = restart(daemon, peer);
    let peer = connect(&next);
    let restored = sessions(&peer).remove(0);
    assert_eq!(restored.queued.iter().map(|m| m.id).collect::<Vec<_>>(), ids);
    assert_eq!(restored.queued[0].preview, "first message");
    assert!(kept_file(&next).contains("first\\nmessage"), "the full text survives, not just its preview");
    peer.ok(Call::Dequeue { session: restored.id, id: ids[0] });
    let CallResult::Enqueued { id } = peer.call(Call::Enqueue {
        session: restored.id,
        incarnation: restored.incarnation,
        text: "third".into(),
        attachments: Vec::new(),
    }) else {
        panic!()
    };
    assert!(id > ids[1], "an old ID cannot cancel a new message");
}

#[test]
fn restored_upload_attachments_stay_queued_as_failed_when_the_runtime_files_are_cleared() {
    let (daemon, _) = start_at_home();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&tmp(), Some(sh()), &[]);
    let CallResult::Uploaded { path } = peer.call(Call::Upload(Upload {
        session: session.id,
        upload: 1,
        name: "pic.png".into(),
        size: 4,
        offset: 0,
        bytes: b"test".to_vec(),
    })) else {
        panic!()
    };
    let attachments = vec![Attachment { at: 0, path: path.clone() }];
    let CallResult::Enqueued { id } = peer.call(Call::Enqueue {
        session: session.id,
        incarnation: session.incarnation,
        text: "picture".into(),
        attachments: attachments.clone(),
    }) else {
        panic!()
    };
    let (next, _) = restart(daemon, peer);
    let peer = connect(&next);
    let restored = sessions(&peer).remove(0);
    assert_eq!(restored.queued, [QueuedMessage { id, preview: "picture".into(), delivery_failed: true }]);
    assert!(!path.as_path().exists());
    assert!(until(|| {
        serde_json::from_str::<serde_json::Value>(&kept_file(&next))
            .is_ok_and(|kept| kept["sessions"][0]["queue"]["items"][0]["delivery_failed"] == true)
    }));
    let kept: serde_json::Value = serde_json::from_str(&kept_file(&next)).unwrap();
    assert_eq!(kept["sessions"][0]["queue"]["items"][0]["attachments"], serde_json::to_value(attachments).unwrap());
    peer.ok(Call::Dequeue { session: restored.id, id });
}
