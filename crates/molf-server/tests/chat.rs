//! The chat (D292, D293) through a real daemon: a session whose agent said
//! where its transcript is, a client that shows it, lines appended to the
//! file as Claude Code appends them, a permission question and its answer.
//! No `claude` runs: the hooks are handed in as the listener would.

#![cfg(unix)]

mod common;
use std::{io::Write as _, path::Path};

use common::*;
use molf_agents::{HookEvent, Signal};
use molf_proto::{Call, CallResult, ChatItem, ChatLive, ErrorCode, SessionId, SessionInfo, Update};
use serde_json::json;

/// Shows each byte it reads: `^M` for Enter, `^[` for Esc.
const RECORDER: &str = "stty raw -echo; printf 'ready>'; exec cat -v";

fn hook(daemon: &Daemon, session: &SessionInfo, signal: Signal) {
    daemon.hub.agent_event(HookEvent {
        session: session.id.0,
        incarnation: session.incarnation,
        agent: molf_agents::Agent::Claude,
        // No pid in it: a run whose process is watched would end at once.
        run: "run".into(),
        signal,
    });
}

fn said(text: &str) -> String {
    json!({ "type": "user", "uuid": text, "message": { "role": "user", "content": text } }).to_string() + "\n"
}

fn append(path: &Path, text: &str) {
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

/// The next chat update for `session`.
fn chat(peer: &Peer, session: SessionId) -> (bool, u64, Vec<ChatItem>, ChatLive) {
    peer.wait_for(|update| match update {
        Update::Chat { session: s, reset, first, items, live } if *s == session => {
            Some((*reset, *first, items.clone(), live.clone()))
        }
        _ => None,
    })
    .expect("a chat update")
}

fn user(text: &str) -> ChatItem {
    ChatItem::User { text: text.into(), images: 0 }
}

/// D362: the effort a turn's hook says reaches whoever shows the chat, with
/// the file the conversation is read from.
#[test]
fn the_effort_of_a_turn_and_the_file_reach_the_chat() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&common::tmp(), Some(common::sh()), &["-c", RECORDER]);
    let dir = common::temp_dir("molf-chat-effort");
    let transcript = dir.path().join(".claude/projects/-srv-app/7d2e.jsonl");
    std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    append(&transcript, &said("hello"));
    hook(&daemon, &session, Signal::Started);
    hook(&daemon, &session, Signal::Conversation { id: "7d2e".into(), transcript: transcript.clone() });
    peer.ok(Call::ChatAttach { session: session.id });
    let (_, _, _, live) = chat(&peer, session.id);
    assert_eq!(live.transcript.map(|path| path.0), Some(transcript.clone()));
    assert_eq!(live.effort, None, "no turn has said it yet");

    hook(&daemon, &session, Signal::Done);
    hook(&daemon, &session, Signal::Effort { level: "xhigh".into() });
    let effort = loop {
        if let Some(effort) = chat(&peer, session.id).3.effort {
            break effort;
        }
    };
    assert_eq!(effort, "xhigh");
    peer.ok(Call::ChatDetach { session: session.id });
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

#[test]
fn a_transcript_is_shown_as_it_grows() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&common::tmp(), Some(common::sh()), &["-c", RECORDER]);
    let dir = common::temp_dir("molf-chat");
    // Under a configuration directory of the person's choosing: the hook
    // says where, nothing is guessed.
    let transcript = dir.path().join(".claude-secondary/projects/-srv-app/5c1f.jsonl");
    std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    append(&transcript, &said("an earlier message"));

    hook(&daemon, &session, Signal::Started);
    hook(&daemon, &session, Signal::Conversation { id: "5c1f".into(), transcript: transcript.clone() });
    peer.ok(Call::ChatAttach { session: session.id });
    let (reset, _, items, _) = chat(&peer, session.id);
    assert!(reset, "the first update starts the chat");
    let items = if items.is_empty() { chat(&peer, session.id).2 } else { items };
    assert_eq!(items, vec![user("an earlier message")], "what was there before the chat was opened");

    append(&transcript, &said("fix the build"));
    let (reset, first, items, _) = chat(&peer, session.id);
    assert_eq!((reset, first, items), (false, 1, vec![user("fix the build")]), "only what is new");

    // `/clear`: the same run, another file — the chat starts over.
    let next = transcript.with_file_name("9d2e.jsonl");
    append(&next, &said("a new conversation"));
    hook(&daemon, &session, Signal::Started);
    hook(&daemon, &session, Signal::Conversation { id: "9d2e".into(), transcript: next });
    let (reset, ..) = chat(&peer, session.id);
    assert!(reset);
    let items = loop {
        let (_, _, items, _) = chat(&peer, session.id);
        if !items.is_empty() {
            break items;
        }
    };
    assert_eq!(items, vec![user("a new conversation")]);

    peer.ok(Call::ChatDetach { session: session.id });
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

