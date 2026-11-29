//! A blocked writer must not hold the daemon's registry lock.
mod common;
use common::*;
use molf_client::ScreenReplica;
use molf_proto::*;
use std::time::{Duration, Instant};

#[test]
fn a_client_that_stops_reading_does_not_block_other_clients() {
    let daemon = start();
    let control = connect(&daemon);
    let session = control.spawn_program(&common::tmp(), Some(common::sh()), &[]);
    // Large replies fill the kernel socket buffer without depending on a PTY
    // producer's scheduling or the screen pump's coalescing cadence.
    let large_name = "x".repeat(128 * 1024);
    control.ok(Call::Rename { session: session.id, name: Some(large_name.clone()) });
    for encoding in [Encoding::Json, Encoding::MessagePack] {
        let (mut slow, _) =
            molf_client::connect(&daemon.dirs.socket(), encoding, molf_proto::ClientHello::window("slow-reader"))
                .unwrap();
        slow.get_mut().set_read_timeout(Some(Duration::from_millis(100))).unwrap();
        slow.get_mut().set_write_timeout(Some(Duration::from_secs(2))).unwrap();
        for id in 1..=16 {
            slow.send(&ClientMessage::Request(Request { id, call: Call::ListSessions })).unwrap();
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut buffered;
        loop {
            buffered = common::buffered(slow.get_mut());
            if buffered > 0 {
                break;
            }
            assert!(Instant::now() < deadline, "server produced no bytes");
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(100));
        buffered = common::buffered(slow.get_mut());
        assert!(
            buffered > 0 && buffered < 16 * large_name.len(),
            "all replies unexpectedly fit in the socket: {buffered}"
        );
        let started = Instant::now();
        let response = control.client.call_blocking(Call::ListSessions, Duration::from_secs(2));
        assert!(matches!(response, CallResult::Sessions { .. }), "other client stalled: {response:?}");
        assert!(started.elapsed() < Duration::from_secs(2));
        let other = control.spawn_program(&common::tmp(), Some(common::sh()), &[]);
        control.ok(Call::Kill { session: other.id, incarnation: other.incarnation, if_idle: false });
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut replies = Vec::new();
        while replies.len() < 16 && Instant::now() < deadline {
            match slow.recv::<ServerMessage>() {
                Ok(Recv::Message(ServerMessage::Reply(reply))) => {
                    let CallResult::Sessions { sessions, .. } = reply.result else { panic!("unexpected reply") };
                    assert!(sessions.iter().any(|s| s.id == session.id && s.name == large_name));
                    replies.push(reply.id);
                }
                Ok(_) => {}
                Err(error) => panic!("slow connection did not recover: {error}"),
            }
        }
        assert_eq!(replies, (1..=16).collect::<Vec<_>>(), "queued replies must survive and remain ordered");
        slow.send(&ClientMessage::Request(Request { id: 17, call: Call::ConnectionStats })).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let stats = loop {
            match slow.recv::<ServerMessage>() {
                Ok(Recv::Message(ServerMessage::Reply(Reply { id: 17, result }))) => break result,
                Ok(_) if Instant::now() < deadline => {}
                other => panic!("no queue diagnostics after recovery: {other:?}"),
            }
        };
        let CallResult::ConnectionStats { pending_messages, high_water_messages } = stats else {
            panic!("unexpected diagnostics")
        };
        assert_eq!(pending_messages, 0);
        assert!(high_water_messages >= 2, "the fixture must exercise a queued backlog");
    }
    control.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

#[test]
fn screens_catch_up_from_the_last_delivered_delta_after_a_blocked_write() {
    let daemon = start();
    for encoding in [Encoding::Json, Encoding::MessagePack] {
        let fast = connect(&daemon);
        let session = fast.spawn_program(&common::tmp(), Some(common::sh()), &[]);
        let mut fast_screen = fast.attach(session.id);
        fast.ok(Call::Rename { session: session.id, name: Some("x".repeat(128 * 1024)) });
        let (mut slow, _) =
            molf_client::connect(&daemon.dirs.socket(), encoding, molf_proto::ClientHello::window("paused-screen"))
                .unwrap();
        slow.get_mut().set_read_timeout(Some(Duration::from_millis(100))).unwrap();
        slow.get_mut().set_write_timeout(Some(Duration::from_secs(2))).unwrap();
        slow.send(&ClientMessage::Request(Request {
            id: 1,
            call: Call::Attach {
                session: session.id,
                cols: 80,
                rows: 24,
                interval_ms: Some(16),
                observer: true,
                overscan: 0,
                cell: None,
            },
        }))
        .unwrap();
        let mut slow_screen = ScreenReplica::default();
        let deadline = Instant::now() + WAIT;
        loop {
            match slow.recv::<ServerMessage>() {
                Ok(Recv::Message(ServerMessage::Reply(Reply { id: 1, result: CallResult::Screen { screen } }))) => {
                    slow_screen.apply(&screen).expect("a full screen");
                    break;
                }
                Ok(_) if Instant::now() < deadline => {}
                other => panic!("initial attach failed: {other:?}"),
            }
        }
        // Queue enough replies to hold this connection's writer while the
        // other connection changes the terminal and consumes every update.
        for id in 2..=17 {
            slow.send(&ClientMessage::Request(Request { id, call: Call::ListSessions })).unwrap();
        }
        std::thread::sleep(Duration::from_millis(100));
        let buffered = common::buffered(slow.get_mut());
        assert!(buffered > 0 && buffered < 16 * 128 * 1024, "{buffered} bytes wait in the socket");
        fast.type_line(&session, "seq 1 20000; printf '\nSCREEN_%s\n' FINAL; sleep 60");
        assert!(fast.wait_for_text(session.id, &mut fast_screen, "SCREEN_FINAL"), "fast observer stalled");
        fast.settle(session.id, &mut fast_screen);
        let expected = fast_screen.screen.rows.clone();
        let deadline = Instant::now() + WAIT;
        let mut replies = Vec::new();
        let mut updates = 0;
        while Instant::now() < deadline && (replies.len() < 16 || slow_screen.screen.rows != expected) {
            match slow.recv::<ServerMessage>() {
                Ok(Recv::Message(ServerMessage::Reply(Reply { id, result: CallResult::Sessions { .. } }))) => {
                    replies.push(id)
                }
                Ok(Recv::Message(ServerMessage::Update(Update::Screen { delta }))) => {
                    slow_screen.apply(&delta).expect("the server skipped a delivered generation");
                    updates += 1;
                }
                Ok(_) => {}
                Err(error) => panic!("screen stream failed after resuming: {error}"),
            }
        }
        assert_eq!(replies, (2..=17).collect::<Vec<_>>());
        assert!(updates > 0);
        assert_eq!(slow_screen.screen.rows, expected, "slow and fast replicas diverged");
        fast.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
    }
}

/// Megabytes each way at once: the client sends a paste while the answers
/// to what it asked before it come back. A side that waited in its write
/// for the other to read — as both did — would wait for ever here: the
/// daemon's answers fill the client's socket while the client's paste
/// fills the daemon's. Neither waits now (`molf_proto::send`, D360).
#[test]
fn neither_side_waits_for_the_other_to_read() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&common::tmp(), Some(common::sh()), &["-c", "cat >/dev/null"]);
    let large_name = "x".repeat(128 * 1024);
    peer.ok(Call::Rename { session: session.id, name: Some(large_name) });
    let answers: Vec<_> = (0..32).map(|_| peer.client.request(Call::ListSessions)).collect();
    peer.client.input(session.id, session.incarnation, InputEvent::Paste { data: vec![b'x'; 8 * 1024 * 1024] });
    let started = Instant::now();
    for answer in answers {
        let answer = futures::executor::block_on(answer).expect("the connection lives");
        assert!(matches!(answer, CallResult::Sessions { .. }), "{answer:?}");
    }
    // And the paste got there, whatever the session made of it.
    peer.ok(Call::MarkSeen { session: session.id });
    assert!(started.elapsed() < Duration::from_secs(20), "{:?}", started.elapsed());
}

