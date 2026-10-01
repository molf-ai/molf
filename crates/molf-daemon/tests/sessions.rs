//! Sessions over the wire: protocol, lifecycle and history (DM, PR).

mod common;

use common::*;
use molf_proto::*;

#[test]
fn typed_text_reaches_the_shell_and_its_output_comes_back_as_a_screen() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
    assert_eq!(session.incarnation, 1);
    let mut replica = peer.attach(session.id);
    peer.type_line(&session, "echo mar''ker-$((40+2))");
    assert!(peer.wait_for_text(session.id, &mut replica, "marker-42"), "{}", text_of(&replica));
}

/// D99: a call this daemon has never heard of comes from a broken peer, not a
/// newer one, and the connection ends with the frame that carried it.
#[test]
fn a_call_nobody_has_heard_of_ends_the_connection() {
    let daemon = start();
    let (mut raw, _) = molf_client::connect(&daemon.dirs.socket(), Encoding::Json, "raw").unwrap();
    raw.send(&serde_json::json!({"t": "request", "id": 1, "call": {"call": "teleport", "where": "mars"}})).unwrap();
    assert!(raw.recv_message::<ServerMessage>().is_err(), "no answer, and no connection either");
}

#[test]
fn a_snapshot_and_the_events_after_it_never_lose_a_session() {
    let daemon = start();
    let first = connect(&daemon);
    let before = first.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);

    let watcher = connect(&daemon);
    let CallResult::Sessions { sessions, .. } = watcher.call(Call::SubscribeSessions) else { panic!() };
    assert_eq!(sessions.iter().map(|s| s.id).collect::<Vec<_>>(), vec![before.id]);

    let after = first.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
    let added = watcher.wait_for(|u| match u {
        Update::SessionAdded { session } => Some(session.id),
        _ => None,
    });
    assert_eq!(added, Some(after.id));

    // A client that never subscribed is not told.
    let quiet = connect(&daemon);
    first.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(quiet.events.try_recv().is_err());
}

#[test]
fn input_for_a_process_that_is_no_longer_there_is_rejected_by_name() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
    let id = peer.client.input(session.id, session.incarnation + 7, InputEvent::Text { text: "rm -rf /".into() });
    let rejected = peer.wait_for(|u| match u {
        Update::InputRejected { input_id, error, .. } => Some((*input_id, error.code)),
        _ => None,
    });
    assert_eq!(rejected, Some((id, ErrorCode::StaleIncarnation)));

    let id = peer.client.input(SessionId(12345), 1, InputEvent::Text { text: "x".into() });
    let rejected = peer.wait_for(|u| match u {
        Update::InputRejected { input_id, error, .. } if *input_id == id => Some(error.code),
        _ => None,
    });
    assert_eq!(rejected, Some(ErrorCode::NoSuchSession));
}

#[test]
fn a_program_that_exits_at_once_leaves_no_session_to_restore() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.call(Call::SubscribeSessions);
    for _ in 0..20 {
        let session = peer.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &["-c", "exit 3"]);
        assert!(until(|| !daemon.hub.has_session(session.id)), "remaining sessions: {:?}", daemon.hub.sessions());
    }
    let CallResult::Sessions { sessions, .. } = peer.call(Call::ListSessions) else { panic!() };
    assert!(sessions.is_empty());
    daemon.hub.flush();
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(daemon.dirs.daemon_state_file()).unwrap()).unwrap();
    assert!(saved["sessions"].as_array().unwrap().is_empty());
}

#[test]
fn natural_exit_removes_the_session_and_rejects_restart() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.call(Call::SubscribeSessions);
    let session = peer.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
    let mut replica = peer.attach(session.id);
    peer.type_line(&session, "echo before-exit");
    assert!(peer.wait_for_text(session.id, &mut replica, "before-exit"));
    peer.type_line(&session, "exit 7");
    assert_eq!(
        peer.wait_for(|u| match u {
            Update::SessionRemoved { session: id } if *id == session.id => Some(*id),
            _ => None,
        }),
        Some(session.id)
    );
    assert!(!daemon.hub.has_session(session.id));
    assert_eq!(
        peer.error(Call::RestartSession { session: session.id, incarnation: 1, cwd: None }).code,
        ErrorCode::NoSuchSession
    );
    daemon.hub.flush();
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(daemon.dirs.daemon_state_file()).unwrap()).unwrap();
    assert!(saved["sessions"].as_array().unwrap().is_empty());
}

