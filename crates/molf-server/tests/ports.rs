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

/// Listens on the port it is given until it is stopped; says so first, so
/// that the output brings the daemon's look at the ports.
#[cfg(target_os = "linux")]
const LISTEN: &str = "import socket, sys, time
s = socket.socket()
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(('127.0.0.1', int(sys.argv[1])))
s.listen()
print('listening', sys.argv[1], flush=True)
time.sleep(120)
";

/// A parent like `next dev`: a process group of its own, and its worker
/// started again whenever it ends.
#[cfg(target_os = "linux")]
const JOB: &str = "import os, subprocess, sys, time
os.setpgid(0, 0)
with open('job.pid', 'w') as f:
    f.write(str(os.getpid()))
while True:
    subprocess.run([sys.executable, 'listen.py', sys.argv[1]])
    time.sleep(0.2)
";

/// Ignores SIGTERM and listens on the port it is given: only SIGKILL
/// stops it. Writes its pid to the file it is given once it listens.
#[cfg(target_os = "linux")]
const DEAF: &str = "import os, signal, socket, sys, time
signal.signal(signal.SIGTERM, signal.SIG_IGN)
s = socket.socket()
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(('127.0.0.1', int(sys.argv[1])))
s.listen()
with open(sys.argv[2], 'w') as f:
    f.write(str(os.getpid()))
time.sleep(120)
";

/// Lets go of its port on SIGTERM and runs on: what SIGKILL is not for.
#[cfg(target_os = "linux")]
const POLITE: &str = "import os, signal, socket, sys, time
s = socket.socket()
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(('127.0.0.1', int(sys.argv[1])))
s.listen()
signal.signal(signal.SIGTERM, lambda *_: s.close())
with open(sys.argv[2], 'w') as f:
    f.write(str(os.getpid()))
time.sleep(120)
";

/// Whether something listens on `port` of loopback.
#[cfg(target_os = "linux")]
fn answers(port: u16) -> bool {
    std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
}

/// A port of loopback free a moment ago, from `from` on.
#[cfg(target_os = "linux")]
fn free(from: u16) -> u16 {
    (from..from + 200).find(|port| std::net::TcpListener::bind(("127.0.0.1", *port)).is_ok()).unwrap()
}

/// Whether `pid` has ended.
#[cfg(target_os = "linux")]
fn gone(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Err(_) => true,
        // A zombie holds nothing and waits only to be reaped by its shell.
        Ok(stat) => stat.rsplit_once(')').is_some_and(|(_, rest)| rest.trim_start().starts_with('Z')),
    }
}

/// A folder for a test's servers. Not under `/tmp`: the other tests'
/// daemons run in this process with sessions in `/tmp`, and would take
/// these servers for theirs by their folder (D420) — and theirs would be
/// this one's.
#[cfg(target_os = "linux")]
fn project(prefix: &str) -> tempfile::TempDir {
    tempfile::Builder::new().prefix(prefix).tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap()
}

