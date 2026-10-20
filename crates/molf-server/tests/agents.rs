//! Agents as the list sees them, from what a program in a real pty reports
//! about itself (OSC 7501, D297): no hook, no shim, only bytes on the screen.

mod common;
use common::*;
use molf_proto::{AgentState, Call, SessionId, SessionInfo};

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
    peer.ok(Call::Shutdown);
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
    peer.ok(Call::Shutdown);
}

#[test]
fn a_prompt_ends_the_agent_but_not_a_finished_turn_nobody_saw() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = shell(&peer);
    peer.type_line(&session, r"\033]7501;state=working:app=codex\033\\\033]133;A\007");
    assert!(until(|| agent_of(&daemon, session.id).is_none()), "a prompt after working ends it");
    peer.type_line(&session, r"\033]7501;state=done:app=codex\033\\\033]133;A\007");
    assert!(until(|| agent_of(&daemon, session.id).is_some_and(|a| a.state == AgentState::Done)));
    peer.ok(Call::Shutdown);
}