#[test]
fn natural_exit_without_any_gui_also_removes_the_session() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &["-c", "sleep 0.2; exit"]);
    drop(peer);
    assert!(until(|| !daemon.hub.has_session(session.id)), "remaining sessions: {:?}", daemon.hub.sessions());
    assert!(daemon.hub.sessions().is_empty());
}

#[test]
fn a_missing_folder_is_an_error_and_never_a_shell_somewhere_else() {
    let daemon = start();
    let peer = connect(&daemon);
    let request = Spawn {
        cwd: WirePath::from("/nonexistent/molf/folder"),
        program: None,
        args: vec![],
        cols: 80,
        rows: 24,
        name: None,
        colors: None,
        palette: None,
        accents: Default::default(),
    };
    assert_eq!(peer.error(Call::Spawn(request)).code, ErrorCode::Missing);
    let CallResult::Sessions { sessions, .. } = peer.call(Call::ListSessions) else { panic!() };
    assert!(sessions.is_empty(), "nothing was started in home or /");
}

#[test]
fn kill_removes_the_session_and_says_so() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.call(Call::SubscribeSessions);
    let session = peer.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
    assert_eq!(
        peer.error(Call::Kill { session: session.id, incarnation: 5, if_idle: false }).code,
        ErrorCode::StaleIncarnation
    );
    peer.ok(Call::Kill { session: session.id, incarnation: 1, if_idle: false });
    let removed = peer.wait_for(|u| match u {
        Update::SessionRemoved { session } => Some(*session),
        _ => None,
    });
    assert_eq!(removed, Some(session.id));
    assert_eq!(
        peer.error(Call::Kill { session: session.id, incarnation: 1, if_idle: false }).code,
        ErrorCode::NoSuchSession
    );
}

/// D115: closing the tab of an unpinned session asks the daemon to end it
/// only if nothing but a shell at its prompt would go.
#[test]
fn kill_if_idle_spares_a_running_program_and_names_it() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.call(Call::SubscribeSessions);
    let busy = |error: CallError| {
        assert_eq!(error.code, ErrorCode::Refused, "{error:?}");
        let details = error.details.unwrap_or_default();
        assert_eq!(details.reason, Some(RefusedReason::ProgramRunning));
        details.program.unwrap_or_default().into_string()
    };

    // An interactive shell has job control: what it runs is a group of its own.
    let shell = peer.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &["-i"]);
    peer.type_line(&shell, "sleep 30");
    // Asked too early the answer is "idle", and the session would go: the
    // shell is given time to start the program.
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(busy(peer.error(Call::Kill { session: shell.id, incarnation: 1, if_idle: true })), "sleep 30");
    assert!(listed(&peer).contains(&shell.id), "refused, and alive");

    // A session started with a program that is no shell is that program.
    let program = peer.spawn_program(std::path::Path::new("/tmp"), Some("sleep"), &["30"]);
    assert_eq!(busy(peer.error(Call::Kill { session: program.id, incarnation: 1, if_idle: true })), "sleep 30");

    // A shell at its prompt goes without a question.
    let idle = peer.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &["-i"]);
    assert!(until(|| matches!(
        peer.call(Call::Kill { session: idle.id, incarnation: 1, if_idle: true }),
        CallResult::Ok
    )));
    assert!(!listed(&peer).contains(&idle.id));
}

fn listed(peer: &Peer) -> Vec<SessionId> {
    let CallResult::Sessions { sessions } = peer.call(Call::ListSessions) else { panic!() };
    sessions.iter().map(|s| s.id).collect()
}

