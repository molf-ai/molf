//! Sessions over the wire: protocol, lifecycle and history (DM, PR).

mod common;

use common::*;
use molf_proto::*;

#[test]
fn typed_text_reaches_the_shell_and_its_output_comes_back_as_a_screen() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&common::tmp(), Some(common::sh()), &[]);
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
    let (mut raw, _) =
        molf_client::connect(&daemon.dirs.socket(), Encoding::Json, molf_proto::ClientHello::window("raw")).unwrap();
    raw.send(&serde_json::json!({"t": "request", "id": 1, "call": {"call": "teleport", "where": "mars"}})).unwrap();
    assert!(raw.recv_message::<ServerMessage>().is_err(), "no answer, and no connection either");
}

#[test]
fn a_snapshot_and_the_events_after_it_never_lose_a_session() {
    let daemon = start();
    let first = connect(&daemon);
    let before = first.spawn_program(&common::tmp(), Some(common::sh()), &[]);

    let watcher = connect(&daemon);
    let CallResult::State(DaemonState { sessions, .. }) = watcher.call(Call::Subscribe) else { panic!() };
    assert_eq!(sessions.iter().map(|s| s.id).collect::<Vec<_>>(), vec![before.id]);

    let after = first.spawn_program(&common::tmp(), Some(common::sh()), &[]);
    let added = watcher.wait_for(|u| match u {
        Update::SessionAdded { session } => Some(session.id),
        _ => None,
    });
    assert_eq!(added, Some(after.id));

    // A client that never subscribed is not told.
    let quiet = connect(&daemon);
    first.spawn_program(&common::tmp(), Some(common::sh()), &[]);
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(quiet.events.try_recv().is_err());
}

#[test]
fn input_for_a_process_that_is_no_longer_there_is_rejected_by_name() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&common::tmp(), Some(common::sh()), &[]);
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

/// D217: a key let go and a focus change after the shell is gone are not
/// what the person typed — the Enter of `exit` is let go a moment after the
/// shell ended. They are dropped; a key pressed there is still refused.
#[test]
fn letting_go_of_a_key_after_the_end_is_not_refused() {
    let daemon = start();
    let peer = connect(&daemon);
    let gone = SessionId(54321);
    let release = KeyInput { key: "enter".into(), mods: 0, text: None, action: KeyAction::Release };
    peer.client.input(gone, 1, InputEvent::Key(release));
    peer.client.input(gone, 1, InputEvent::Focus { focused: false });
    let pressed = peer.client.input(gone, 1, InputEvent::Text { text: "x".into() });
    let first = peer.wait_for(|u| match u {
        Update::InputRejected { input_id, .. } => Some(*input_id),
        _ => None,
    });
    assert_eq!(first, Some(pressed), "the first refusal is of the text, not of what came before it");
}

#[test]
fn a_program_that_exits_at_once_leaves_no_session() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.call(Call::Subscribe);
    for _ in 0..20 {
        let session = peer.spawn_program(&common::tmp(), Some(common::sh()), &["-c", "exit 3"]);
        assert!(until(|| !daemon.hub.has_session(session.id)), "remaining sessions: {:?}", daemon.hub.sessions());
    }
    let CallResult::Sessions { sessions, .. } = peer.call(Call::ListSessions) else { panic!() };
    assert!(sessions.is_empty());
}

#[test]
fn natural_exit_removes_the_session() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.call(Call::Subscribe);
    let session = peer.spawn_program(&common::tmp(), Some(common::sh()), &[]);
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
}

#[test]
fn natural_exit_without_any_gui_also_removes_the_session() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&common::tmp(), Some(common::sh()), &["-c", "sleep 0.2; exit"]);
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
    };
    assert_eq!(peer.error(Call::Spawn(request)).code, ErrorCode::Missing);
    let CallResult::Sessions { sessions, .. } = peer.call(Call::ListSessions) else { panic!() };
    assert!(sessions.is_empty(), "nothing was started in home or /");
}