/// D432: the × on a port's chip stops what listens there — a job with its
/// own group whole, so its parent does not start it again; a server in the
/// shell's own group alone, the shell left running — and stops nothing for
/// a port another session listens on, one nobody's listens on, or one the
/// session's own program holds.
#[cfg(target_os = "linux")]
#[test]
fn stopping_a_port_stops_the_session_s_server_and_nothing_else() {
    use std::{net::TcpListener, time::Duration};

    let failure = |error: CallError| error.port_failure().cloned();

    let daemon = start();
    let peer = connect(&daemon);
    peer.call(Call::Subscribe);
    let project = project("molf-stop");
    std::fs::write(project.path().join("listen.py"), LISTEN).unwrap();
    std::fs::write(project.path().join("job.py"), JOB).unwrap();
    let (job, beside, own) = (free(20900), free(21100), free(21300));

    // The shell runs a job of its own group and, without job control, a
    // server in its own group beside it.
    let script = format!("python3 job.py {job} & python3 listen.py {beside} & sleep 120");
    let shell = peer.spawn_program(project.path(), Some(sh()), &["-c", &script]);
    // A session whose own program is the server.
    let server = peer.spawn_program(project.path(), Some("python3"), &["listen.py", &own.to_string()]);
    assert!(until(|| answers(job) && answers(beside) && answers(own)), "the servers never listened");
    let ports_of = |session: SessionId| {
        let CallResult::Sessions { sessions } = peer.call(Call::ListSessions) else { panic!("list") };
        sessions.into_iter().find(|info| info.id == session).map(|info| info.ports().to_vec())
    };
    assert!(
        until(|| ports_of(shell.id).is_some_and(|ports| ports.contains(&job) && ports.contains(&beside))),
        "the shell's row never said its ports"
    );

    let error = peer.error(Call::StopPort { session: shell.id, port: own });
    assert_eq!(failure(error), Some(PortFailure::NotListening), "another session's server");
    let error = peer.error(Call::StopPort { session: server.id, port: own });
    assert_eq!(failure(error), Some(PortFailure::OwnProcess), "the session's own program");
    let nobody = free(21500);
    let held = TcpListener::bind(("127.0.0.1", nobody)).unwrap();
    let error = peer.error(Call::StopPort { session: shell.id, port: nobody });
    assert_eq!(failure(error), Some(PortFailure::NotListening), "nobody's, the daemon's own process");
    assert!(answers(own) && answers(nobody), "nothing refused was stopped");
    drop(held);

    peer.ok(Call::StopPort { session: shell.id, port: beside });
    assert!(!answers(beside), "the server beside the shell stopped");
    assert!(answers(job), "and only it");
    assert_eq!(ports_of(shell.id), Some(vec![job]), "the row looked at again at once");

    let worker_parent: u32 = std::fs::read_to_string(project.path().join("job.pid")).unwrap().trim().parse().unwrap();
    peer.ok(Call::StopPort { session: shell.id, port: job });
    assert!(!answers(job), "the job's server stopped");
    assert!(until(|| gone(worker_parent)), "its parent with it, the whole group");
    std::thread::sleep(Duration::from_millis(800));
    assert!(!answers(job), "and nothing started it again");
    assert_eq!(ports_of(shell.id), Some(Vec::new()));
    assert!(ports_of(shell.id).is_some(), "the shell runs on: its session is there");
    let error = peer.error(Call::StopPort { session: shell.id, port: job });
    assert_eq!(failure(error), Some(PortFailure::NotListening), "stopped already");
    for session in [shell, server] {
        peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
    }
}

/// D432, D434: a server deaf to SIGTERM gets SIGKILL once the grace is
/// over; one that lets go of its port on SIGTERM and runs on is not
/// killed — SIGKILL goes only to a process that still holds the port.
#[cfg(target_os = "linux")]
#[test]
fn sigkill_goes_only_to_what_still_holds_the_port_after_the_grace() {
    use std::time::{Duration, Instant};

    let grace = Duration::from_millis(400);
    let daemon = start_timed(molf_server::Timing { port_grace: grace, ..Default::default() });
    let peer = connect(&daemon);
    let project = project("molf-kill");
    std::fs::write(project.path().join("deaf.py"), DEAF).unwrap();
    std::fs::write(project.path().join("polite.py"), POLITE).unwrap();
    let (deaf, polite) = (free(21700), free(21900));
    // Both in the shell's own group, without job control: each is
    // signalled alone.
    let script = format!("python3 deaf.py {deaf} deaf.pid & python3 polite.py {polite} polite.pid & sleep 120");
    let shell = peer.spawn_program(project.path(), Some(sh()), &["-c", &script]);
    let pid_of = |name: &str| {
        let file = project.path().join(name);
        let mut pid = None;
        assert!(
            until(|| {
                pid = std::fs::read_to_string(&file).ok().and_then(|t| t.parse::<u32>().ok());
                pid.is_some()
            }),
            "no {name}"
        );
        pid.unwrap()
    };
    let (deaf_pid, polite_pid) = (pid_of("deaf.pid"), pid_of("polite.pid"));
    assert!(until(|| answers(deaf) && answers(polite)), "the servers never listened");

    let asked = Instant::now();
    peer.ok(Call::StopPort { session: shell.id, port: deaf });
    assert!(asked.elapsed() >= grace, "SIGTERM had its grace first");
    assert!(!answers(deaf), "the deaf server's port is free");
    assert!(until(|| gone(deaf_pid)), "SIGKILL ended it");

    peer.ok(Call::StopPort { session: shell.id, port: polite });
    assert!(!answers(polite), "the polite server let go of its port");
    std::thread::sleep(grace * 2);
    assert!(!gone(polite_pid), "and runs on: it held nothing any more, so no SIGKILL");
    // SAFETY: a plain syscall; the test's own child, checked alive above.
    unsafe { libc::kill(polite_pid as libc::pid_t, libc::SIGKILL) };
    peer.ok(Call::Kill { session: shell.id, incarnation: shell.incarnation, if_idle: false });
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