#[test]
fn an_observer_looks_and_does_not_touch() {
    let daemon = start();
    let gui = connect(&daemon);
    gui.ok(Call::RegisterGui);
    let session = gui.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
    gui.attach(session.id);

    let watcher = connect(&daemon);
    let CallResult::Screen { .. } = watcher.call(Call::Attach {
        session: session.id,
        cols: 20,
        rows: 5,
        interval_ms: None,
        observer: false,
        overscan: 0,
    }) else {
        panic!()
    };
    // Not the GUI, so an observer whatever it asked for (DM8): the geometry
    // the person sees did not move.
    let CallResult::Sessions { sessions, .. } = watcher.call(Call::ListSessions) else { panic!() };
    assert_eq!((sessions[0].cols, sessions[0].rows), (80, 24));
    let refused = watcher.error(Call::Resize { session: session.id, cols: 20, rows: 5, overscan: 0 });
    assert_eq!(refused.reason(), Some(RefusedReason::Observer));
    let refused = watcher.error(Call::Scroll { session: session.id, to: ScrollTo::Top });
    assert_eq!(refused.reason(), Some(RefusedReason::Observer));
}

#[test]
fn the_gui_seat_is_taken_once_and_open_window_goes_to_its_holder() {
    let daemon = start();
    let gui = connect(&daemon);
    let late = connect(&daemon);
    gui.ok(Call::RegisterGui);
    assert_eq!(late.error(Call::RegisterGui).reason(), Some(RefusedReason::GuiAlreadyRegistered));

    // The loser hands its request to the winner (A4).
    let asker = late.client.clone();
    let answer = std::thread::spawn(move || {
        asker.call_blocking(Call::OpenWindow { request_id: "req-1".into(), cwd: Some(WirePath::from("/tmp")) }, WAIT)
    });
    let asked = gui.wait_for(|u| match u {
        Update::OpenWindow { request_id, cwd } => Some((request_id.clone(), cwd.clone())),
        _ => None,
    });
    assert_eq!(asked, Some(("req-1".to_string(), Some(WirePath::from("/tmp")))));
    gui.ok(Call::WindowOpened { request_id: "req-1".into() });
    assert!(matches!(answer.join().unwrap(), CallResult::Ok));
    // The same request again does not open a second window.
    late.ok(Call::OpenWindow { request_id: "req-1".into(), cwd: Some(WirePath::from("/tmp")) });
    assert!(gui.events.try_recv().is_err());

    // The seat is free again once its holder is gone.
    drop(gui);
    assert!(until(|| matches!(late.call(Call::RegisterGui), CallResult::Ok)));
}

/// A4: a second `molf DIR` whose window the GUI never confirms — because the
/// GUI died — is told the outcome is unknown instead of waiting for ever.
#[test]
fn a_window_request_is_answered_when_the_gui_dies_before_opening_it() {
    let daemon = start();
    let gui = connect(&daemon);
    gui.ok(Call::RegisterGui);
    let asker = connect(&daemon);
    let client = asker.client.clone();
    let answer = std::thread::spawn(move || {
        client.call_blocking(Call::OpenWindow { request_id: "req-1".into(), cwd: None }, WAIT)
    });
    assert!(gui.wait_for(|u| matches!(u, Update::OpenWindow { .. }).then_some(())).is_some());
    drop(gui);
    match answer.join().unwrap() {
        CallResult::Error(error) => {
            assert_eq!(error.code, ErrorCode::Unknown);
            assert_ne!(error.message.as_deref(), Some("no answer in time"), "the daemon answered, not the timeout");
        }
        other => panic!("expected unknown, got {other:?}"),
    }
}

#[test]
fn json_and_msgpack_clients_see_the_same_daemon() {
    let daemon = start();
    let packed = connect_as(&daemon, Encoding::MessagePack);
    let plain = connect_as(&daemon, Encoding::Json);
    let session = packed.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
    let CallResult::Sessions { sessions, .. } = plain.call(Call::ListSessions) else { panic!() };
    assert_eq!(sessions[0].id, session.id);
    assert_eq!(packed.client.hello.run, plain.client.hello.run);
}

