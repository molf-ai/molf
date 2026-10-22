//! Sessions that outlive their daemon (DM13–DM19): a daemon in this process
//! leaves — crashed, restarted, stopped — and the next one on the same
//! directories takes over what its holders kept. The same on Windows, where
//! the scripts run in Git Bash and the holder owns a pseudoconsole (WIN9a).

mod common;

use std::time::Duration;

use common::*;
use molf_proto::*;

/// What a note needs to reach the holder: it goes within the second.
const NOTED: Duration = Duration::from_millis(1500);

/// The daemon left and closed what it owns; its socket is free for the next.
fn gone(daemon: &Daemon) {
    assert!(until(|| daemon.hub.has_left()), "the daemon did not leave");
}

fn again(daemon: Daemon) -> Daemon {
    gone(&daemon);
    start_in(daemon.into_temp())
}

fn holders(daemon: &Daemon) -> usize {
    std::fs::read_dir(daemon.dirs.holders()).map(|dir| dir.count()).unwrap_or(0)
}

fn sessions(peer: &Peer) -> Vec<SessionInfo> {
    match peer.call(Call::ListSessions) {
        CallResult::Sessions { sessions } => sessions,
        other => panic!("{other:?}"),
    }
}

/// A crash: no holder hears a word. The next daemon has the same sessions —
/// ids, names, order, the agent's state, the screen — and the agent's
/// finished turn is not told again.
#[test]
fn after_a_crash_the_next_daemon_has_the_same_sessions() {
    let daemon = start();
    let peer = connect(&daemon);
    let first = peer.spawn_program(&tmp(), Some(sh()), &["-c", "echo first-screen; exec sleep 60"]);
    let agent = "printf '\\033]7501;state=done:app=codex\\033\\\\'; echo agent-done; exec sleep 60";
    let second = peer.spawn_program(&tmp(), Some(sh()), &["-c", agent]);
    peer.ok(Call::Rename { session: first.id, name: Some("alpha".into()) });
    let mut screen = peer.attach(first.id);
    assert!(peer.wait_for_text(first.id, &mut screen, "first-screen"));
    let mut other = peer.attach(second.id);
    assert!(peer.wait_for_text(second.id, &mut other, "agent-done"));
    assert!(until(|| sessions(&peer).iter().any(|s| s.id == second.id && s.agent.is_some())));
    std::thread::sleep(NOTED);
    let before = sessions(&peer);

    daemon.hub.crash();
    let daemon = again(daemon);
    let peer = connect(&daemon);
    let after = sessions(&peer);
    assert_eq!(after.iter().map(|s| s.id).collect::<Vec<_>>(), [first.id, second.id], "the same, in order");
    assert_eq!(after[0].name, "alpha");
    assert_eq!(after[0].incarnation, before[0].incarnation);
    assert_eq!(after[1].agent, before[1].agent, "the agent's state, seen or not, as it was");
    let mut screen = peer.attach(first.id);
    assert!(peer.wait_for_text(first.id, &mut screen, "first-screen"), "{}", text_of(&screen));
    // The program is the same one, and it hears the new daemon.
    peer.type_line(&after[0], "");
    peer.ok(Call::Kill { session: first.id, incarnation: after[0].incarnation, if_idle: false });
    peer.ok(Call::Kill { session: second.id, incarnation: after[1].incarnation, if_idle: false });
}

/// What the program printed while no daemon listened is on the screen of
/// the next, and typing reaches the same program.
#[test]
fn output_while_no_daemon_listens_waits_for_the_next() {
    let daemon = start();
    let peer = connect(&daemon);
    let script =
        "printf 'ready>'; read x; echo \"got-$x\"; sleep 0.5; echo later-line; read y; echo \"and-$y\"; exec sleep 60";
    let session = peer.spawn_program(&tmp(), Some(sh()), &["-c", script]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "ready>"));
    peer.type_line(&session, "one");
    assert!(peer.wait_for_text(session.id, &mut screen, "got-one"));
    daemon.hub.crash();
    std::thread::sleep(Duration::from_secs(1));
    let daemon = again(daemon);
    let peer = connect(&daemon);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "later-line"), "{}", text_of(&screen));
    let session = sessions(&peer).remove(0);
    peer.type_line(&session, "two");
    assert!(peer.wait_for_text(session.id, &mut screen, "and-two"), "{}", text_of(&screen));
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

/// A notice the person had seen stays seen: the output that carried it is
/// read again quietly.
#[test]
fn a_seen_notice_is_not_told_again() {
    let daemon = start();
    let peer = connect(&daemon);
    let script = "printf '\\033]9;build done\\007'; echo noticed; exec sleep 60";
    let session = peer.spawn_program(&tmp(), Some(sh()), &["-c", script]);
    assert!(until(|| sessions(&peer).iter().any(|s| s.notice.is_some())), "the notice came");
    peer.ok(Call::MarkSeen { session: session.id });
    assert!(until(|| sessions(&peer).iter().all(|s| s.notice.is_none())));
    std::thread::sleep(NOTED);
    daemon.hub.crash();
    let daemon = again(daemon);
    let peer = connect(&daemon);
    let after = sessions(&peer);
    assert_eq!(after.len(), 1);
    std::thread::sleep(Duration::from_millis(300));
    assert!(sessions(&peer)[0].notice.is_none(), "told again: {:?}", sessions(&peer)[0].notice);
    peer.ok(Call::Kill { session: session.id, incarnation: after[0].incarnation, if_idle: false });
}

