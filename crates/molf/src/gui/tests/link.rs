//! The link to this machine's daemon: seat, reconnect, the list in order with
//! the answers, a daemon of another build (A4, PR7, DM13, DM20).

use super::*;

/// D105: a daemon stopped on purpose — from the tray or `molf --stop` — takes
/// every window with it.
#[gpui_kit::test]
fn a_daemon_stopped_on_purpose_closes_the_windows(cx: &mut TestAppContext) {
    let _window = start(cx, 1);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| shell.on_update(crate::gui::table::LOCAL, Update::ShuttingDown, cx))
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
            shell.spawn_at(crate::gui::table::LOCAL, PathBuf::from("/"), Place::Window(window), cx);
            // Stopped before the window heard back: the daemon answers the
            // spawn, then says the session is gone, and the window takes
            // the two in that order.
            shell.request(
                crate::gui::table::LOCAL,
                Call::Kill { session: molf_proto::SessionId(2), incarnation: 1, if_idle: false },
                |_, _, _| {},
            );
        })
    });
    cx.run_until_parked();
    assert_eq!(terminal_tabs(&model(cx), 0), 1);
    assert_eq!(sessions(cx), vec![1]);
}

/// The daemon's conditions are a whole set each time: a later set replaces
/// the earlier one, an empty one clears it (D330).
#[gpui_kit::test]
fn the_daemons_problems_are_replaced_whole(cx: &mut TestAppContext) {
    let _window = start(cx, 1);
    let problems = |cx: &mut TestAppContext| {
        cx.update(|cx| shell::shell(cx).read(cx).daemon_conditions_of(crate::gui::table::LOCAL).to_vec())
    };
    let say = |cx: &mut TestAppContext, problems| super::problems::say(cx, crate::gui::table::LOCAL, problems);
    let not_written = super::problems::port_taken("wlan0:7600");
    let set_aside = molf_proto::Condition {
        kind: molf_proto::ConditionKind::NetIdentity {
            path: molf_proto::WirePath::new("/state/remote/key.pem"),
            detail: "EOF".into(),
        },
        need: molf_proto::activity::Kind::Action,
        about: None,
        remedies: Vec::new(),
    };
    say(cx, vec![not_written.clone(), set_aside]);
    assert_eq!(problems(cx).len(), 2);
    say(cx, vec![not_written.clone()]);
    assert_eq!(problems(cx), vec![not_written]);
    say(cx, Vec::new());
    assert!(problems(cx).is_empty());
}

/// Sends the stand-in's link a lost connection and a new one, the second
/// answered at `RegisterGui` with `register`.
fn reconnect_answered(cx: &mut TestAppContext, daemon: &Daemon, register: CallResult) {
    *daemon.0.register.borrow_mut() = Some(register);
    let events = daemon.0.events.borrow().clone().expect("connected");
    events.send(DriverEvent::Closed { intended: false });
    events.send(DriverEvent::Connected(None, Box::new(daemon.machine())));
    cx.run_until_parked();
}

fn link_state(cx: &mut TestAppContext) -> crate::gui::host::link::LinkState {
    cx.update(|cx| shell::shell(cx).read(cx).link_state().clone())
}

/// A registration that failed because the link went down is not a lost seat:
/// the window keeps reconnecting, and the next connection takes the seat.
#[gpui_kit::test]
fn a_line_lost_while_registering_is_reconnected(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    start_with(cx, 1, daemon.clone());
    reconnect_answered(cx, &daemon, CallResult::Error(molf_proto::CallError::failed("connection closed")));
    assert_eq!(link_state(cx), crate::gui::host::link::LinkState::Reconnecting);

    *daemon.0.register.borrow_mut() = None;
    cx.executor().advance_clock(crate::gui::host::reach::RECONNECT_AFTER);
    cx.run_until_parked();
    assert_eq!(link_state(cx), crate::gui::host::link::LinkState::Connected);
}

#[gpui_kit::test]
fn a_seat_held_by_another_window_process_is_said(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    start_with(cx, 1, daemon.clone());
    let refused = molf_proto::CallError::refused(molf_proto::RefusedReason::GuiAlreadyRegistered);
    reconnect_answered(cx, &daemon, CallResult::Error(refused));
    assert_eq!(link_state(cx), crate::gui::host::link::LinkState::SeatTaken);
}

