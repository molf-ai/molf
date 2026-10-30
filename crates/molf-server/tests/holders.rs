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

/// D330: a mark the daemon put on a row reaches a client with the screen,
/// and is on the same row under the next daemon: the holder kept it beside
/// the screen, which the engine's snapshot alone would not.
#[test]
fn a_mark_is_told_and_outlives_its_daemon() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&tmp(), Some(sh()), &["-c", "echo one; echo two; echo three; exec sleep 60"]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "three"));
    let restored = MarkKind::Restored { written: Some(1_793_378_520) };
    assert!(daemon.hub.mark(session.id, 1, molf_session::MarkKind::Restored { written: Some(1_793_378_520) }));
    let told = peer.wait_for(|u| match u {
        Update::Screen { delta } if delta.session == session.id => delta.marks.clone(),
        _ => None,
    });
    assert_eq!(told, Some(vec![Mark(1, restored)]));
    assert!(!daemon.hub.mark(SessionId(session.id.0 ^ 1), 1, molf_session::MarkKind::Restored { written: None }));
    std::thread::sleep(NOTED);

    daemon.hub.crash();
    let daemon = again(daemon);
    let peer = connect(&daemon);
    let screen = peer.attach(session.id);
    assert_eq!(screen.screen.marks, [Mark(1, restored)], "{}", text_of(&screen));
    peer.ok(Call::Kill { session: session.id, incarnation: screen_incarnation(&peer, session.id), if_idle: false });
}

fn screen_incarnation(peer: &Peer, id: SessionId) -> u32 {
    sessions(peer).into_iter().find(|s| s.id == id).map(|s| s.incarnation).expect("the session")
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

/// `Shutdown` ends the sessions with their holders: with
/// `sessions.restore: false` the next daemon is empty and no holder is left
/// (DM13; with it on they come back from disk, `tests/restore.rs`).
#[test]
fn after_a_shutdown_the_next_daemon_is_empty() {
    let daemon = start_forgetting();
    let peer = connect(&daemon);
    peer.spawn_program(&tmp(), Some(sh()), &["-c", "exec sleep 60"]);
    daemon.hub.stop();
    assert!(peer.wait_for(|u| matches!(u, Update::ShuttingDown).then_some(())).is_some());
    let daemon = again(daemon);
    assert!(until(|| holders(&daemon) == 0), "a holder outlived the stop");
    assert!(sessions(&connect(&daemon)).is_empty());
}

/// A stop that did not finish — the daemon died half-way — is finished by
/// the next: every holder it finds is hung up by a frame, and the sessions
/// it was ending stay ended.
#[test]
fn a_stop_cut_short_is_finished_by_the_next_daemon() {
    let daemon = start_forgetting();
    let peer = connect(&daemon);
    peer.spawn_program(&tmp(), Some(sh()), &["-c", "exec sleep 60"]);
    peer.spawn_program(&tmp(), Some(sh()), &["-c", "exec sleep 60"]);
    assert_eq!(holders(&daemon), 2);
    daemon.hub.crash();
    gone(&daemon);
    std::fs::write(daemon.dirs.stopping(), b"").unwrap();
    let daemon = start_in(daemon.into_temp());
    assert!(sessions(&connect(&daemon)).is_empty());
    assert!(until(|| holders(&daemon) == 0), "a holder was not ended");
    assert!(!daemon.dirs.stopping().exists());
}

/// A program that ended while no daemon listened is gone when the next
/// comes, and so are its holder and its record on disk: it ended by itself
/// (restore.md, step 4).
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
    assert!(until(|| sessions_on_disk(&daemon) == 0), "its record stayed");
}

fn sessions_on_disk(daemon: &Daemon) -> usize {
    std::fs::read_dir(daemon.dirs.state.join("sessions")).map(|dir| dir.count()).unwrap_or(0)
}

fn dirs_of(temp: &tempfile::TempDir) -> molf_platform::Dirs {
    molf_platform::Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"))
}

