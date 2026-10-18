//! The ports a session's processes listen on reach every window (D330): a
//! server started in a session comes onto its row with its port, and goes
//! off it when it stops listening. How the kernel is read is tested beside
//! the code (`src/ports/tests.rs`).

// `/proc` on Linux, `ps` and `lsof` on macOS; Perl to listen, which both
// have.
#![cfg(any(target_os = "linux", target_os = "macos"))]

mod common;

use common::*;
use molf_proto::*;

/// Listens on `port` of loopback until a line comes, then closes and waits.
fn server(port: u16) -> String {
    format!(
        "use IO::Socket::INET; $| = 1; \
         my $s = IO::Socket::INET->new(LocalAddr => '127.0.0.1', LocalPort => {port}, Listen => 5, ReuseAddr => 1) \
         or die \"listen: $!\"; print \"listening\\n\"; <STDIN>; close $s; print \"closed\\n\"; sleep 120;"
    )
}

fn ports_of(session: SessionId) -> impl Fn(&Update) -> Option<Vec<u16>> {
    move |update| match update {
        Update::SessionChanged { session: info } if info.id == session => Some(info.ports().to_vec()),
        _ => None,
    }
}

#[test]
fn a_server_in_a_session_shows_its_port_until_it_stops_listening() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.call(Call::Subscribe);
    // Below every kernel's range for picked ports, and free a moment ago.
    let port = (20300..20500).find(|port| std::net::TcpListener::bind(("127.0.0.1", *port)).is_ok()).unwrap();
    let session = peer.spawn_program(&tmp(), Some("perl"), &["-e", &server(port)]);

    let listening = peer.wait_for(|update| ports_of(session.id)(update).filter(|ports| ports.contains(&port)));
    assert_eq!(listening, Some(vec![port]), "the session's row says the port");

    peer.type_line(&session, "");
    let closed = peer.wait_for(|update| ports_of(session.id)(update).filter(|ports| ports.is_empty()));
    assert_eq!(closed, Some(Vec::new()), "and stops saying it once nothing listens");
    let CallResult::Sessions { sessions } = peer.call(Call::ListSessions) else { panic!("list") };
    assert!(sessions.iter().all(|info| info.ports().is_empty()));
}