/// Another `molf` hands its request over between this process taking the
/// seat and receiving the list (A4): the window is opened once the layout is
/// restored, and the daemon is told, which is what lets the other process
/// leave. Found by the live layer, where `two_at_once` hung one run in five.
#[gpui_kit::test]
fn a_window_asked_for_before_the_list_is_opened_after_it(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    *daemon.0.before_list.borrow_mut() = vec![
        Update::OpenWindow { request_id: "raise".into(), cwd: None, stop_all: false },
        Update::OpenWindow {
            request_id: "open".into(),
            cwd: Some(molf_proto::WirePath::new("/elsewhere")),
            stop_all: false,
        },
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
            shell.spawn_at(crate::gui::table::LOCAL, PathBuf::from("/"), Place::Window(window), cx);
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
    let windows = serde_json::json!({ "version": 1, "hosts": {}, "order": [], "layout": layout }).to_string();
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
    events.send(DriverEvent::Closed { intended: false });
    events.send(DriverEvent::Connected(None, Box::new(daemon.machine())));
    cx.run_until_parked();

    let now = model(cx).sessions();
    assert_eq!(now.len(), 1, "one terminal");
    assert!(!old.contains(&now[0]), "a new session");
}

/// D217: input refused because the program ended is said once per run of
/// the session, by its name and its host's; anything else refused
/// without words of its own names the host.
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
            shell.on_update(crate::gui::table::LOCAL, ended(1), cx);
            shell.on_update(crate::gui::table::LOCAL, ended(2), cx);
        })
    });
    cx.run_until_parked();
    let said: Vec<String> = cx.update(|cx| shell::shell(cx).read(cx).said.clone());
    let ended: Vec<&String> = said.iter().filter(|s| s.contains("ended")).collect();
    assert_eq!(ended, vec!["“session 1” has ended / What you typed did not reach it."], "said: {said:?}");
}

/// What is said about this machine's daemon in its seat taken, a refused
/// call, a settings page without it and a command that needs it.
fn daemon_lines(cx: &mut TestAppContext, daemon: &Daemon) -> Vec<String> {
    let refused = molf_proto::CallError::refused(molf_proto::RefusedReason::ShuttingDown);
    let shell = cx.update(|cx| shell::shell(cx));
    shell.update(cx, |shell, cx| shell.fail(crate::gui::table::LOCAL, &refused, cx));
    reconnect_answered(
        cx,
        daemon,
        CallResult::Error(molf_proto::CallError::refused(molf_proto::RefusedReason::GuiAlreadyRegistered)),
    );
    cx.update(|cx| {
        let shell = shell.read(cx);
        vec![
            shell.status(crate::gui::table::LOCAL).title,
            shell.said.last().cloned().unwrap_or_default(),
            shell.daemon_away(crate::gui::table::LOCAL),
            shell.disconnected(crate::gui::table::LOCAL),
        ]
    })
}

/// D258: with one host a link about the daemon names none — "the
/// daemon" is the only one there is.
#[gpui_kit::test]
fn with_one_host_the_daemon_is_not_named(cx: &mut TestAppContext) {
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
    );
}