/// A holder that needs a newer daemon is neither taken nor ended: the
/// connection closes without a word, its name stays, and the window is told
/// that sessions run that this daemon cannot show (D313).
#[test]
fn a_holder_that_needs_a_newer_daemon_is_left_running_and_said() {
    let temp = temp_dir("molf-t");
    let dirs = dirs_of(&temp);
    std::fs::create_dir_all(dirs.holders()).unwrap();
    let name = molf_hold::new_name();
    let socket = molf_hold::holder_path(&dirs.holders(), &name);
    let hello = molf_hold::wire::Hello {
        version: molf_hold::VERSION + 1,
        id: 77,
        child: 1,
        base: 0,
        end: 0,
        exit: None,
        lost: false,
        min_daemon: molf_hold::VERSION + 1,
    };
    let frame = molf_hold::wire::frame(molf_hold::wire::HELLO, &hello.encode());
    let fake = fake_holder(&name, &socket, frame);
    // Its session written down, as after a reboot: still the newer
    // daemon's, not brought back here as a fresh shell (restore.md, step 5).
    let record = dirs.state.join("sessions").join(format!("{:x}", 77));
    std::fs::create_dir_all(&record).unwrap();
    std::fs::write(
        record.join("record.json"),
        r#"{"version":1,"id":77,"name":"newer","order":0,"cwd":"/tmp","cols":80,"rows":24,"written":1,
            "agent":{"kind":null,"id":null,"resume":null}}"#,
    )
    .unwrap();
    let daemon = start_in(temp);
    assert_eq!(fake.join().unwrap(), None, "told something: no frame goes to a holder over its version");
    assert!(socket.exists(), "the name of a holder left running is its own");
    let peer = connect(&daemon);
    assert!(sessions(&peer).is_empty());
    let CallResult::State(state) = peer.call(Call::Subscribe) else { panic!("no state") };
    let kinds: Vec<_> = state.conditions.iter().map(|condition| (&condition.kind, condition.level)).collect();
    assert_eq!(kinds, [(&ConditionKind::NewerSessions { count: 1 }, Level::Attention)]);
    assert!(record.join("record.json").is_file(), "its record is left for the daemon that can show it");
}

