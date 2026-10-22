//! Agents as the list sees them, from what a program in a real pty reports
//! about itself (OSC 7501, D297): no hook, no shim, only bytes on the screen.

mod common;
use common::*;
use molf_proto::{AgentState, Call, SessionId, SessionInfo, Update};

fn agent_of(daemon: &Daemon, session: SessionId) -> Option<molf_proto::AgentInfo> {
    daemon.hub.sessions().into_iter().find(|s| s.id == session)?.agent
}

/// A shell that prints what `printf` is given once per line typed, the way an
/// agent prints its reports between screens.
fn shell(peer: &Peer) -> SessionInfo {
    peer.spawn_program(&tmp(), Some(sh()), &["-c", "while IFS= read -r line; do printf \"$line\"; done"])
}

#[test]
fn a_turn_reported_by_the_program_shows_in_the_list() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = shell(&peer);
    peer.type_line(&session, r"\033]7501;state=working:app=claude-code\007");
    assert!(until(|| agent_of(&daemon, session.id).is_some_and(|a| a.state == AgentState::Working)));
    assert_eq!(agent_of(&daemon, session.id).unwrap().name, "claude-code");

    // "Allow Bash?" in base64: what it waits for is the question itself.
    peer.type_line(&session, r"\033]7501;state=blocked:app=claude-code:kind=permission:msg=QWxsb3cgQmFzaD8=\033\\");
    assert!(until(|| agent_of(&daemon, session.id)
        .is_some_and(|a| a.state == AgentState::Waiting && a.message.as_deref() == Some("Allow Bash?") && !a.seen)));

    peer.type_line(&session, r"\033]7501;state=done:app=claude-code\007");
    assert!(until(|| agent_of(&daemon, session.id).is_some_and(|a| a.state == AgentState::Done && !a.seen)));
    peer.ok(Call::MarkSeen { session: session.id });
    assert!(until(|| agent_of(&daemon, session.id).is_some_and(|a| a.seen)));

    peer.type_line(&session, r"\033]7501;state=clear\007");
    assert!(until(|| agent_of(&daemon, session.id).is_none()));
    peer.ok(Call::Shutdown { if_idle: false });
}

#[test]
fn the_conversations_name_comes_from_claudes_title_while_it_reports() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = shell(&peer);
    // A title before any report is nobody's name.
    peer.type_line(&session, r"\033]0;Not a name\007");
    peer.type_line(&session, r"\033]7501;state=idle:app=claude-code\007\033]0;Fix the flaky test\007");
    assert!(until(|| daemon.hub.sessions().iter().any(|s| s.id == session.id && s.name == "Fix the flaky test")));
    peer.ok(Call::Shutdown { if_idle: false });
}

#[test]
fn a_prompt_ends_the_agent_but_not_a_finished_turn_nobody_saw() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = shell(&peer);
    peer.type_line(&session, r"\033]7501;state=idle:app=codex\033\\\033]133;A\007");
    assert!(until(|| agent_of(&daemon, session.id).is_none()), "a prompt after idle ends it");
    peer.type_line(&session, r"\033]7501;state=working:app=codex\033\\\033]133;A\007");
    assert!(
        until(|| agent_of(&daemon, session.id).is_some_and(|a| a.state == AgentState::Failed)),
        "a prompt while it works: it died mid-turn (D301)"
    );
    peer.ok(Call::MarkSeen { session: session.id });
    peer.type_line(&session, r"\033]133;A\007");
    assert!(until(|| agent_of(&daemon, session.id).is_none()));
    peer.type_line(&session, r"\033]7501;state=done:app=codex\033\\\033]133;A\007");
    assert!(until(|| agent_of(&daemon, session.id).is_some_and(|a| a.state == AgentState::Done)));
    peer.ok(Call::Shutdown { if_idle: false });
}