/// DM4 and DM13: an explicit stop writes the sessions down as they are, and
/// the next daemon brings them back like after a crash — clean shells in the
/// same folders.
#[test]
fn after_shutdown_the_next_daemon_brings_the_sessions_back() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
    peer.ok(Call::Shutdown);
    assert!(peer.wait_for(|u| matches!(u, Update::ShuttingDown).then_some(())).is_some(), "said before leaving");
    assert!(until(|| daemon.hub.has_left()), "the daemon left");
    drop(peer);
    let next = start_in(daemon.into_temp());
    let peer = connect(&next);
    let CallResult::Sessions { sessions } = peer.call(Call::ListSessions) else { panic!() };
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, session.id);
    assert!(sessions[0].lifecycle.is_running());
    assert!(sessions[0].history_lost);
}

#[test]
fn after_a_crash_the_next_daemon_adopts_the_program_and_its_screen() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.ok(Call::RegisterGui);
    let session = peer.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
    let mut replica = peer.attach(session.id);
    peer.type_line(&session, "echo before-the-crash; echo pid=$$");
    assert!(peer.wait_for_text(session.id, &mut replica, "pid="));
    let before = replica
        .screen
        .rows
        .iter()
        .map(|row| row.iter().map(|span| span.text.as_str()).collect::<String>())
        .collect::<Vec<_>>();
    drop(peer);
    let next = start_in(daemon.crash());
    let peer = connect(&next);
    peer.ok(Call::RegisterGui);
    let CallResult::Sessions { sessions } = peer.call(Call::ListSessions) else { panic!() };
    assert_eq!(sessions.len(), 1);
    assert_eq!((sessions[0].id, sessions[0].incarnation), (session.id, session.incarnation));
    assert!(!sessions[0].history_lost, "the screen came back with the program");
    let mut replica = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut replica, "before-the-crash"));
    let after = replica
        .screen
        .rows
        .iter()
        .map(|row| row.iter().map(|span| span.text.as_str()).collect::<String>())
        .collect::<Vec<_>>();
    assert_eq!(after, before);
    peer.type_line(&sessions[0], "echo still-the-same-shell");
    assert!(peer.wait_for_text(session.id, &mut replica, "still-the-same-shell"));
}

#[test]
fn a_program_that_ended_while_no_daemon_ran_is_gone_from_the_next() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &["-c", "sleep 0.5"]);
    drop(peer);
    let temp = daemon.crash();
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let next = start_in(temp);
    let peer = connect(&next);
    assert!(until(
        || matches!(peer.call(Call::ListSessions), CallResult::Sessions { sessions } if sessions.iter().all(|s| s.id != session.id))
    ));
}

#[test]
fn connection_queue_stats_are_available_in_both_encodings() {
    let daemon = start();
    for encoding in [Encoding::Json, Encoding::MessagePack] {
        let peer = connect_as(&daemon, encoding);
        assert!(matches!(peer.call(Call::ListSessions), CallResult::Sessions { .. }));
        let CallResult::ConnectionStats { pending_messages, high_water_messages } = peer.call(Call::ConnectionStats)
        else {
            panic!("missing stats")
        };
        assert_eq!(pending_messages, 0);
        assert!(high_water_messages >= 1);
    }
}

/// T11 and DM13: colours sent after the session started — as a restored one
/// gets them — reach the window's copy of the screen.
#[test]
fn colours_set_later_reach_the_screen() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.ok(Call::RegisterGui);
    let session = peer.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
    let mut replica = peer.attach(session.id);
    peer.ok(Call::SetColors {
        session: session.id,
        fg: 0x102030,
        bg: 0xf0f1f2,
        palette: None,
        accents: Default::default(),
    });
    let deadline = std::time::Instant::now() + WAIT;
    while replica.screen.bg != 0xf0f1f2 && std::time::Instant::now() < deadline {
        if let Some(delta) = peer.wait_for(|u| match u {
            Update::Screen { delta } if delta.session == session.id => Some(delta.clone()),
            _ => None,
        }) {
            let _ = replica.apply(&delta);
        }
    }
    assert_eq!((replica.screen.fg, replica.screen.bg), (0x102030, 0xf0f1f2));
}