/// A holder played by the test under `name`: it says `hello` and gives back
/// the tag of the first frame it hears, `None` for the connection closed.
#[cfg(unix)]
fn fake_holder(_name: &str, socket: &std::path::Path, hello: Vec<u8>) -> std::thread::JoinHandle<Option<u8>> {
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

/// On Windows the name is an empty marker, and the pipe it names is the
/// test's own.
#[cfg(windows)]
fn fake_holder(name: &str, socket: &std::path::Path, hello: Vec<u8>) -> std::thread::JoinHandle<Option<u8>> {
    let pipe_name = molf_hold::pipe::name(name).unwrap();
    let pipe = molf_hold::pipe::Server::new(&pipe_name).unwrap().instance(true).unwrap();
    std::fs::write(socket, b"").unwrap();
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

/// A process the test started on its own, which no daemon may touch.
#[cfg(unix)]
fn bystander() -> std::process::Child {
    std::process::Command::new("sleep").arg("60").spawn().unwrap()
}

/// The holders' pids, by what they were started with — for the test to
/// stop one as a wedge would. The daemon itself never looks.
#[cfg(unix)]
fn holder_pids(daemon: &Daemon) -> Vec<i32> {
    let out = std::process::Command::new("pgrep").arg("-f").arg(daemon.dirs.holders()).output().expect("pgrep");
    String::from_utf8_lossy(&out.stdout).lines().filter_map(|pid| pid.trim().parse().ok()).collect()
}

/// Alive and not a zombie waiting for its reaper.
#[cfg(unix)]
fn alive(pid: i32) -> bool {
    if unsafe { libc::kill(pid, 0) } != 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat"))
        && stat.rsplit_once(") ").is_some_and(|(_, rest)| rest.starts_with('Z'))
    {
        return false;
    }
    true
}

/// A name nobody listens under is removed, and that is all: no process is
/// signalled — not one the test runs beside, whatever its pid.
#[cfg(unix)]
#[test]
fn a_stale_name_is_removed_and_nothing_is_signalled() {
    let temp = temp_dir("molf-t");
    let dirs = dirs_of(&temp);
    std::fs::create_dir_all(dirs.holders()).unwrap();
    let stale = molf_hold::holder_path(&dirs.holders(), &molf_hold::new_name());
    drop(std::os::unix::net::UnixListener::bind(&stale).unwrap());
    let mut bystander = bystander();
    let daemon = start_in(temp);
    assert!(!stale.exists(), "the stale name stayed");
    assert!(sessions(&connect(&daemon)).is_empty());
    assert!(bystander.try_wait().unwrap().is_none(), "a process nobody named was ended");
    let _ = bystander.kill();
    let _ = bystander.wait();
}

/// A holder that takes the connection and says nothing — stopped, here —
/// is ended through that connection once its time is up; its name goes,
/// and so does nothing else.
#[cfg(unix)]
#[test]
fn a_holder_that_says_nothing_is_ended_after_its_time() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.spawn_program(&tmp(), Some(sh()), &["-c", "exec sleep 60"]);
    let [holder] = holder_pids(&daemon)[..] else { panic!("one holder: {:?}", holder_pids(&daemon)) };
    daemon.hub.crash();
    gone(&daemon);
    unsafe { libc::kill(holder, libc::SIGSTOP) };
    let mut bystander = bystander();
    let quick = molf_server::Timing { holder_hello: Duration::from_millis(300), ..Default::default() };
    // Its record would bring the session back with a fresh shell (D336):
    // what is looked at here is the holder.
    forget_sessions(&daemon.dirs);
    let started = std::time::Instant::now();
    let daemon = start_timed_in(daemon.into_temp(), quick);
    assert!(started.elapsed() < Duration::from_secs(5), "waited {:?} for a silent holder", started.elapsed());
    assert!(until(|| !alive(holder)), "the silent holder lives");
    assert_eq!(holders(&daemon), 0, "its name stayed");
    assert!(sessions(&connect(&daemon)).is_empty());
    assert!(bystander.try_wait().unwrap().is_none(), "a process nobody named was ended");
    let _ = bystander.kill();
    let _ = bystander.wait();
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

/// A query answered a moment before the daemon crashed is not answered
/// again by the next one. The note saying how far the daemon had read went
/// at most once a second, and the next daemon replayed the tail after it as
/// live output: a crash within that second gave the program a second
/// `\e[?62;22c` as input — at a shell prompt, "62;22c" typed by nobody
/// (measured 2026-10-23). Now the note goes as soon as an answer does. Unix
/// only: Windows' console host answers this query itself.
#[cfg(unix)]
#[test]
fn a_query_answered_just_before_a_crash_is_not_answered_again() {
    let daemon = start();
    let peer = connect(&daemon);
    let script = "stty raw -echo; printf 'asking\\033[c'; exec cat -v";
    let session = peer.spawn_program(&tmp(), Some(sh()), &["-c", script]);
    let mut screen = peer.attach(session.id);
    // `cat -v` shows the answer: the daemon answered, and read all of it.
    assert!(peer.wait_for_text(session.id, &mut screen, "^[[?"), "{}", text_of(&screen));
    daemon.hub.crash();
    let daemon = again(daemon);
    let peer = connect(&daemon);
    let after = sessions(&peer);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "^[[?"), "{}", text_of(&screen));
    // Time for a second answer to come back through `cat -v`, were there one.
    std::thread::sleep(Duration::from_millis(500));
    peer.settle(session.id, &mut screen);
    let text = text_of(&screen);
    assert_eq!(text.matches("^[[?").count(), 1, "answered twice: {text}");
    peer.ok(Call::Kill { session: session.id, incarnation: after[0].incarnation, if_idle: false });
}

/// A query asked while no daemon listens is answered late, not lost: the
/// holder answers nothing (it parses no output), and the next daemon reads
/// the query in the tail as live output and answers it, once. A program
/// that waits less than the gap gives up first — a limit accepted, since
/// answering in the holder means parsing VT there.
#[cfg(unix)]
#[test]
fn a_query_asked_with_no_daemon_is_answered_by_the_next() {
    let daemon = start();
    let peer = connect(&daemon);
    let dir = tempfile::tempdir().unwrap();
    let go = dir.path().join("go");
    let script = format!(
        "stty raw -echo; while [ ! -e '{}' ]; do sleep 0.05; done; printf 'asking\\033[c'; exec cat -v",
        go.display()
    );
    let session = peer.spawn_program(&tmp(), Some(sh()), &["-c", &script]);
    let mut screen = peer.attach(session.id);
    peer.settle(session.id, &mut screen);
    daemon.hub.crash();
    gone(&daemon);
    std::fs::write(&go, "").unwrap();
    // The query sits in the holder's tail with nobody to answer it.
    std::thread::sleep(Duration::from_secs(1));
    let daemon = start_in(daemon.into_temp());
    let peer = connect(&daemon);
    let after = sessions(&peer);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "^[[?"), "{}", text_of(&screen));
    std::thread::sleep(Duration::from_millis(500));
    peer.settle(session.id, &mut screen);
    let text = text_of(&screen);
    assert_eq!(text.matches("^[[?").count(), 1, "answered twice: {text}");
    peer.ok(Call::Kill { session: session.id, incarnation: after[0].incarnation, if_idle: false });
}