/// A client that takes nothing for as long as the daemon waits loses its
/// connection: its thread is not held for ever (A7).
#[test]
fn a_client_that_never_reads_again_is_let_go() {
    let patience = Duration::from_millis(400);
    let daemon = start_timed(molf_server::Timing { write_patience: patience, ..Default::default() });
    let control = connect(&daemon);
    let session = control.spawn_program(&common::tmp(), Some(common::sh()), &[]);
    control.ok(Call::Rename { session: session.id, name: Some("x".repeat(128 * 1024)) });
    let (mut slow, _) =
        molf_client::connect(&daemon.dirs.socket(), Encoding::MessagePack, molf_proto::ClientHello::window("deaf"))
            .unwrap();
    for id in 1..=64 {
        slow.send(&ClientMessage::Request(Request { id, call: Call::ListSessions })).unwrap();
    }
    // Deaf for longer than the daemon waits; then it reads what the socket
    // held, and finds the end before all the answers.
    std::thread::sleep(patience * 3);
    slow.get_mut().set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut answers = 0;
    let ended = loop {
        match slow.recv::<ServerMessage>() {
            Ok(Recv::Message(_)) => answers += 1,
            Ok(Recv::Idle) => break false,
            Err(_) => break true,
        }
    };
    assert!(ended, "the connection is still there after {answers} answers");
    assert!(answers < 64, "all {answers} answers fit a socket nobody read");
    // The daemon is none the worse.
    assert!(matches!(control.call(Call::ListSessions), CallResult::Sessions { .. }));
}
