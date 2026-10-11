//! A blocked writer must not hold the daemon's shared map lock.
mod common;
use common::*;
use molf_client::ScreenReplica;
use molf_proto::*;
use std::{
    os::fd::AsRawFd,
    time::{Duration, Instant},
};

#[test]
fn a_client_that_stops_reading_does_not_block_other_clients() {
    let daemon = start();
    let control = connect(&daemon);
    let session = control.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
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
        let mut buffered: libc::c_int = 0;
        loop {
            assert_eq!(unsafe { libc::ioctl(slow.get_mut().as_raw_fd(), libc::FIONREAD, &mut buffered) }, 0);
            if buffered > 0 {
                break;
            }
            assert!(Instant::now() < deadline, "server produced no bytes");
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(unsafe { libc::ioctl(slow.get_mut().as_raw_fd(), libc::FIONREAD, &mut buffered) }, 0);
        assert!(
            buffered > 0 && (buffered as usize) < 16 * large_name.len(),
            "all replies unexpectedly fit in the socket: {buffered}"
        );
        let started = Instant::now();
        let response = control.client.call_blocking(Call::ListSessions, Duration::from_secs(2));
        assert!(matches!(response, CallResult::Sessions { .. }), "other client stalled: {response:?}");
        assert!(started.elapsed() < Duration::from_secs(2));
        let other = control.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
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
        let session = fast.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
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
        let mut buffered: libc::c_int = 0;
        assert_eq!(unsafe { libc::ioctl(slow.get_mut().as_raw_fd(), libc::FIONREAD, &mut buffered) }, 0);
        assert!(buffered > 0 && buffered < 16 * 128 * 1024);
        fast.type_line(&session, "seq 1 20000; printf '\nSCREEN_%s\n' FINAL; sleep 60");
        assert!(fast.wait_for_text(session.id, &mut fast_screen, "SCREEN_FINAL"), "fast observer stalled");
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