#[test]
fn kill_removes_the_session_and_says_so() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.call(Call::Subscribe);
    let session = peer.spawn_program(&common::tmp(), Some(common::sh()), &[]);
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
    peer.call(Call::Subscribe);
    let busy = |error: CallError| {
        assert_eq!(error.code, ErrorCode::Refused, "{error:?}");
        let details = error.details.unwrap_or_default();
        assert_eq!(details.reason, Some(RefusedReason::ProgramRunning));
        details.program.unwrap_or_default().into_string()
    };

    // An interactive shell has job control: what it runs is a group of its own.
    // On Windows `cmd.exe`, whose programs are its children: what Git Bash
    // runs is found on the session's console, which a process with a
    // console of its own — this test — cannot read (molf-session checks
    // that part, from a process without one).
    #[cfg(unix)]
    let (shell, typed) = (peer.spawn_program(&common::tmp(), Some(common::sh()), &["-i"]), "sleep 30");
    #[cfg(windows)]
    let (shell, typed) = (peer.spawn_program(&common::tmp(), Some("cmd.exe"), &["/d", "/k"]), "ping -n 30 127.0.0.1");
    peer.type_line(&shell, typed);
    // Asked too early the answer is "idle", and the session would go: the
    // shell is given time to start the program.
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(busy(peer.error(Call::Kill { session: shell.id, incarnation: 1, if_idle: true })), typed);
    assert!(listed(&peer).contains(&shell.id), "refused, and alive");

    // A session started with a program that is no shell is that program.
    let program = peer.spawn_program(&common::tmp(), Some(&common::tool("sleep")), &["30"]);
    assert_eq!(busy(peer.error(Call::Kill { session: program.id, incarnation: 1, if_idle: true })), "sleep 30");

    // A shell at its prompt goes without a question.
    let idle = peer.spawn_program(&common::tmp(), Some(common::sh()), &["-i"]);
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
    let session = gui.spawn_program(&common::tmp(), Some(common::sh()), &[]);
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

