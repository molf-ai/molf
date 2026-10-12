//! The line to this machine's daemon: seat, reconnect, the list in order with
//! the answers, a daemon of another build (A4, PR7, DM13, D223).

use super::*;

/// D105: a daemon stopped on purpose — from the tray or `molf --stop` — takes
/// every window with it.
#[gpui_kit::test]
fn a_daemon_stopped_on_purpose_closes_the_windows(cx: &mut TestAppContext) {
    let _window = start(cx, 1);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| shell.on_update(crate::gui::table::HERE, Update::ShuttingDown, cx))
    });
    cx.run_until_parked();
    assert!(cx.update(|cx| shell::shell(cx).read(cx).quitting()));
}

/// Calls are answered in their place among the updates: a session that the
/// daemon removes right after spawning it keeps no tab.
#[gpui_kit::test]
fn a_session_stopped_before_its_spawn_is_answered_leaves_no_tab(cx: &mut TestAppContext) {
    let _window = start(cx, 1);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let window = shell.model().windows()[0].id;
            shell.spawn_at(crate::gui::table::HERE, PathBuf::from("/"), Place::Window(window), cx);
            // Stopped before the window heard back: the daemon answers the
            // spawn, then says the session is gone, and the window takes
            // the two in that order.
            shell.request(
                crate::gui::table::HERE,
                Call::Kill { session: molf_proto::SessionId(2), incarnation: 1, if_idle: false },
                |_, _, _| {},
            );
        })
    });
    cx.run_until_parked();
    assert_eq!(terminal_tabs(&model(cx), 0), 1);
    assert_eq!(sessions(cx), vec![1]);
}

/// The daemon's problems are a whole set each time: a later set replaces the
/// earlier one, an empty one clears it (ST8).
#[gpui_kit::test]
fn the_daemons_problems_are_replaced_whole(cx: &mut TestAppContext) {
    let _window = start(cx, 1);
    let problems = |cx: &mut TestAppContext| {
        cx.update(|cx| shell::shell(cx).read(cx).daemon_problems_of(crate::gui::table::HERE).to_vec())
    };
    let say = |cx: &mut TestAppContext, problems: Vec<molf_proto::DaemonProblem>| {
        cx.update(|cx| {
            shell::shell(cx).update(cx, |shell, cx| {
                shell.on_update(
                    crate::gui::table::HERE,
                    Update::StateChanged(molf_proto::StateChange { problems: Some(problems), ..Default::default() }),
                    cx,
                )
            })
        });
    };
    let not_written = molf_proto::DaemonProblem::NetListen { listen: "wlan0:7600".into(), detail: "port taken".into() };
    let set_aside = molf_proto::DaemonProblem::NetIdentity {
        path: molf_proto::WirePath::new("/state/remote/key.pem"),
        detail: "EOF".into(),
    };
    say(cx, vec![not_written.clone(), set_aside]);
    assert_eq!(problems(cx).len(), 2);
    say(cx, vec![not_written.clone()]);
    assert_eq!(problems(cx), vec![not_written]);
    say(cx, Vec::new());
    assert!(problems(cx).is_empty());
}

/// Sends the stand-in's line a lost connection and a new one, the second
/// answered at `RegisterGui` with `register`.
fn reconnect_answered(cx: &mut TestAppContext, daemon: &Daemon, register: CallResult) {
    *daemon.0.register.borrow_mut() = Some(register);
    let events = daemon.0.events.borrow().clone().expect("connected");
    events.send(LinkEvent::Closed { intended: false });
    events.send(LinkEvent::Connected(None, Box::new(daemon.machine())));
    cx.run_until_parked();
}

fn link_state(cx: &mut TestAppContext) -> crate::gui::computer::line::LinkState {
    cx.update(|cx| shell::shell(cx).read(cx).link_state().clone())
}

