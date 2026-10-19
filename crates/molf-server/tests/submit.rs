//! `Submit` (D291): a message goes into the program as one paste and then
//! Enter, both by the daemon, in the order the messages came — the program
//! here is `cat -v` behind a raw tty that asked for bracketed paste, so what
//! it shows is every byte it was sent.

#![cfg(unix)]

mod common;
use std::time::Duration;

use common::*;
use molf_agents::{HookEvent, Signal};
use molf_proto::{Call, CallResult, ErrorCode, RefusedReason, SessionInfo};

/// Shows each byte it reads: `^[[200~` and `^[[201~` around a bracketed
/// paste, `^M` for Enter.
const RECORDER: &str = "stty raw -echo; printf '\\033[?2004hready>'; exec cat -v";

fn submit(peer: &Peer, session: &SessionInfo, text: &str) -> CallResult {
    peer.call(Call::Submit {
        session: session.id,
        incarnation: session.incarnation,
        text: text.into(),
        attachments: Vec::new(),
    })
}

#[test]
fn a_message_is_one_paste_and_then_enter() {
    let daemon = start_timed(molf_server::Timing { submit_settle: Duration::from_millis(50), ..Default::default() });
    let peer = connect(&daemon);
    let session = peer.spawn_program(&common::tmp(), Some(common::sh()), &["-c", RECORDER]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "ready>"), "{}", text_of(&screen));

    assert!(matches!(submit(&peer, &session, "fix the build"), CallResult::Ok));
    assert!(
        peer.wait_for_text(session.id, &mut screen, "^[[200~fix the build^[[201~^M"),
        "the Enter follows the paste's end: {}",
        text_of(&screen)
    );
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

/// Two messages sent at once arrive one after the other, each whole with
/// its Enter: the second waits for the first one's Enter.
#[test]
fn messages_keep_their_order_and_their_enters() {
    let daemon = start_timed(molf_server::Timing { submit_settle: Duration::from_millis(50), ..Default::default() });
    let peer = connect(&daemon);
    let session = peer.spawn_program(&common::tmp(), Some(common::sh()), &["-c", RECORDER]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "ready>"));

    // Both on the wire before either is answered.
    let (answers, answered) = std::sync::mpsc::channel();
    for text in ["one", "two"] {
        let answers = answers.clone();
        let call = Call::Submit {
            session: session.id,
            incarnation: session.incarnation,
            text: text.into(),
            attachments: Vec::new(),
        };
        peer.client.request_with(call, move |result| drop(answers.send(result)));
    }
    for _ in 0..2 {
        assert!(matches!(answered.recv_timeout(WAIT), Ok(CallResult::Ok)));
    }
    assert!(
        peer.wait_for_text(session.id, &mut screen, "^[[200~one^[[201~^M^[[200~two^[[201~^M"),
        "{}",
        text_of(&screen)
    );
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

/// An agent that waits for the person would take the message's Enter for
/// its answer: the message is refused, and nothing reaches the program.
#[test]
fn a_message_to_an_agent_that_asks_is_refused() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&common::tmp(), Some(common::sh()), &["-c", RECORDER]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "ready>"));
    let event = |signal| HookEvent {
        session: session.id.0,
        incarnation: session.incarnation,
        agent: molf_agents::Agent::Claude,
        // No pid in it: a run whose process is watched would end at once.
        run: "run".into(),
        signal,
    };
    daemon.hub.agent_event(event(Signal::Started));
    daemon.hub.agent_event(event(Signal::Waiting { what: "Bash".into() }));

    let CallResult::Error(error) = submit(&peer, &session, "go on") else { panic!("taken while asking") };
    assert_eq!(error.reason(), Some(RefusedReason::AgentAsking));

    // Answered — it works again.
    daemon.hub.agent_event(event(Signal::Working));
    assert!(matches!(submit(&peer, &session, "go on"), CallResult::Ok));
    assert!(peer.wait_for_text(session.id, &mut screen, "go on^[[201~^M"), "{}", text_of(&screen));
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

#[test]
fn a_message_for_a_replaced_process_is_refused() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&common::tmp(), Some(common::sh()), &["-c", RECORDER]);
    let error = peer.error(Call::Submit {
        session: session.id,
        incarnation: session.incarnation + 1,
        text: "late".into(),
        attachments: Vec::new(),
    });
    assert_eq!(error.code, ErrorCode::StaleIncarnation);
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

fn enqueue(peer: &Peer, session: &SessionInfo, text: &str) -> u64 {
    match peer.call(Call::Enqueue {
        session: session.id,
        incarnation: session.incarnation,
        text: text.into(),
        attachments: Vec::new(),
    }) {
        CallResult::Enqueued { id } => id,
        other => panic!("{other:?}"),
    }
}

fn queued(peer: &Peer, session: &SessionInfo) -> Vec<molf_proto::QueuedMessage> {
    let CallResult::Sessions { sessions } = peer.call(Call::ListSessions) else { panic!() };
    sessions.into_iter().find(|s| s.id == session.id).unwrap().queued
}