/// A restart for another build: clients hear `Restarting`, and everything
/// is where it was in the next daemon.
#[test]
fn a_restart_keeps_everything_and_says_so() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&tmp(), Some(sh()), &["-c", "echo kept-across; exec sleep 60"]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "kept-across"));
    daemon.hub.restart();
    assert!(peer.wait_for(|u| matches!(u, Update::Restarting).then_some(())).is_some(), "said before leaving");
    let daemon = again(daemon);
    let peer = connect(&daemon);
    let after = sessions(&peer);
    assert_eq!(after.iter().map(|s| s.id).collect::<Vec<_>>(), [session.id]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "kept-across"), "{}", text_of(&screen));
    peer.ok(Call::Kill { session: session.id, incarnation: after[0].incarnation, if_idle: false });
}

/// `Shutdown` ends the sessions with their holders: the next daemon is
/// empty and no holder is left (DM13).
#[test]
fn after_a_shutdown_the_next_daemon_is_empty() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.spawn_program(&tmp(), Some(sh()), &["-c", "exec sleep 60"]);
    peer.ok(Call::Shutdown { if_idle: false });
    assert!(peer.wait_for(|u| matches!(u, Update::ShuttingDown).then_some(())).is_some());
    let daemon = again(daemon);
    assert!(until(|| holders(&daemon) == 0), "a holder outlived the stop");
    assert!(sessions(&connect(&daemon)).is_empty());
}

/// A stop that did not finish — the daemon died half-way — is finished by
/// the next: the sessions it was ending stay ended.
#[test]
fn a_stop_cut_short_is_finished_by_the_next_daemon() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.spawn_program(&tmp(), Some(sh()), &["-c", "exec sleep 60"]);
    daemon.hub.crash();
    gone(&daemon);
    std::fs::write(daemon.dirs.stopping(), b"").unwrap();
    let daemon = start_in(daemon.into_temp());
    assert!(sessions(&connect(&daemon)).is_empty());
    assert!(until(|| holders(&daemon) == 0), "the holder was not ended");
    assert!(!daemon.dirs.stopping().exists());
}

/// A program that ended while no daemon listened is gone when the next
/// comes, and so is its holder.
#[test]
fn a_program_that_ended_without_a_daemon_is_not_brought_back() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.spawn_program(&tmp(), Some(sh()), &["-c", "sleep 0.3; exit 4"]);
    daemon.hub.crash();
    std::thread::sleep(Duration::from_secs(1));
    let daemon = again(daemon);
    assert!(sessions(&connect(&daemon)).is_empty());
    assert!(until(|| holders(&daemon) == 0));
}

/// A holder this build cannot talk to is told to hang up and its socket
/// goes: no holder lives on that no daemon shows. The process behind the
/// name is not a holder here — the test is — and is not signalled.
#[test]
fn a_holder_of_another_version_is_ended() {
    let temp = temp_dir("molf-t");
    let dirs = molf_platform::Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    std::fs::create_dir_all(dirs.holders()).unwrap();
    let socket = molf_hold::socket_path(&dirs.holders(), 77, std::process::id());
    let hello = molf_hold::wire::Hello { version: 999, id: 77, child: 1, base: 0, end: 0, exit: None, lost: false };
    let frame = molf_hold::wire::frame(molf_hold::wire::HELLO, &hello.encode());
    let fake = fake_holder(&socket, frame);
    let daemon = start_in(temp);
    assert_eq!(fake.join().unwrap(), Some(molf_hold::wire::HANGUP));
    assert!(!socket.exists(), "the socket of a holder not taken stays");
    assert!(sessions(&connect(&daemon)).is_empty());
}

/// A holder played by the test at `socket`: it says `hello` and gives back
/// the tag of the first frame it hears.
#[cfg(unix)]
fn fake_holder(socket: &std::path::Path, hello: Vec<u8>) -> std::thread::JoinHandle<Option<u8>> {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixListener;

    let listener = UnixListener::bind(socket).unwrap();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let null = std::fs::File::open("/dev/null").unwrap();
        molf_hold::wire::send_with_fd(stream.as_raw_fd(), &hello, null.as_raw_fd()).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut header = [0u8; molf_hold::wire::HEADER];
        stream.read_exact(&mut header).map(|()| header[0]).ok()
    })
}

/// On Windows the socket is the marker that names a pipe, and the pipe is
/// the test's own.
#[cfg(windows)]
fn fake_holder(socket: &std::path::Path, hello: Vec<u8>) -> std::thread::JoinHandle<Option<u8>> {
    let name = molf_hold::pipe::name(77, std::process::id()).unwrap();
    let pipe = molf_hold::pipe::Server::new(&name).unwrap().instance(true).unwrap();
    std::fs::write(socket, &name).unwrap();
    std::thread::spawn(move || {
        pipe.accept().ok()?;
        pipe.write_all(&hello).ok()?;
        let mut header = [0u8; molf_hold::wire::HEADER];
        let mut got = 0;
        while got < header.len() {
            match pipe.read(&mut header[got..], Some(Duration::from_secs(10))).ok()? {
                Some(count) if count > 0 => got += count,
                _ => return None,
            }
        }
        Some(header[0])
    })
}

/// The sessions of the daemon before come back in the order they were made,
/// whatever their ids.
#[test]
fn the_order_survives() {
    let daemon = start();
    let peer = connect(&daemon);
    let made: Vec<SessionId> =
        (0..4).map(|_| peer.spawn_program(&tmp(), Some(sh()), &["-c", "exec sleep 60"]).id).collect();
    std::thread::sleep(NOTED);
    daemon.hub.crash();
    let daemon = again(daemon);
    let peer = connect(&daemon);
    let after = sessions(&peer);
    assert_eq!(after.iter().map(|s| s.id).collect::<Vec<_>>(), made);
    for session in after {
        peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
    }
}