/// A registration that failed because the line went down is not a lost seat:
/// the window keeps reconnecting, and the next connection takes the seat.
#[gpui_kit::test]
fn a_line_lost_while_registering_is_reconnected(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    start_with(cx, 1, daemon.clone());
    reconnect_answered(cx, &daemon, CallResult::Error(molf_proto::CallError::failed("connection closed")));
    assert_eq!(link_state(cx), crate::gui::computer::line::LinkState::Reconnecting);

    *daemon.0.register.borrow_mut() = None;
    cx.executor().advance_clock(crate::gui::computer::origin::RECONNECT_AFTER);
    cx.run_until_parked();
    assert_eq!(link_state(cx), crate::gui::computer::line::LinkState::Connected);
}

#[gpui_kit::test]
fn a_seat_held_by_another_window_process_is_said(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    start_with(cx, 1, daemon.clone());
    let refused = molf_proto::CallError::refused(molf_proto::RefusedReason::GuiAlreadyRegistered);
    reconnect_answered(cx, &daemon, CallResult::Error(refused));
    assert_eq!(link_state(cx), crate::gui::computer::line::LinkState::SeatTaken);
}

/// Another `molf` hands its request over between this process taking the
/// seat and receiving the list (A4): the window is opened once the layout is
/// restored, and the daemon is told, which is what lets the other process
/// leave. Found by the live layer, where `two_at_once` hung one run in five.
#[gpui_kit::test]
fn a_window_asked_for_before_the_list_is_opened_after_it(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    *daemon.0.before_list.borrow_mut() = vec![
        Update::OpenWindow { request_id: "raise".into(), cwd: None },
        Update::OpenWindow { request_id: "open".into(), cwd: Some(molf_proto::WirePath::new("/elsewhere")) },
    ];
    launch(cx, daemon.clone());

    let confirmed: Vec<String> = daemon
        .0
        .calls
        .borrow()
        .iter()
        .filter_map(|call| match call {
            Call::WindowOpened { request_id } => Some(request_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(confirmed, ["raise", "open"]);
    let layout = model(cx);
    assert_eq!(layout.windows().len(), 2, "the restored window and the one asked for");
    let opened = layout.windows()[1].tabs().find_map(|t| t.session()).expect("a terminal in the new window");
    let info = cx.update(|cx| shell::shell(cx).read(cx).session(opened).cloned());
    assert_eq!(info.expect("listed").cwd.as_path(), std::path::Path::new("/elsewhere"));
}

/// A program that exits before the daemon lists it is answered `Spawned`
/// and never announced: the window shows no row and no tab for it.
#[gpui_kit::test]
fn a_program_that_ended_before_it_was_listed_gets_no_tab(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    start_with(cx, 1, daemon.clone());
    daemon.0.exit_at_once.set(true);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let window = shell.model().windows()[0].id;
            shell.spawn_at(crate::gui::table::HERE, PathBuf::from("/"), Place::Window(window), cx);
        })
    });
    cx.run_until_parked();
    assert_eq!(sessions(cx), vec![1]);
    assert_eq!(terminal_tabs(&model(cx), 0), 1);
}

/// DM13: a new daemon has none of the sessions the saved layout shows. The
/// window comes back where it was, with a fresh shell instead of nothing.
#[gpui_kit::test]
fn a_saved_layout_whose_sessions_are_all_gone_gets_a_fresh_shell(cx: &mut TestAppContext) {
    let mut layout = molf_layout::Workspace::new();
    let window = layout.windows()[0].id;
    layout.open(SessionId::new(0, 41), Place::Window(window)).unwrap();
    let bounds = molf_layout::Bounds { x: 10.0, y: 20.0, width: 900.0, height: 600.0 };
    layout.set_bounds(window, bounds).unwrap();
    let windows = serde_json::json!({ "version": 1, "layout": layout }).to_string();
    let daemon = Daemon::default();
    launch_with_files(cx, daemon.clone(), None, Some(&windows));

    let layout = model(cx);
    assert_eq!(layout.windows().len(), 1);
    assert_eq!(layout.windows()[0].bounds, Some(bounds), "where it was");
    assert_eq!(layout.sessions().len(), 1, "one terminal");
    assert_ne!(layout.sessions()[0], SessionId::new(0, 41), "a new session, not the one written down");
    assert!(daemon.0.calls.borrow().iter().any(|call| matches!(call, Call::Spawn(_))));
}

