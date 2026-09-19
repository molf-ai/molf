//! Sessions over the wire: what TS6 asks of protocol, lifecycle and history.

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

#[test]
fn a_call_nobody_has_heard_of_is_answered_unsupported() {
    let daemon = start();
    let peer = connect(&daemon);
    assert_eq!(peer.error(Call::Unknown).code, ErrorCode::Unsupported);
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
fn a_program_that_exits_at_once_is_an_exited_session_not_a_lost_one() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.call(Call::SubscribeSessions);
    let session = peer.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &["-c", "exit 3"]);
    assert!(until(|| {
        let CallResult::Sessions { sessions, .. } = peer.call(Call::ListSessions) else { return false };
        sessions.iter().any(|s| s.id == session.id && s.lifecycle == Lifecycle::Exited { code: 3 })
    }));
}

#[test]
fn restart_keeps_the_old_output_above_a_rule_and_starts_clean() {
    let daemon = start();
    let peer = connect(&daemon);
    // Leaves mouse reporting on and then dies: exactly what must not leak
    // into the shell that comes next (ST4).
    let session = peer.spawn_program(
        std::path::Path::new("/tmp"),
        Some("/bin/sh"),
        &["-c", "printf 'before-the-restart\\n\\033[?1000h'; exit 0"],
    );
    let mut replica = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut replica, "before-the-restart"));
    assert!(until(|| daemon.hub.get(session.id).is_some_and(|e| !e.has_process())));

    // A restart aimed at a process that is not the one there is refused.
    let stale = peer.error(Call::RestartSession { session: session.id, expected_incarnation: 9, cwd: None });
    assert_eq!(stale.code, ErrorCode::StaleIncarnation);

    let CallResult::Spawned { session: restarted } =
        peer.call(Call::RestartSession { session: session.id, expected_incarnation: 1, cwd: None })
    else {
        panic!("restart refused")
    };
    assert_eq!(restarted.id, session.id, "the same session");
    assert_eq!(restarted.incarnation, 2, "another process");
    assert!(restarted.lifecycle.is_running());

    let mut replica = peer.attach(session.id);
    peer.type_line(&restarted, "echo after-the-restart");
    assert!(peer.wait_for_text(session.id, &mut replica, "after-the-restart"));
    let text = text_of(&replica);
    let (old, new) = (text.find("before-the-restart").expect("old output kept"), text.find("after-the-restart").unwrap());
    assert!(old < new);
    assert!(text[old..new].contains('─'), "a rule between the runs:\n{text}");
    let live = daemon.hub.get(session.id).unwrap().live().unwrap();
    assert!(!live.mouse_reporting(), "modes of the dead process are gone");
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
        home: None,
        name: None,
        colors: None,
        palette: None,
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
        peer.error(Call::Kill { session: session.id, expected_incarnation: Some(5) }).code,
        ErrorCode::StaleIncarnation
    );
    peer.ok(Call::Kill { session: session.id, expected_incarnation: Some(1) });
    let removed = peer.wait_for(|u| match u {
        Update::SessionRemoved { session } => Some(*session),
        _ => None,
    });
    assert_eq!(removed, Some(session.id));
    assert_eq!(peer.error(Call::Kill { session: session.id, expected_incarnation: None }).code, ErrorCode::NoSuchSession);
}

#[test]
fn an_observer_looks_and_does_not_touch() {
    let daemon = start();
    let gui = connect(&daemon);
    gui.ok(Call::RegisterGui);
    let session = gui.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
    gui.attach(session.id);

    let watcher = connect(&daemon);
    let CallResult::Screen { .. } =
        watcher.call(Call::Attach { session: session.id, cols: 20, rows: 5, interval_ms: None, observer: false })
    else {
        panic!()
    };
    // Not the GUI, so an observer whatever it asked for (DM10): the geometry
    // the person sees did not move.
    let CallResult::Sessions { sessions, .. } = watcher.call(Call::ListSessions) else { panic!() };
    assert_eq!((sessions[0].cols, sessions[0].rows), (80, 24));
    let refused = watcher.error(Call::Resize { session: session.id, cols: 20, rows: 5 });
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

#[test]
fn json_and_msgpack_clients_see_the_same_daemon() {
    let daemon = start();
    let packed = connect_as(&daemon, Encoding::MessagePack, ALL);
    let plain = connect_as(&daemon, Encoding::Json, ALL);
    let session = packed.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
    let CallResult::Sessions { sessions, .. } = plain.call(Call::ListSessions) else { panic!() };
    assert_eq!(sessions[0].id, session.id);
    assert_eq!(packed.client.hello.run, plain.client.hello.run);
}