#[test]
fn the_whole_theme_reaches_the_screen_and_the_next_session_starts_in_it() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.ok(Call::RegisterGui);
    let accents = molf_proto::Accents {
        cursor: Some(0xeaeaea),
        cursor_text: Some(0x000000),
        selection_bg: Some(0x4e6a78),
        selection_fg: Some(0xe7ebed),
    };
    let first = peer.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
    let mut replica = peer.attach(first.id);
    peer.ok(Call::SetColors { session: first.id, fg: 0xe7ebed, bg: 0x1d262a, palette: None, accents });
    let settle = |replica: &mut molf_proto::ScreenReplica, session| {
        let deadline = std::time::Instant::now() + WAIT;
        while replica.screen.accents != accents && std::time::Instant::now() < deadline {
            if let Some(delta) = peer.wait_for(|u| match u {
                Update::Screen { delta } if delta.session == session => Some(delta.clone()),
                _ => None,
            }) {
                let _ = replica.apply(&delta);
            }
        }
    };
    settle(&mut replica, first.id);
    assert_eq!(replica.screen.accents, accents);

    let second = peer.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
    let mut replica = peer.attach(second.id);
    settle(&mut replica, second.id);
    assert_eq!((replica.screen.bg, replica.screen.accents), (0x1d262a, accents));
}

/// DM1: nothing answers, so the client calls the launcher it was handed —
/// once, while the daemon it started comes up — and connects to what the
/// launcher started. The client itself knows no executable.
#[test]
fn the_client_starts_a_daemon_through_the_launcher_it_is_given() {
    use std::sync::{Arc, Mutex, atomic::AtomicBool};

    let temp = tempfile::Builder::new().prefix("molf-t").tempdir_in("/tmp").expect("temp dir");
    let dirs = molf_platform::Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    let started: Arc<Mutex<Vec<molf_daemon::InProcess>>> = Arc::default();
    let launcher = {
        let (dirs, started) = (dirs.clone(), started.clone());
        move || {
            started.lock().unwrap().push(molf_daemon::run_in_process(dirs.clone())?);
            Ok(())
        }
    };
    let (_framed, _hello) =
        molf_client::connect_or_start(&dirs.socket(), Encoding::Json, "test", launcher, &AtomicBool::new(false))
            .expect("connected");
    assert_eq!(started.lock().unwrap().len(), 1);

    let again = molf_client::connect_or_start(
        &dirs.socket(),
        Encoding::Json,
        "test",
        || panic!("a running daemon is not started again"),
        &AtomicBool::new(false),
    );
    assert!(again.is_ok());
}

/// A connection that never finishes its handshake counts as a client, and a
/// client keeps the daemon from leaving: it is dropped instead of kept.
#[test]
fn a_connection_that_never_says_hello_is_dropped() {
    use std::io::Read as _;
    let daemon = start();
    let mut stray = std::os::unix::net::UnixStream::connect(daemon.dirs.socket()).unwrap();
    stray.set_read_timeout(Some(WAIT)).unwrap();
    // Closed by the daemon — at the end of the wait, or at once by a daemon
    // already leaving — and not timed out here.
    match stray.read(&mut [0u8; 64]) {
        Ok(0) => {}
        Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
        other => panic!("the connection was kept: {other:?}"),
    }
}

/// TR3: the tray looks and does not keep the daemon. With only a watcher
/// connected and no pty the daemon leaves. That the watcher then hears it go
/// is the process's exit, which a daemon inside a test does not do.
#[test]
fn a_watcher_does_not_keep_the_daemon() {
    let daemon = start();
    let window = connect(&daemon);
    let watcher = connect_watcher(&daemon);
    let CallResult::Sessions { sessions } = watcher.call(Call::SubscribeSessions) else { panic!() };
    assert!(sessions.is_empty());
    std::thread::sleep(std::time::Duration::from_millis(1500));
    assert!(!daemon.hub.has_left(), "a window keeps it");
    drop(window);
    assert!(until(|| daemon.hub.has_left()), "the watcher alone did not keep it");
}