/// D258: with two, every line about a daemon says whose — this machine's
/// too, by the name it gives itself.
#[gpui_kit::test]
fn with_two_hosts_the_daemon_is_named(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    launch_with_settings(cx, daemon.clone(), Some(r#"{ "hosts": ["devbox"] }"#));
    let name = cx.update(|cx| shell::shell(cx).read(cx).host_name(crate::gui::table::LOCAL));
    let here = name.as_str();
    assert_eq!(
        daemon_lines(cx, &daemon),
        vec![
            crate::t!("daemon-seat-taken-on", host = here),
            crate::t!("error-refused-shutting-down-on", host = here),
            crate::t!("settings-daemon-away-on", host = here),
            crate::t!("palette-disconnected-on", host = here),
        ]
    );
    let (devbox, said) = cx.update(|cx| {
        let shell = shell::shell(cx).read(cx);
        (shell.host_name(1), shell.disconnected(1))
    });
    assert_eq!(said, crate::t!("palette-disconnected-on", host = devbox.as_str()));
}

/// DM13–DM20: a window at a daemon of another build, when it did not
/// replace it, offers to reopen as that build, in the terminal's place and
/// on the Activity button — and calls neither build newer.
#[gpui_kit::test]
fn a_window_at_another_build_offers_to_reopen(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    daemon.0.other_build.set(true);
    launch_full(cx, daemon.clone(), None, None, None);
    assert_eq!(daemon.0.replaced.get(), 0, "nothing replaced behind the person's back");
    let status = cx.update(|cx| shell::shell(cx).read(cx).status(crate::gui::table::LOCAL));
    assert_eq!(status.action, Some(molf_core::status::Action::Reopen));
    assert_eq!(status.title, crate::t!("window-other-build"));
    assert_eq!(status.detail, None, "no count: nothing closes");
    let window = cx.windows()[0];
    assert!(has(cx, window, "activity-large"), "said where the terminal would be");
    assert!(has(cx, window, "activity"));
}

/// Reopen with nothing to reopen as — no daemon's record here, no window
/// beside its program — says so and leaves this window open.
#[gpui_kit::test]
fn a_reopen_that_cannot_start_says_so_and_stays(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    daemon.0.other_build.set(true);
    launch_full(cx, daemon.clone(), None, None, None);
    cx.update(|cx| {
        shell::shell(cx)
            .update(cx, |shell, cx| shell.act_on(crate::gui::table::LOCAL, molf_core::status::Action::Reopen, cx))
    });
    cx.run_until_parked();
    let shell = cx.update(|cx| shell::shell(cx));
    assert_eq!(cx.update(|cx| shell.read(cx).said.last().cloned()), Some(crate::t!("window-reopen-missing")));
    assert!(!cx.update(|cx| shell.read(cx).quitting()), "the window stays");
}

/// D302, D336: Shut down daemon with nothing but shells at their prompts
/// ends everything without a question.
#[gpui_kit::test]
fn shut_down_daemon_without_programs_asks_nothing(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 2, daemon.clone());
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.shut_down_daemon(Some(window), cx)));
    cx.run_until_parked();
    assert!(!dialog_open(cx, window));
    assert!(daemon.0.calls.borrow().iter().any(|call| matches!(call, Call::RunningPrograms)));
    assert_eq!(daemon.0.stops.get(), 1, "asked of the master");
    assert!(cx.update(|cx| shell::shell(cx).read(cx).quitting()));
}

/// With a program running it asks first, naming it; no stops nothing, and
/// yes ends it all. The question says what comes back, by daemon.json.
#[gpui_kit::test]
fn shut_down_daemon_with_a_program_running_asks_first(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 2, daemon.clone());
    daemon.0.busy.borrow_mut().insert(1);
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.shut_down_daemon(Some(window), cx)));
    cx.run_until_parked();
    assert!(dialog_open(cx, window), "the question");
    assert!(!cx.update(|cx| shell::shell(cx).read(cx).quitting()));
    assert_eq!(sessions(cx).len(), 2, "nothing stopped yet");
    assert_eq!(daemon.0.stops.get(), 0);
    assert!(daemon.0.calls.borrow().iter().any(|call| matches!(call, Call::SubscribeDaemonSettings)));

    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.shut_down_daemon_now(cx)));
    cx.run_until_parked();
    assert_eq!(daemon.0.stops.get(), 1);
    assert!(cx.update(|cx| shell::shell(cx).read(cx).quitting()));
}

/// The question before Shut down daemon, asked with `sessions` of
/// daemon.json as given and with what the daemon says of its keyring: the
/// sentence the dialog shows.
fn shut_down_question(
    cx: &mut TestAppContext,
    sessions_json: serde_json::Value,
    conditions: Vec<molf_proto::Condition>,
) -> String {
    let daemon = Daemon::default();
    let mut json = daemon.0.daemon_settings().values;
    json["sessions"] = sessions_json;
    *daemon.0.daemon_json.borrow_mut() = Some(json);
    let window = start_with(cx, 1, daemon.clone());
    super::problems::say(cx, crate::gui::table::LOCAL, conditions);
    daemon.0.busy.borrow_mut().insert(1);
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.shut_down_daemon(Some(window), cx)));
    cx.run_until_parked();
    assert!(dialog_open(cx, window), "the question");
    cx.update(|cx| shell::shell(cx).read(cx).said.last().cloned()).expect("the question was put")
}

fn sessions_json(restore: bool, keep_output: bool) -> serde_json::Value {
    serde_json::json!({ "restore": restore, "keep_output": keep_output, "keep_output_lines": 2000 })
}