/// D411, D412: the window feeds the tray through its daemon — the seat's
/// holder alone, and the feed goes when the holder does; a click in the
/// tray goes to the holder, and with none it waits for the next one.
#[test]
fn the_tray_hears_the_window_and_the_window_hears_the_tray() {
    let daemon = start();
    let gui = connect(&daemon);
    let other = connect(&daemon);
    let tray = connect_watcher(&daemon);
    let fed = |peer: &Peer| {
        peer.wait_for(|u| match u {
            Update::TrayFeed(feed) => Some(feed.clone()),
            _ => None,
        })
    };
    let shown = |peer: &Peer| {
        peer.wait_for(|u| match u {
            Update::ShowInWindow { what } => Some(what.clone()),
            _ => None,
        })
    };
    tray.ok(Call::WatchTrayFeed);
    assert_eq!(fed(&tray), Some(TrayFeed::default()), "what there is, at once");

    let feed = TrayFeed {
        here: vec![Filed { session: SessionId(1), project: "flof".into() }],
        hosts: Vec::new(),
        window: Some(std::process::id()),
    };
    assert_eq!(gui.error(Call::FeedTray(feed.clone())).reason(), Some(RefusedReason::NoGui));
    gui.ok(Call::RegisterGui);
    assert_eq!(other.error(Call::FeedTray(feed.clone())).reason(), Some(RefusedReason::GuiAlreadyRegistered));
    gui.ok(Call::FeedTray(feed.clone()));
    assert_eq!(fed(&tray), Some(feed.clone()));

    let what = InWindow::Session { host: Some("opolelink".into()), session: SessionId(9) };
    tray.ok(Call::ShowInWindow { what: what.clone() });
    assert_eq!(shown(&gui), Some(what));

    // The window process went: what it saw goes with it.
    drop(gui);
    assert_eq!(fed(&tray), Some(TrayFeed::default()));
    let refused = tray.error(Call::ShowInWindow { what: InWindow::Settings });
    assert_eq!(refused.reason(), Some(RefusedReason::NoGui), "the tray starts a window on this");
    assert!(until(|| matches!(other.call(Call::RegisterGui), CallResult::Ok)));
    assert_eq!(shown(&other), Some(InWindow::Settings), "the next window shows what was clicked");

    // The tray is this machine's: a window afar neither feeds nor watches it.
    let afar = connect_afar(&daemon);
    assert_eq!(afar.error(Call::WatchTrayFeed).reason(), Some(RefusedReason::LocalOnly));
    assert_eq!(afar.error(Call::FeedTray(feed)).reason(), Some(RefusedReason::LocalOnly));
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

/// T5: what a program copies goes to the GUI, whose clipboard it is, and to
/// nobody else listening.
#[test]
fn a_clipboard_write_goes_to_the_gui_only() {
    let daemon = start();
    let gui = connect(&daemon);
    gui.ok(Call::RegisterGui);
    let other = connect(&daemon);
    other.call(Call::Subscribe);
    // "copied" and "picked" in base64, then a title as a marker that both
    // writes are behind us.
    let script = "printf '\\033]52;c;Y29waWVk\\007\\033]52;p;cGlja2Vk\\007\\033]0;done\\007'; exec sleep 30";
    let session = gui.spawn_program(&common::tmp(), Some(common::sh()), &["-c", script]);

    let copied = |u: &Update| match u {
        Update::Clipboard { session: id, primary, text } if *id == session.id => Some((*primary, text.clone())),
        _ => None,
    };
    assert_eq!(gui.wait_for(copied), Some((false, "copied".to_string())));
    assert_eq!(gui.wait_for(copied), Some((true, "picked".to_string())));

    let titled = |u: &Update| matches!(u, Update::Meta(meta) if meta.title.as_deref() == Some("done")).then_some(());
    // One connection keeps its order: a write that leaked to it would come
    // before the title.
    let first = other.wait_for(|u| copied(u).map(Err).or_else(|| titled(u).map(Ok)));
    assert_eq!(first, Some(Ok(())));
}

#[test]
fn json_and_msgpack_clients_see_the_same_daemon() {
    let daemon = start();
    let packed = connect_as(&daemon, Encoding::MessagePack);
    let plain = connect_as(&daemon, Encoding::Json);
    let session = packed.spawn_program(&common::tmp(), Some(common::sh()), &[]);
    let CallResult::Sessions { sessions, .. } = plain.call(Call::ListSessions) else { panic!() };
    assert_eq!(sessions[0].id, session.id);
    assert_eq!(packed.client.hello.run, plain.client.hello.run);
}

/// DM4 and DM13 with `terminal.restore` off (D296): the sessions end with
/// the daemon that held them, and the next one starts with none — a
/// `state.json` an older build left behind included. With it on, they come
/// back: `tests/restore.rs`.
#[test]
fn after_shutdown_the_next_daemon_starts_with_no_sessions() {
    let daemon = start();
    std::fs::create_dir_all(&daemon.dirs.config).unwrap();
    std::fs::write(daemon.dirs.daemon_file(), r#"{ "terminal": { "restore": false } }"#).unwrap();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&common::tmp(), Some(common::sh()), &[]);
    peer.ok(Call::Shutdown);
    assert!(peer.wait_for(|u| matches!(u, Update::ShuttingDown).then_some(())).is_some(), "said before leaving");
    assert!(until(|| daemon.hub.has_left()), "the daemon left");
    drop(peer);
    let old = format!(r#"{{"version":1,"sessions":[{{"id":{},"cwd":"/tmp"}}]}}"#, session.id.0);
    std::fs::create_dir_all(daemon.dirs.state.join("daemon")).unwrap();
    std::fs::write(daemon.dirs.state.join("daemon/state.json"), old).unwrap();
    let next = start_in(daemon.into_temp());
    let peer = connect(&next);
    let CallResult::Sessions { sessions } = peer.call(Call::ListSessions) else { panic!() };
    assert!(sessions.is_empty(), "{sessions:?}");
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

/// DM1: nothing answers, so the client calls the launcher it was handed —
/// once, while the daemon it started comes up — and connects to what the
/// launcher started. The client itself knows no executable.
#[test]
fn the_client_starts_a_daemon_through_the_launcher_it_is_given() {
    use std::sync::{Arc, Mutex};

    let temp = common::temp_dir("molf-t");
    let dirs = molf_platform::Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    let started: Arc<Mutex<Vec<molf_server::InProcess>>> = Arc::default();
    let launcher = {
        let (dirs, started) = (dirs.clone(), started.clone());
        move || {
            started.lock().unwrap().push(molf_server::run_in_process(dirs.clone())?);
            Ok(())
        }
    };
    let mut launch = launcher;
    let stream =
        molf_client::daemon::ensure(&dirs, "test", Some(&mut launch), false, &molf_client::daemon::Wait::default())
            .expect("a daemon");
    let (_framed, _hello) = molf_client::over(stream, Encoding::Json, ClientHello::window("test")).expect("connected");
    assert_eq!(started.lock().unwrap().len(), 1);

    let mut never = || panic!("a running daemon is not started again");
    let again =
        molf_client::daemon::ensure(&dirs, "test", Some(&mut never), false, &molf_client::daemon::Wait::default());
    assert!(again.is_ok());
}

/// A daemon of this build holds the lock and has not bound its socket yet —
/// its login shell is slow (D208): the client waits for it rather than
/// starting a second one that would only lose the race for the lock.
#[test]
fn a_daemon_on_its_way_is_waited_for_not_started_again() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let temp = common::temp_dir("molf-t");
    let dirs = molf_platform::Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    dirs.ensure_runtime().unwrap();
    let lock =
        std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(dirs.lock()).unwrap();
    assert!(molf_platform::running::try_lock(&lock, true).unwrap());
    std::fs::write(dirs.lock(), molf_platform::running::record(std::process::id(), "test", "test")).unwrap();
    let binding = {
        let dirs = dirs.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            molf_server::run_in_process(dirs).expect("bound")
        })
    };
    let starts = AtomicUsize::new(0);
    let mut start = || {
        starts.fetch_add(1, Ordering::Relaxed);
        Ok(())
    };
    let stream =
        molf_client::daemon::ensure(&dirs, "test", Some(&mut start), false, &molf_client::daemon::Wait::default());
    let _daemon = binding.join().unwrap();
    assert!(stream.is_ok());
    assert_eq!(starts.load(Ordering::Relaxed), 0, "a second daemon was started");
    drop(lock);
}

/// The lock held by somebody, as a daemon holds it, with `record` in it.
fn hold_lock(dirs: &molf_platform::Dirs, record: &str) -> std::fs::File {
    dirs.ensure_runtime().unwrap();
    let lock =
        std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(dirs.lock()).unwrap();
    assert!(molf_platform::running::try_lock(&lock, true).unwrap());
    std::fs::write(dirs.lock(), record).unwrap();
    lock
}

/// D242: a daemon that has just taken the lock, before its record is
/// whole — here, the record a crashed one left — is neither named nor
/// replaced: it is waited for, and once it says it is of this build and
/// answers, it is joined.
#[test]
fn a_daemon_taking_the_lock_is_waited_for_not_named() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let temp = common::temp_dir("molf-t");
    let dirs = molf_platform::Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    let lock = hold_lock(&dirs, &molf_platform::running::record(i32::MAX as u32, "old-build", "old"));
    let binding = {
        let dirs = dirs.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            std::fs::write(dirs.lock(), molf_platform::running::record(std::process::id(), "test", "test")).unwrap();
            molf_server::run_in_process(dirs).expect("bound")
        })
    };
    let starts = AtomicUsize::new(0);
    let mut start = || {
        starts.fetch_add(1, Ordering::Relaxed);
        Ok(())
    };
    let stream = molf_client::daemon::ensure(&dirs, "test", Some(&mut start), false, &Default::default());
    let _daemon = binding.join().unwrap();
    assert!(stream.is_ok(), "{:?}", stream.err());
    assert_eq!(starts.load(Ordering::Relaxed), 0);
    drop(lock);
}