#[test]
fn queued_messages_wait_for_idle_and_one_turn_each_in_order() {
    let daemon = start_timed(molf_server::Timing { submit_settle: Duration::from_millis(30), ..Default::default() });
    let peer = connect(&daemon);
    let session = peer.spawn_program(&tmp(), Some(sh()), &["-c", RECORDER]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "ready>"));
    let hook = |signal| {
        daemon.hub.agent_event(HookEvent {
            session: session.id.0,
            incarnation: session.incarnation,
            agent: molf_agents::Agent::Claude,
            run: "queue-run".into(),
            signal,
        })
    };
    hook(Signal::Started);
    hook(Signal::Working);
    let first = enqueue(&peer, &session, "first");
    let second = enqueue(&peer, &session, "second");
    let third = enqueue(&peer, &session, "cancelled");
    peer.ok(Call::Dequeue { session: session.id, id: third });
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(queued(&peer, &session).iter().map(|m| m.id).collect::<Vec<_>>(), [first, second]);
    hook(Signal::Waiting { what: "Bash".into() });
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(queued(&peer, &session).len(), 2, "permission waiting must hold both");
    hook(Signal::Working);
    hook(Signal::Done);
    assert!(peer.wait_for_text(session.id, &mut screen, "first^[[201~^M"));
    assert!(until(|| queued(&peer, &session).len() == 1));
    hook(Signal::Done);
    hook(Signal::Idle);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(queued(&peer, &session)[0].id, second, "duplicate idle hooks do not drain a second turn");
    hook(Signal::Working);
    hook(Signal::Done);
    assert!(peer.wait_for_text(session.id, &mut screen, "first^[[201~^M^[[200~second^[[201~^M"));
    assert!(until(|| queued(&peer, &session).is_empty()));
}

#[test]
fn an_agent_exit_keeps_the_queue_and_a_new_run_can_deliver_it() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&tmp(), Some(sh()), &["-c", RECORDER]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "ready>"));
    let hook = |run: &str, signal| {
        daemon.hub.agent_event(HookEvent {
            session: session.id.0,
            incarnation: session.incarnation,
            agent: molf_agents::Agent::Claude,
            run: run.into(),
            signal,
        })
    };
    hook("first", Signal::Started);
    hook("first", Signal::Working);
    let id = enqueue(&peer, &session, "after exit");
    hook("first", Signal::Ended);
    hook("first", Signal::Done);
    assert_eq!(queued(&peer, &session)[0].id, id);
    hook("next", Signal::Started);
    assert!(peer.wait_for_text(session.id, &mut screen, "after exit^[[201~^M"));
    assert!(until(|| queued(&peer, &session).is_empty()));
}

#[test]
fn permission_arriving_during_settle_does_not_get_an_enter_or_an_automatic_retry() {
    let daemon = start_timed(molf_server::Timing { submit_settle: Duration::from_millis(700), ..Default::default() });
    let peer = connect(&daemon);
    let session = peer.spawn_program(&tmp(), Some(sh()), &["-c", RECORDER]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "ready>"));
    let hook = |signal| {
        daemon.hub.agent_event(HookEvent {
            session: session.id.0,
            incarnation: session.incarnation,
            agent: molf_agents::Agent::Claude,
            run: "run".into(),
            signal,
        })
    };
    hook(Signal::Started);
    let id = enqueue(&peer, &session, "hold");
    assert!(peer.wait_for_text(session.id, &mut screen, "hold^[[201~"));
    hook(Signal::Waiting { what: "Bash".into() });
    assert!(until(|| queued(&peer, &session)[0].delivery_failed));
    hook(Signal::Working);
    hook(Signal::Done);
    assert_eq!(queued(&peer, &session)[0].id, id);
    peer.ok(Call::Dequeue { session: session.id, id });
}

#[test]
fn queue_checks_incarnation_and_observer_rights() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&tmp(), Some(sh()), &[]);
    assert_eq!(
        peer.error(Call::Enqueue {
            session: session.id,
            incarnation: session.incarnation + 1,
            text: "late".into(),
            attachments: Vec::new()
        })
        .code,
        ErrorCode::StaleIncarnation
    );
    assert!(matches!(
        peer.call(Call::Attach {
            session: session.id,
            cols: 80,
            rows: 24,
            interval_ms: None,
            observer: true,
            overscan: 0
        }),
        CallResult::Screen { .. }
    ));
    assert_eq!(
        peer.error(Call::Enqueue {
            session: session.id,
            incarnation: session.incarnation,
            text: "look".into(),
            attachments: Vec::new()
        })
        .reason(),
        Some(RefusedReason::Observer)
    );
}

#[test]
fn an_ended_pty_with_pending_messages_remains_in_the_session_list() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&tmp(), Some(sh()), &["-c", "printf 'ready>'; read line"]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "ready>"));
    let id = enqueue(&peer, &session, "keep me");
    peer.type_line(&session, "exit");
    assert!(until(|| {
        let CallResult::Sessions { sessions } = peer.call(Call::ListSessions) else { return false };
        sessions
            .iter()
            .any(|s| s.id == session.id && s.lifecycle == molf_proto::Lifecycle::Ended && s.queued[0].id == id)
    }));
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}