/// DM13: a window that outlives its daemon finds none of its sessions at the
/// new one, and gets a fresh shell rather than stand empty.
#[gpui_kit::test]
fn a_new_daemon_with_none_of_the_sessions_gives_the_window_a_shell(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    start_with(cx, 2, daemon.clone());
    let old = model(cx).sessions();
    assert_eq!(old.len(), 2);
    daemon.0.sessions.borrow_mut().clear();
    let events = daemon.0.events.borrow().clone().expect("connected");
    events.send(LinkEvent::Closed { intended: false });
    events.send(LinkEvent::Connected(None, Box::new(daemon.machine())));
    cx.run_until_parked();

    let now = model(cx).sessions();
    assert_eq!(now.len(), 1, "one terminal");
    assert!(!old.contains(&now[0]), "a new session");
}

/// D217: input refused because the program ended is said once per run of
/// the session, by its name and its computer's; anything else refused
/// without words of its own names the computer.
#[gpui_kit::test]
fn an_ended_session_is_said_once_by_name(cx: &mut TestAppContext) {
    start(cx, 1);
    let ended = |input_id| Update::InputRejected {
        input_id,
        session: molf_proto::SessionId(1),
        incarnation: 1,
        error: molf_proto::CallError::refused(molf_proto::RefusedReason::Ended),
    };
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.on_update(crate::gui::table::HERE, ended(1), cx);
            shell.on_update(crate::gui::table::HERE, ended(2), cx);
        })
    });
    cx.run_until_parked();
    // Fluent may wrap a slot in isolation marks; the words are what count.
    let said: Vec<String> = cx
        .update(|cx| shell::shell(cx).read(cx).said.clone())
        .into_iter()
        .map(|s| s.replace(['\u{2068}', '\u{2069}'], ""))
        .collect();
    let ended: Vec<&String> = said.iter().filter(|s| s.contains("ended")).collect();
    assert_eq!(ended, vec!["“session 1” has ended / What you typed did not reach it."], "said: {said:?}");
}

/// The `Spawn`s the window asked of `daemon`, by folder.
fn spawned_in(daemon: &Daemon) -> Vec<PathBuf> {
    daemon
        .0
        .calls
        .borrow()
        .iter()
        .filter_map(|call| match call {
            Call::Spawn(spawn) => Some(spawn.cwd.as_path().to_path_buf()),
            _ => None,
        })
        .collect()
}

/// D223: a daemon of another build with no sessions is replaced as the
/// window starts, without a question, and `molf DIR` gets its terminal.
#[gpui_kit::test]
fn an_empty_daemon_of_another_build_is_replaced_at_start(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    *daemon.0.other_build.borrow_mut() = Some(Some(0));
    launch_full(cx, daemon.clone(), None, None, Some(PathBuf::from("/work")));
    assert_eq!(daemon.0.replaced.get(), 1);
    assert_eq!(link_state(cx), crate::gui::computer::line::LinkState::Connected);
    assert!(spawned_in(&daemon).contains(&PathBuf::from("/work")), "{:?}", spawned_in(&daemon));
    let window = cx.windows()[0];
    assert!(!has(cx, window, "other-build"));
    assert!(!has(cx, window, "list-foot"), "nothing to say at the foot of the list");
}

