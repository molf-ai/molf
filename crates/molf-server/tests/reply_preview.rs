//! Last replies are hook-driven session state, without opening the chat (D423).
#![cfg(unix)]
mod common;
use common::*;
use molf_agents::{Agent, HookEvent, Signal};
use molf_proto::{Call, CallResult};

#[test]
fn stop_and_needs_you_read_once_and_a_new_turn_clears_the_preview() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&tmp(), Some(sh()), &[]);
    let transcript = daemon._temp.path().join("reply.jsonl");
    std::fs::write(&transcript, include_bytes!("fixtures/claude-transcript-2.1.295.jsonl")).unwrap();
    let hook = |signal| {
        daemon.hub.agent_event(HookEvent {
            session: session.id.0,
            incarnation: session.incarnation,
            agent: Agent::Claude,
            run: "preview-run".into(),
            signal,
        })
    };
    let preview = || {
        let CallResult::Sessions { sessions } = peer.call(Call::ListSessions) else { panic!() };
        sessions.into_iter().find(|s| s.id == session.id).unwrap().last_reply
    };
    hook(Signal::Started);
    hook(Signal::Conversation { id: "conversation".into(), transcript: transcript.clone() });
    hook(Signal::Prompt { text: "fix it".into() });
    assert_eq!(preview(), None);
    hook(Signal::Done);
    assert_eq!(preview().as_deref(), Some("Fixed. An empty input now parses to an empty list:"));
    std::fs::write(&transcript, "{\"type\":\"assistant\",\"message\":{\"content\":\"## Need **permission**\"}}\n")
        .unwrap();
    hook(Signal::Done);
    assert_eq!(
        preview().as_deref(),
        Some("Fixed. An empty input now parses to an empty list:"),
        "a repeated hook does not reread the file"
    );
    hook(Signal::Prompt { text: "next".into() });
    assert_eq!(preview(), None);
    hook(Signal::Waiting { what: "Bash".into() });
    assert_eq!(preview().as_deref(), Some("Need permission"));
    hook(Signal::Working);
    assert_eq!(preview(), None);
}