/// What the question promises comes back (D336), each case its own
/// sentence: the tabs and their output; with `sessions.keep_output:
/// false` the tabs alone; with `sessions.restore: false` nothing.
#[gpui_kit::test]
fn the_question_says_what_comes_back_by_daemon_json(cx: &mut TestAppContext) {
    let title = crate::t!("shut-down-confirm-title", running = 1);
    let output = shut_down_question(cx, sessions_json(true, true), Vec::new());
    assert_eq!(output, format!("{title} / {}", crate::t!("shut-down-confirm-body", program = "claude")));
}

#[gpui_kit::test]
fn without_output_the_question_says_only_the_tabs_come_back(cx: &mut TestAppContext) {
    let title = crate::t!("shut-down-confirm-title", running = 1);
    let tabs = shut_down_question(cx, sessions_json(true, false), Vec::new());
    assert_eq!(tabs, format!("{title} / {}", crate::t!("shut-down-confirm-body-tabs", program = "claude")));
}

#[gpui_kit::test]
fn without_restore_the_question_says_the_tabs_close(cx: &mut TestAppContext) {
    let title = crate::t!("shut-down-confirm-title", running = 1);
    let gone = shut_down_question(cx, sessions_json(false, true), Vec::new());
    assert_eq!(gone, format!("{title} / {}", crate::t!("shut-down-confirm-body-gone", program = "claude")));
}

/// Output wanted, and the keyring locked: no output is kept now, so the
/// question promises the tabs alone — it said their output would come
/// back while the daemon said none was being kept.
#[gpui_kit::test]
fn with_the_keyring_locked_the_question_promises_only_the_tabs(cx: &mut TestAppContext) {
    let locked = molf_proto::Condition {
        kind: molf_proto::ConditionKind::HistoryKeyringLocked,
        need: molf_proto::activity::Kind::Action,
        about: Some(molf_proto::About { key: vec!["sessions".into(), "keep_output".into()], place: None }),
        remedies: vec![molf_proto::Remedy::UnlockKeyring],
    };
    let title = crate::t!("shut-down-confirm-title", running = 1);
    let said = shut_down_question(cx, sessions_json(true, true), vec![locked]);
    assert_eq!(said, format!("{title} / {}", crate::t!("shut-down-confirm-body-tabs", program = "claude")));
}

/// Shut down daemon is the daemon's to carry out: without a link it is
/// shown in the palette as what cannot run, saying why.
#[gpui_kit::test]
fn shut_down_daemon_is_not_offered_without_the_daemon(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    start_with(cx, 1, daemon.clone());
    let requires = molf_keymap::command("workspace::ShutDownDaemon").unwrap().requires;
    let unmet = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let shell = shell::shell(cx).read(cx);
            crate::gui::palette::unmet(requires, shell.model().windows()[0].id, shell)
        })
    };
    assert_eq!(unmet(cx), None, "connected, it runs");
    let events = daemon.0.events.borrow().clone().expect("connected");
    events.send(DriverEvent::Closed { intended: false });
    cx.run_until_parked();
    let away = cx.update(|cx| shell::shell(cx).read(cx).disconnected(crate::gui::table::LOCAL));
    assert_eq!(unmet(cx), Some(away));
}

/// DM13–DM20: a daemon that says it restarts is not shown as gone for its
/// first seconds; the window does not quit, and reconnects.
#[gpui_kit::test]
fn a_restarting_daemon_is_not_news_for_its_first_seconds(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    start_with(cx, 1, daemon.clone());
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| shell.on_update(crate::gui::table::LOCAL, Update::Restarting, cx))
    });
    let events = daemon.0.events.borrow().clone().expect("connected");
    events.send(DriverEvent::Closed { intended: false });
    cx.run_until_parked();
    let need =
        |cx: &mut TestAppContext| cx.update(|cx| shell::shell(cx).read(cx).status(crate::gui::table::LOCAL).need);
    assert_eq!(need(cx), None, "still shown as it was");
    assert!(!cx.update(|cx| shell::shell(cx).read(cx).quitting()));
    cx.executor().advance_clock(crate::gui::host::reach::RECONNECT_AFTER);
    cx.run_until_parked();
    assert_eq!(link_state(cx), crate::gui::host::link::LinkState::Connected, "back with the next daemon");
}