/// D223: one with sessions is not replaced behind the person's back: the
/// window says so where the terminal would be, and its Restart brings the
/// terminal of `molf DIR`.
#[gpui_kit::test]
fn a_daemon_of_another_build_with_sessions_asks_in_the_window(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    *daemon.0.other_build.borrow_mut() = Some(Some(3));
    launch_full(cx, daemon.clone(), None, None, Some(PathBuf::from("/work")));
    assert_eq!(daemon.0.replaced.get(), 0);
    assert!(spawned_in(&daemon).is_empty(), "nothing started there");
    let window = cx.windows()[0];
    assert!(has(cx, window, "other-build"), "the question is in the window");
    assert!(has(cx, window, "list-foot"), "and the line at the foot of the list stays");

    press(cx, window, "other-build-restart");
    assert_eq!(daemon.0.replaced.get(), 1);
    assert_eq!(link_state(cx), crate::gui::computer::line::LinkState::Connected);
    assert!(spawned_in(&daemon).contains(&PathBuf::from("/work")), "{:?}", spawned_in(&daemon));
    assert!(!has(cx, window, "other-build"));
}

/// What is said about this machine's daemon in its seat taken, a refused
/// call, a settings page without it and a command that needs it.
fn daemon_lines(cx: &mut TestAppContext, daemon: &Daemon) -> Vec<String> {
    let refused = molf_proto::CallError::refused(molf_proto::RefusedReason::ShuttingDown);
    let shell = cx.update(|cx| shell::shell(cx));
    shell.update(cx, |shell, cx| shell.fail(crate::gui::table::HERE, &refused, cx));
    reconnect_answered(
        cx,
        daemon,
        CallResult::Error(molf_proto::CallError::refused(molf_proto::RefusedReason::GuiAlreadyRegistered)),
    );
    cx.update(|cx| {
        let shell = shell.read(cx);
        vec![
            shell.status(crate::gui::table::HERE).title,
            shell.said.last().cloned().unwrap_or_default(),
            shell.daemon_away(crate::gui::table::HERE),
            shell.disconnected(crate::gui::table::HERE),
        ]
        .into_iter()
        .map(plain)
        .collect()
    })
}

/// Another test's `select` may turn isolation marks on for a moment
/// (`i18n::select`); the words are what count.
fn plain(said: String) -> String {
    said.replace(['\u{2068}', '\u{2069}'], "")
}

/// D258: with one computer a line about the daemon names none — "the
/// daemon" is the only one there is.
#[gpui_kit::test]
fn with_one_computer_the_daemon_is_not_named(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    launch(cx, daemon.clone());
    assert_eq!(
        daemon_lines(cx, &daemon),
        vec![
            crate::t!("daemon-seat-taken"),
            crate::t!("error-refused-shutting-down"),
            crate::t!("settings-daemon-away"),
            crate::t!("palette-disconnected"),
        ]
        .into_iter()
        .map(plain)
        .collect::<Vec<_>>()
    );
}

/// D258: with two, every line about a daemon says whose — this machine's
/// too, by the name it gives itself.
#[gpui_kit::test]
fn with_two_computers_the_daemon_is_named(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    launch_with_settings(cx, daemon.clone(), Some(r#"{ "computers": ["devbox"] }"#));
    let name = cx.update(|cx| shell::shell(cx).read(cx).computer_name(crate::gui::table::HERE));
    let here = name.as_str();
    assert_eq!(
        daemon_lines(cx, &daemon),
        vec![
            crate::t!("daemon-seat-taken-on", computer = here),
            crate::t!("error-refused-shutting-down-on", computer = here),
            crate::t!("settings-daemon-away-on", computer = here),
            crate::t!("palette-disconnected-on", computer = here),
        ]
        .into_iter()
        .map(plain)
        .collect::<Vec<_>>()
    );
    let (devbox, said) = cx.update(|cx| {
        let shell = shell::shell(cx).read(cx);
        (shell.computer_name(1), shell.disconnected(1))
    });
    assert_eq!(plain(said), plain(crate::t!("palette-disconnected-on", computer = devbox.as_str())));
}