/// D242: the record is read again once a socket answers — the daemon that
/// answers may not be the one first read — and one of another protocol is
/// named, not spoken to.
#[test]
fn a_socket_that_answers_is_checked_for_its_build() {
    let temp = common::temp_dir("molf-t");
    let dirs = molf_platform::Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    let lock = hold_lock(&dirs, &molf_platform::running::record(std::process::id(), "test", "test"));
    let binding = {
        let dirs = dirs.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            std::fs::write(dirs.lock(), molf_platform::running::record(std::process::id(), "a1b2c3d", "other"))
                .unwrap();
            molf_server::run_in_process(dirs).expect("bound")
        })
    };
    let mut start = || Ok(());
    let stream = molf_client::daemon::ensure(&dirs, "test", Some(&mut start), false, &Default::default());
    let _daemon = binding.join().unwrap();
    assert!(
        matches!(&stream, Err(molf_client::daemon::NoDaemon::OtherBuild { build, .. }) if build == "a1b2c3d"),
        "{:?}",
        stream.map(drop)
    );
    drop(lock);
}

/// D286: a daemon of another build that speaks this protocol is joined,
/// not named — a window of last week keeps its sessions.
#[test]
fn a_daemon_of_another_build_and_this_protocol_is_joined() {
    let temp = common::temp_dir("molf-t");
    let dirs = molf_platform::Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    let lock = hold_lock(&dirs, &molf_platform::running::record(std::process::id(), "a1b2c3d", "test"));
    let _daemon = molf_server::run_in_process(dirs.clone()).expect("bound");
    let mut never = || panic!("a daemon that answers is not started again");
    let stream = molf_client::daemon::ensure(&dirs, "test", Some(&mut never), false, &Default::default());
    assert!(stream.is_ok(), "{:?}", stream.err());
    drop(lock);
}