/// D300: a program's notification (OSC 9, OSC 777) stays on its session
/// until someone looks, a newer one replacing it.
#[test]
fn a_programs_notice_stays_until_seen() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = shell(&peer);
    let notice = |daemon: &Daemon| {
        daemon.hub.sessions().into_iter().find(|s| s.id == session.id).and_then(|s| s.notice).map(|n| (n.title, n.body))
    };
    peer.type_line(&session, r"\033]9;build done\007");
    assert!(until(|| notice(&daemon) == Some((String::new(), "build done".into()))));
    std::thread::sleep(std::time::Duration::from_millis(1100));
    peer.type_line(&session, r"\033]777;notify;cargo;tests passed\033\\");
    assert!(until(|| notice(&daemon) == Some(("cargo".into(), "tests passed".into()))));
    peer.ok(Call::MarkSeen { session: session.id });
    assert!(until(|| notice(&daemon).is_none()));
    peer.ok(Call::Shutdown { if_idle: false });
}

/// Notices within one second: the newest is said when the second is up,
/// not dropped — "build started" then "build done" ends on "done".
#[test]
fn the_newest_notice_within_a_second_is_said_after_it() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = shell(&peer);
    peer.call(Call::Subscribe);
    peer.type_line(&session, r"\033]9;build started\007\033]9;build done\007");
    let said = peer.wait_for(|u| match u {
        Update::SessionChanged { session: s } if s.notice.as_ref().is_some_and(|n| n.body == "build done") => Some(()),
        _ => None,
    });
    assert!(said.is_some());
    peer.ok(Call::Shutdown { if_idle: false });
}

/// D300: the client the person was at last is the one to notify; the others
/// hear so.
#[test]
fn the_last_active_client_is_the_one_to_notify() {
    let daemon = start();
    let (desk, phone) = (connect(&daemon), connect(&daemon));
    let presence =
        |peer: &Peer| peer.wait_for(|u| if let Update::Presence { notify } = u { Some(*notify) } else { None });
    desk.call(Call::Subscribe);
    phone.call(Call::Subscribe);
    assert_eq!((presence(&desk), presence(&phone)), (Some(true), Some(true)), "nobody yet: everyone");
    desk.ok(Call::Active);
    assert_eq!((presence(&desk), presence(&phone)), (Some(true), Some(false)));
    phone.ok(Call::Active);
    assert_eq!((presence(&desk), presence(&phone)), (Some(false), Some(true)));
    // The one gone is everyone only after `presence::GRACE`: its rules are
    // tested in `presence.rs`, without half a minute's wait here.
}

/// D301: a program's notification with a filtered text in it is dropped.
#[test]
fn a_filtered_notice_is_dropped() {
    let temp = temp_dir("molf-t");
    let config = temp.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("daemon.json"),
        r#"{ "terminal": { "notification_filters": ["", "Build succeeded"] } }"#,
    )
    .unwrap();
    let daemon = start_in(temp);
    let peer = connect(&daemon);
    let session = shell(&peer);
    let notice =
        |daemon: &Daemon| daemon.hub.sessions().into_iter().find(|s| s.id == session.id).and_then(|s| s.notice);
    peer.type_line(&session, r"\033]777;notify;cargo;Build succeeded\007");
    peer.type_line(&session, r"\033]9;after\007");
    assert!(until(|| notice(&daemon).is_some_and(|n| n.body == "after")));
    peer.ok(Call::Shutdown { if_idle: false });
}

/// D301: a program that reported and died without a word — no `clear`, no
/// prompt mark from a shell without integration — is a turn that failed
/// once its process is gone.
#[cfg(unix)]
#[test]
fn a_program_gone_mid_turn_without_a_prompt_mark_failed() {
    let daemon = start();
    let peer = connect(&daemon);
    // An interactive shell gives the program a process group of its own,
    // as a terminal's shell does; it prints no OSC 133.
    let session = peer.spawn_program(&tmp(), Some(sh()), &["-i"]);
    peer.type_line(&session, r#"sh -c 'printf "\033]7501;state=working:app=codex\007"; sleep 1'"#);
    assert!(until(|| agent_of(&daemon, session.id).is_some_and(|a| a.state == AgentState::Working)));
    assert!(until(|| agent_of(&daemon, session.id).is_some_and(|a| a.state == AgentState::Failed)));
    peer.ok(Call::Shutdown { if_idle: false });
}
