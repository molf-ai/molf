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

#[cfg(target_os = "linux")]
#[test]
fn a_silent_detached_server_is_discovered_periodically_by_cwd() {
    use std::{
        process::{Child, Command, Stdio},
        time::{Duration, Instant},
    };

    struct Listener(Child);
    impl Drop for Listener {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn wait_ports(peer: &Peer, session: SessionId, port: u16, present: bool) -> SessionInfo {
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            if let Ok(molf_client::Event::Update(update)) = peer.events.recv_timeout(Duration::from_millis(100))
                && let Update::SessionChanged { session: info } = *update
                && info.id == session
                && info.ports().contains(&port) == present
            {
                return info;
            }
        }
        panic!("port {port} never became present={present}");
    }

    let daemon = start();
    let peer = connect(&daemon);
    let project = temp_dir("molf-detached");
    // No shell prompt or output can arm the short scan.
    let session = peer.spawn_program(project.path(), Some("sleep"), &["120"]);
    peer.call(Call::Subscribe);
    // Let the first periodic scan see no listener: the cwd must keep it alive.
    std::thread::sleep(Duration::from_secs(11));
    let port = (20600..20800).find(|port| std::net::TcpListener::bind(("127.0.0.1", *port)).is_ok()).unwrap();
    let script = "import socket,sys,time; s=socket.socket(); s.bind(('127.0.0.1',int(sys.argv[1]))); s.listen(); time.sleep(120)";
    let mut listener = Listener(
        Command::new("setsid")
            .args(["python3", "-c", script, &port.to_string()])
            .current_dir(project.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("detached listener"),
    );
    assert!(until(|| std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()), "listener never bound");
    let pid = listener.0.id();
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let fields: Vec<_> = stat.rsplit_once(')').unwrap().1.split_whitespace().collect();
    assert_eq!(fields[3], pid.to_string(), "setsid created a separate kernel session");
    assert_eq!(fields[1], std::process::id().to_string(), "the listener is outside the daemon session's tree");

    let info = wait_ports(&peer, session.id, port, true);
    assert_eq!(info.ports(), [port]);
    assert_eq!(info.port_details.as_deref(), Some(&vec![ListeningPort { port, detached: true }]));
    let CallResult::Sessions { sessions } = peer.call(Call::ListSessions) else { panic!("list") };
    assert_eq!(sessions[0].port_details, info.port_details, "the snapshot carries attribution too");

    listener.0.kill().unwrap();
    listener.0.wait().unwrap();
    let closed = wait_ports(&peer, session.id, port, false);
    assert!(closed.ports().is_empty());
    assert!(closed.port_details.is_none());
}