/// DM1: with the lock free and no socket, the daemon is started, and
/// started once more after two seconds if the lock stays free — the one
/// before may have lost the lock to a daemon that was leaving.
#[test]
fn a_daemon_that_never_came_is_started_again() {
    use std::sync::{Arc, Mutex};

    let temp = common::temp_dir("molf-t");
    let dirs = molf_platform::Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    dirs.ensure_runtime().unwrap();
    let started: Arc<Mutex<Vec<molf_server::InProcess>>> = Arc::default();
    let mut starts = 0;
    let begun = std::time::Instant::now();
    let mut start = || {
        starts += 1;
        // The first start goes nowhere; the second serves.
        if starts == 2 {
            started.lock().unwrap().push(molf_server::run_in_process(dirs.clone())?);
        }
        Ok(())
    };
    let stream = molf_client::daemon::ensure(&dirs, "test", Some(&mut start), false, &Default::default());
    assert!(stream.is_ok());
    assert_eq!(starts, 2);
    assert!(begun.elapsed() >= std::time::Duration::from_secs(2), "started again only after two seconds");
}

/// A connection that never finishes its handshake counts as a client, and a
/// client keeps the daemon from leaving: it is dropped instead of kept.
#[test]
fn a_connection_that_never_says_hello_is_dropped() {
    use std::io::Read as _;
    let daemon = start();
    let mut stray = molf_platform::socket::UnixStream::connect(daemon.dirs.socket()).unwrap();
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
    let CallResult::State(DaemonState { sessions, .. }) = watcher.call(Call::Subscribe) else { panic!() };
    assert!(sessions.is_empty());
    std::thread::sleep(std::time::Duration::from_millis(1500));
    assert!(!daemon.hub.has_left(), "a window keeps it");
    drop(window);
    assert!(until(|| daemon.hub.has_left()), "the watcher alone did not keep it");
}