#[test]
fn a_question_is_answered_from_the_chat_by_its_keys() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&common::tmp(), Some(common::sh()), &["-c", RECORDER]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "ready>"));
    hook(&daemon, &session, Signal::Started);
    peer.ok(Call::ChatAttach { session: session.id });
    chat(&peer, session.id);

    hook(&daemon, &session, Signal::Waiting { what: "Bash".into() });
    hook(&daemon, &session, Signal::Asked { tool: "Bash".into(), input: json!({ "command": "rm -rf target" }) });
    let ask = loop {
        if let Some(ask) = chat(&peer, session.id).3.ask {
            break ask;
        }
    };
    assert_eq!((ask.tool.as_str(), ask.summary.as_str(), ask.answerable), ("Bash", "rm -rf target", true));

    let stale = peer.error(Call::ChatAnswer { session: session.id, ask: "ask-0".into(), allow: true });
    assert_eq!(stale.code, ErrorCode::Stale, "an answer to another question is no answer");
    peer.ok(Call::ChatAnswer { session: session.id, ask: ask.id.clone(), allow: true });
    assert!(peer.wait_for_text(session.id, &mut screen, "ready>^M"), "Allow is Enter: {}", text_of(&screen));
    assert_eq!(chat(&peer, session.id).3.ask, None, "answered, the question is gone");
    let again = peer.error(Call::ChatAnswer { session: session.id, ask: ask.id, allow: true });
    assert_eq!(again.code, ErrorCode::Stale, "and cannot be answered twice");

    // Deny is Esc; and a question answered in the terminal is gone from the
    // chat too.
    hook(&daemon, &session, Signal::Waiting { what: "Edit".into() });
    hook(&daemon, &session, Signal::Asked { tool: "Edit".into(), input: json!({ "file_path": "/a.rs" }) });
    let ask = loop {
        if let Some(ask) = chat(&peer, session.id).3.ask {
            break ask;
        }
    };
    peer.ok(Call::ChatAnswer { session: session.id, ask: ask.id, allow: false });
    assert!(peer.wait_for_text(session.id, &mut screen, "^M^["), "Deny is Esc: {}", text_of(&screen));

    hook(&daemon, &session, Signal::Waiting { what: "AskUserQuestion".into() });
    hook(&daemon, &session, Signal::Asked { tool: "AskUserQuestion".into(), input: json!({ "questions": [] }) });
    let ask = loop {
        if let Some(ask) = chat(&peer, session.id).3.ask {
            break ask;
        }
    };
    assert!(!ask.answerable, "a question with choices of its own is answered in the terminal");
    peer.client.input(session.id, session.incarnation, molf_proto::InputEvent::Text { text: "1".into() });
    assert_eq!(chat(&peer, session.id).3.ask, None);
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

#[test]
fn a_late_question_of_an_ended_run_asks_nothing() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&common::tmp(), Some(common::sh()), &["-c", RECORDER]);
    hook(&daemon, &session, Signal::Started);
    peer.ok(Call::ChatAttach { session: session.id });
    chat(&peer, session.id);
    hook(&daemon, &session, Signal::Ended);
    hook(&daemon, &session, Signal::Asked { tool: "Bash".into(), input: json!({}) });
    let error = peer.error(Call::ChatAnswer { session: session.id, ask: "ask-1".into(), allow: true });
    assert_eq!(error.code, ErrorCode::Stale);
    assert!(matches!(peer.call(Call::ChatAttach { session: SessionId(1) }), CallResult::Error(_)));
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}
