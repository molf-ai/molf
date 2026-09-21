//! A blocked writer must not hold the daemon's shared map lock.
mod common;
use common::*;
use molf_proto::*;
use std::{os::fd::AsRawFd, time::{Duration, Instant}};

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
        let (mut slow, _) = molf_client::connect(&daemon.dirs.socket(), encoding, "slow-reader", CAPABILITIES).unwrap();
        slow.get_mut().set_read_timeout(Some(Duration::from_millis(100))).unwrap();
        slow.get_mut().set_write_timeout(Some(Duration::from_secs(2))).unwrap();
        for id in 1..=16 {
            slow.send(&ClientMessage::Request(Request { id, call: Call::ListSessions })).unwrap();
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut buffered: libc::c_int = 0;
        loop {
            assert_eq!(unsafe { libc::ioctl(slow.get_mut().as_raw_fd(), libc::FIONREAD, &mut buffered) }, 0);
            if buffered > 0 { break; }
            assert!(Instant::now() < deadline, "server produced no bytes");
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(unsafe { libc::ioctl(slow.get_mut().as_raw_fd(), libc::FIONREAD, &mut buffered) }, 0);
        assert!(buffered > 0 && (buffered as usize) < 16 * large_name.len(), "all replies unexpectedly fit in the socket: {buffered}");
        let started = Instant::now();
        let response = control.client.call_blocking(Call::ListSessions, Duration::from_secs(2));
        assert!(matches!(response, CallResult::Sessions { .. }), "other client stalled: {response:?}");
        assert!(started.elapsed() < Duration::from_secs(2));
        let other = control.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
        control.ok(Call::Kill { session: other.id, expected_incarnation: Some(other.incarnation) });
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut replies = Vec::new();
        while replies.len() < 16 && Instant::now() < deadline {
            match slow.recv::<ServerMessage>() {
                Ok(Some(ServerMessage::Reply(reply))) => {
                    let CallResult::Sessions { sessions, .. } = reply.result else { panic!("unexpected reply") };
                    assert!(sessions.iter().any(|s| s.id == session.id && s.name == large_name));
                    replies.push(reply.id);
                }
                Ok(_) | Err(ProtocolError::WouldBlock) => {}
                Err(error) => panic!("slow connection did not recover: {error}"),
            }
        }
        assert_eq!(replies, (1..=16).collect::<Vec<_>>(), "queued replies must survive and remain ordered");
        slow.send(&ClientMessage::Request(Request { id: 17, call: Call::ConnectionStats })).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let stats = loop {
            match slow.recv::<ServerMessage>() {
                Ok(Some(ServerMessage::Reply(Reply { id: 17, result }))) => break result,
                Ok(_) | Err(ProtocolError::WouldBlock) if Instant::now() < deadline => {}
                other => panic!("no queue diagnostics after recovery: {other:?}"),
            }
        };
        let CallResult::ConnectionStats { pending_messages, high_water_messages } = stats else { panic!("unexpected diagnostics") };
        assert_eq!(pending_messages, 0);
        assert!(high_water_messages >= 2, "the fixture must exercise a queued backlog");
    }
    control.ok(Call::Kill { session: session.id, expected_incarnation: Some(session.incarnation) });
}
