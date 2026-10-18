//! Other hosts in the window (D201–D223): links, the list, questions of
//! `ssh`, adding and taking out.

use super::*;

/// What the window knows of the daemon's machine comes from the daemon's
/// hello, not from its own machine (spec/remote.md RM7): a folder that
/// does not exist here is still where a new terminal opens, `~` is the
/// daemon's home, and `daemon.json` is the daemon's path.
#[gpui_kit::test]
fn the_daemons_machine_is_what_its_hello_says(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    *daemon.0.machine.borrow_mut() = Some(molf_proto::Machine {
        hostname: "devbox-that-is-not-this-machine".into(),
        name: String::new(),
        os: molf_proto::Os::Macos,
        home: Some(molf_proto::WirePath::from("/srv/nobody-here")),
        daemon_file: molf_proto::WirePath::from("/srv/nobody-here/.config/molf/daemon.json"),
        shells: vec!["/bin/zsh".into(), "/bin/fish".into()],
        login_shell: "/bin/fish".into(),
    });
    launch(cx, daemon.clone());
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let window = shell.model().windows()[0].id;
            shell.spawn_at(
                crate::gui::table::LOCAL,
                PathBuf::from("/srv/nobody-here/project"),
                Place::Window(window),
                cx,
            );
        })
    });
    cx.run_until_parked();
    cx.update(|cx| {
        let shell = shell::shell(cx).read(cx);
        let window = shell.model().windows()[0].id;
        assert_eq!(shell.home_of(crate::gui::table::LOCAL), Some(std::path::Path::new("/srv/nobody-here")));
        // Not on this disk, and not second-guessed: the daemon checks it.
        assert_eq!(shell.cwd_for(window), PathBuf::from("/srv/nobody-here/project"));
        assert_eq!(
            shell.machine_of(crate::gui::table::LOCAL).daemon_file.as_path(),
            std::path::Path::new("/srv/nobody-here/.config/molf/daemon.json")
        );
        assert_eq!(shell.machine_of(crate::gui::table::LOCAL).os, molf_proto::Os::Macos);
    });
}

/// Two hosts in one window (spec/remote.md RM9): each daemon numbers
/// its sessions from one, and the window keeps them apart by host — in
/// the list, in the layout, in the views. A new terminal goes to the
/// host of the tab in front; a host taken out of `hosts` takes
/// its tabs with it and leaves this machine's alone.
#[gpui_kit::test]
fn two_hosts_share_one_window(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "hosts": ["devbox"] }"#));
    let devbox = Others::get(cx, "devbox");
    let window = cx.update(|cx| shell::shell(cx).read(cx).model().windows()[0].id);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            assert_eq!(shell.hosts(), vec![0, 1]);
            shell.spawn_at(1, PathBuf::from("/srv"), Place::Window(window), cx);
        })
    });
    cx.run_until_parked();
    let (here, there) = (SessionId::new(0, 1), SessionId::new(1, 1));
    cx.update(|cx| {
        let shell = shell::shell(cx).read(cx);
        assert!(shell.session(here).is_some() && shell.session(there).is_some(), "one number, two sessions");
        assert!(shell.view(here).is_some() && shell.view(there).is_some());
        assert_eq!(shell.model().selected_session(window), Some(there));
        assert_eq!(shell.host_for(window), 1, "the tab in front is devbox's");
    });
    assert!(devbox.0.calls.borrow().iter().all(|call| !matches!(call, Call::RegisterGui)), "no seat afar (D206)");

    // The tab in front is devbox's: a new terminal goes there.
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let (host, cwd) = (shell.host_for(window), shell.cwd_for(window));
            shell.spawn_at(host, cwd, Place::Window(window), cx);
        })
    });
    cx.run_until_parked();
    assert!(cx.update(|cx| shell::shell(cx).read(cx).session(SessionId::new(1, 2)).is_some()));

    // Out of the settings: devbox's tabs go, this machine's stay.
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.remove_host(1, cx)));
    cx.run_until_parked();
    let ws = model(cx);
    assert_eq!(ws.sessions(), vec![here]);
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).hosts()), vec![0]);
}

/// A daemon over there stopping on purpose closes nothing here, unlike this
/// machine's (D105): its section says so.
#[gpui_kit::test]
fn another_hosts_daemon_stopping_closes_no_window(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "hosts": ["devbox"] }"#));
    let devbox = Others::get(cx, "devbox");
    let events = devbox.0.events.borrow().clone().expect("connected");
    events.send(DriverEvent::Update(Update::ShuttingDown));
    events.send(DriverEvent::Closed { intended: true });
    cx.run_until_parked();
    cx.update(|cx| {
        let shell = shell::shell(cx).read(cx);
        assert!(!shell.quitting());
        assert_eq!(shell.link_state_of(1), &crate::gui::host::link::LinkState::Stopped);
        assert_eq!(shell.link_state(), &crate::gui::host::link::LinkState::Connected);
    });
}

/// Several hosts, one list (D211): each host's rows in its own folders
/// (S12) — here "Other" of each, nothing being in a repository — in the
/// person's one order (D210): a row dragged onto another host's moves in
/// that order and stays in its own folder; a drop on a head pins nothing
/// (D290). While all is well, nothing else of the hosts shows.
#[gpui_kit::test]
fn the_list_is_one_for_every_host(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "hosts": ["devbox"] }"#));
    let window = cx.windows()[0];
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let id = shell.model().windows()[0].id;
            shell.spawn_at(1, PathBuf::from("/srv"), Place::Window(id), cx);
            shell.spawn_at(1, PathBuf::from("/srv"), Place::Window(id), cx);
        })
    });
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(window, cx);
    for selector in ["other-0", "other-1", "session-1", "session-1-1", "session-1-2"] {
        center(&mut vcx, selector);
    }
    assert!(vcx.debug_bounds("list-foot").is_none(), "all is well: no foot");
    let order = |cx: &mut TestAppContext| {
        cx.update(|cx| shell::shell(cx).read(cx).sessions().iter().map(|(k, _)| (k.host, k.id)).collect::<Vec<_>>())
    };
    assert_eq!(order(cx), vec![(0, 1), (1, 1), (1, 2)]);

    // devbox's second row onto this machine's: after it, and it stays.
    let row = center(&mut vcx, "session-1-2");
    let here = center(&mut vcx, "session-1");
    drag(&mut vcx, row, here);
    assert_eq!(order(cx), vec![(0, 1), (1, 2), (1, 1)]);
    let saved = cx.update(|cx| shell::shell(cx).read(cx).dirs().windows_state_file());
    cx.update(|cx| shell::shell(cx).read(cx).flush_for_tests());
    let text = std::fs::read_to_string(&saved).unwrap();
    assert!(text.contains("\"order\""), "{text}");

    // Onto a folder's head: before its first row, and no pin.
    let row = center(&mut vcx, "session-1-1");
    let head = center(&mut vcx, "other-0");
    drag(&mut vcx, row, head);
    assert_eq!(order(cx), vec![(1, 1), (0, 1), (1, 2)]);
    assert!(!cx.update(|cx| shell::shell(cx).read(cx).session(SessionId::new(1, 1)).unwrap().pinned));
    let devbox = Others::get(cx, "devbox");
    assert!(!devbox.0.calls.borrow().iter().any(|call| matches!(call, Call::SetPinned { .. })));
}

/// D211: what keeps a host from being served is a line at the foot of
/// the list, and only while it does; a click says what and offers what to do.
#[gpui_kit::test]
fn a_host_in_trouble_is_a_line_at_the_foot(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "hosts": ["devbox"] }"#));
    let window = cx.windows()[0];
    let devbox = Others::get(cx, "devbox");
    let events = devbox.0.events.borrow().clone().expect("connected");
    events.send(DriverEvent::Closed { intended: true });
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(window, cx);
    let link = center(&mut vcx, "host-line-1");
    vcx.simulate_click(link, Modifiers::default());
    vcx.run_until_parked();
    let start = center(&mut vcx, "host-start-1");
    vcx.simulate_click(start, Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(
        cx.update(|cx| shell::shell(cx).read(cx).link_state_of(1).clone()),
        crate::gui::host::link::LinkState::Connected
    );
    let mut vcx = VisualTestContext::from_window(window, cx);
    assert!(vcx.debug_bounds("list-foot").is_none(), "back: the line is gone");
}

/// D254, D260: beside a host — the foot of the list, the sidebar,
/// "Disconnect a host…" — one of three words; the attention colour only
/// for what the person has to settle. The reason is a sentence of its own,
/// with one action, where the person looks closer.
#[gpui_kit::test]
fn a_host_says_one_of_three_kinds(cx: &mut TestAppContext) {
    use crate::gui::host::status::{Action, Kind};
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "hosts": ["devbox", "old-box"] }"#));
    let window = cx.windows()[0];
    let status = |cx: &mut TestAppContext, host| cx.update(|cx| shell::shell(cx).read(cx).status(host));

    let connected = status(cx, 1);
    assert_eq!((connected.kind, connected.word.as_str()), (Kind::Connected, crate::t!("host-connected").as_str()));
    assert!(!connected.warns() && !connected.foot);

    let other = status(cx, 2);
    assert_eq!(other.kind, Kind::ActionNeeded);
    assert_eq!(other.word, crate::t!("host-action-needed"));
    assert_eq!(other.title, crate::t!("host-restart-title", host = "old-box"));
    assert_eq!(other.action, Some(Action::Restart));
    assert!(other.warns() && other.foot);

    let events = Others::get(cx, "devbox").0.events.borrow().clone().expect("connected");
    events.send(DriverEvent::Closed { intended: true });
    cx.run_until_parked();
    let stopped = status(cx, 1);
    assert_eq!(stopped.kind, Kind::NotConnected);
    assert_eq!(stopped.word, crate::t!("host-not-connected"));
    let name = cx.update(|cx| shell::shell(cx).read(cx).host_name(1));
    assert_eq!(stopped.title, crate::t!("host-stopped-title", host = name.as_str()));
    assert_eq!(stopped.action, Some(Action::Start));
    assert!(!stopped.warns() && stopped.foot);

    // Both at the foot, each with its one action in the popover.
    let mut vcx = VisualTestContext::from_window(window, cx);
    for (line, action) in [("host-line-1", "host-start-1"), ("host-line-2", "host-restart-2")] {
        let at = center(&mut vcx, line);
        vcx.simulate_click(at, Modifiers::default());
        vcx.run_until_parked();
        center(&mut vcx, action);
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
    }
}

/// What a question's askpass end reads back: the answer, `None` for no.
fn read_answer(askpass: &molf_platform::socket::UnixStream) -> Option<String> {
    use std::io::BufRead as _;
    let mut line = String::new();
    std::io::BufReader::new(askpass).read_line(&mut line).unwrap();
    serde_json::from_str::<crate::askpass::Reply>(line.trim()).expect("an answer").answer
}

/// A question from `host`'s `ssh`, as the askpass socket brings it.
fn ask(cx: &mut TestAppContext, id: u64, host: &str) -> molf_platform::socket::UnixStream {
    let (pending, askpass) =
        crate::gui::host::ask::Pending::for_tests(id, host, "Enter passphrase for key '/k/id_ed25519': ");
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.on_ask(pending, cx)));
    cx.run_until_parked();
    askpass
}

/// The try at `name` ends as `event` says.
fn end_try(cx: &mut TestAppContext, name: &str, event: DriverEvent) {
    let events = Others::get(cx, name).0.events.borrow().clone().expect("a try");
    events.send(event);
    cx.run_until_parked();
}

/// D213: `ssh`'s question is a sheet in the window in front; the answer
/// goes back to `askpass`, and the link's wait stands still meanwhile.
#[gpui_kit::test]
fn an_ssh_question_is_a_sheet_in_the_window(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "hosts": ["slow-devbox"] }"#));
    let window = cx.windows()[0];
    let askpass = ask(cx, 1, "slow-devbox");
    assert!(Others::get(cx, "slow-devbox").0.asking.get(), "the wait is paused");
    let mut vcx = VisualTestContext::from_window(window, cx);
    assert!(vcx.debug_bounds("ask-sheet").is_some(), "the sheet is up");
    vcx.simulate_input("open-sesame");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert_eq!(read_answer(&askpass).as_deref(), Some("open-sesame"));
    assert!(vcx.debug_bounds("ask-sheet").is_none(), "answered: gone");
    assert!(!Others::get(cx, "slow-devbox").0.asking.get(), "and the wait runs again");
}

/// D213: a no is the person's, not the network's: the failure that
/// follows is "Couldn't sign in", tried no more. The next try forgets it.
#[gpui_kit::test]
fn a_no_to_ssh_is_a_refused_sign_in(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "hosts": ["slow-devbox"] }"#));
    let window = cx.windows()[0];
    let askpass = ask(cx, 1, "slow-devbox");
    press(cx, window, "ask-cancel");
    assert_eq!(read_answer(&askpass), None);
    end_try(
        cx,
        "slow-devbox",
        DriverEvent::Failed(crate::gui::host::driver::Failure::Said("Connection closed by 10.0.0.2 port 22".into())),
    );
    assert!(matches!(
        cx.update(|cx| shell::shell(cx).read(cx).link_state_of(1).clone()),
        crate::gui::host::link::LinkState::SignInFailed(_)
    ));

    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_host(1, false, cx)));
    end_try(
        cx,
        "slow-devbox",
        DriverEvent::Failed(crate::gui::host::driver::Failure::Said("Connection closed by 10.0.0.2 port 22".into())),
    );
    assert_eq!(
        cx.update(|cx| shell::shell(cx).read(cx).link_state_of(1).clone()),
        crate::gui::host::link::LinkState::Reconnecting,
        "no question this time: out of reach, tried again"
    );
}

/// D213: a question lives as long as its try. The try failing, a new try
/// and the host taken out each close the sheet, and its askpass hears
/// no; a question for a try that is over is not shown at all.
#[gpui_kit::test]
fn a_question_goes_with_its_try(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "hosts": ["slow-devbox"] }"#));
    let window = cx.windows()[0];

    let askpass = ask(cx, 1, "slow-devbox");
    end_try(cx, "slow-devbox", DriverEvent::Failed(crate::gui::host::driver::Failure::NoAnswer));
    assert_eq!(read_answer(&askpass), None);
    assert!(!has(cx, window, "ask-sheet"), "the try failed: gone");
    assert!(!Others::get(cx, "slow-devbox").0.asking.get());

    let late = ask(cx, 2, "slow-devbox");
    assert!(has(cx, window, "ask-sheet"), "tried again after the failure: asked");
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_host(1, false, cx)));
    assert_eq!(read_answer(&late), None);
    assert!(!has(cx, window, "ask-sheet"), "a new try: gone");

    end_try(
        cx,
        "slow-devbox",
        DriverEvent::Refused(crate::gui::host::driver::Refusal::OtherBuild {
            daemon: "x".into(),
            this: "y".into(),
            sessions: None,
        }),
    );
    let over = ask(cx, 3, "slow-devbox");
    assert_eq!(read_answer(&over), None, "nobody is trying: no at once");
    assert!(!has(cx, window, "ask-sheet"));
    let stranger = ask(cx, 4, "nobody");
    assert_eq!(read_answer(&stranger), None);

    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_host(1, false, cx)));
    let removed = ask(cx, 5, "slow-devbox");
    assert!(has(cx, window, "ask-sheet"));
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.remove_host(1, cx)));
    cx.run_until_parked();
    assert_eq!(read_answer(&removed), None);
    assert!(!has(cx, window, "ask-sheet"), "taken out: gone");
}

/// D213: a question that comes while the window is going — its link no
/// longer takes any event, so neither shows nor declines it — is still
/// answered no, not left with `askpass` waiting.
#[gpui_kit::test]
fn a_question_while_the_window_goes_is_answered_no(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "hosts": ["slow-devbox"] }"#));
    let window = cx.windows()[0];
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.drive(1, molf_core::link::Event::Leaving, cx)));
    let (pending, askpass) =
        crate::gui::host::ask::Pending::for_tests(1, "slow-devbox", "Enter passphrase for key '/k/id_ed25519': ");
    // Unanswered, the read would wait forever: a failure, not a hang.
    askpass.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.on_ask(pending, cx)));
    cx.run_until_parked();
    assert_eq!(read_answer(&askpass), None);
    assert!(!has(cx, window, "ask-sheet"));
}

/// D218: a host is shown by the name its daemon gives itself, which
/// follows a rename; what the window's files know it by does not change.
#[gpui_kit::test]
fn a_host_is_shown_by_its_own_name(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "hosts": ["devbox"] }"#));
    let names = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let shell = shell::shell(cx).read(cx);
            (shell.host_name(1), shell.host_key(1))
        })
    };
    // The stand-in's hello names the machine the test runs on.
    assert_eq!(names(cx), (molf_platform::system::hostname().to_string(), "devbox".to_string()));
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.on_update(
                1,
                Update::StateChanged(molf_proto::StateChange { name: Some("studio".into()), ..Default::default() }),
                cx,
            )
        })
    });
    assert_eq!(names(cx), ("studio".to_string(), "devbox".to_string()));
}

/// D219: each host is an item of the settings window's sidebar; its page
/// renames it in its own daemon.json and takes it out of `hosts`, after
/// a question, leaving this machine alone.
#[gpui_kit::test]
fn a_host_is_renamed_and_removed_from_its_page(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "hosts": ["devbox"] }"#));
    let devbox = Others::get(cx, "devbox");
    let window = cx.windows()[0];
    let settings = open_settings(cx, window, "nav-host-1");
    assert!(has(cx, settings, "host-standing"));
    assert!(has(cx, settings, "nav-sessions"), "the chosen host opens into its pages");
    assert!(cx.update(|cx| shell::shell(cx).read(cx).settings_host()) == 1);

    press(cx, settings, "host-name");
    let mut vcx = VisualTestContext::from_window(settings, cx);
    vcx.simulate_keystrokes("ctrl-a");
    vcx.simulate_input("studio");
    vcx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let json = devbox.0.daemon_json.borrow().clone().expect("devbox was asked for its daemon.json");
    assert_eq!(json["name"], serde_json::json!("studio"));

    press(cx, settings, "host-remove");
    press(cx, settings, "host-remove-confirm");
    cx.run_until_parked();
    let hosts = cx.update(|cx| shell::shell(cx).read(cx).settings().hosts.clone());
    assert!(hosts.is_empty(), "{hosts:?}");
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).hosts()), vec![0]);
}

/// D221: "Add a host" tries the host before it is written down: a typo
/// is said with ssh's words and leaves `hosts` as it was; a host that
/// answers joins it, with the name given in its own daemon.json.
#[gpui_kit::test]
fn a_host_is_added_only_once_it_answers(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let hosts = |cx: &mut TestAppContext| cx.update(|cx| shell::shell(cx).read(cx).settings().hosts.clone());
    let open = |cx: &mut TestAppContext| {
        VisualTestContext::from_window(window, cx)
            .update(|window, cx| crate::gui::host::add::open_add(None, window, cx));
        cx.run_until_parked();
    };

    open(cx);
    cx.simulate_input(window, "bad-rednte");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert!(has(cx, window, "add-host-failed"), "the typo is said");
    assert!(hosts(cx).is_empty(), "nothing was added");
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).hosts()), vec![0], "the link tried is gone");

    cx.simulate_keystrokes(window, "ctrl-a");
    cx.simulate_input(window, "rednite");
    cx.simulate_keystrokes(window, "tab");
    cx.simulate_input(window, "studio");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert!(!dialog_open(cx, window), "the dialog closes once it is in");
    assert_eq!(hosts(cx), vec!["rednite".to_string()]);
    let rednite = Others::get(cx, "rednite");
    let json = rednite.0.daemon_json.borrow().clone().expect("its daemon.json was edited");
    assert_eq!(json["name"], serde_json::json!("studio"));
}

/// D221: a host that only needs molf is added with the name given; the
/// name waits for its daemon instead of failing in a notice, since the foot
/// of the session list already says what is missing.
#[gpui_kit::test]
fn a_host_without_molf_gets_its_name_once_molf_is_there(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    VisualTestContext::from_window(window, cx).update(|window, cx| crate::gui::host::add::open_add(None, window, cx));
    cx.run_until_parked();
    cx.simulate_input(window, "bare-mac");
    cx.simulate_keystrokes(window, "tab");
    cx.simulate_input(window, "studio");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert!(!dialog_open(cx, window), "it is in");
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).said.clone()), Vec::<String>::new(), "no notice");

    let mac = Others::get(cx, "bare-mac");
    assert!(mac.0.daemon_json.borrow().is_none());
    mac.0.bare.set(false);
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_host(1, false, cx)));
    cx.run_until_parked();
    let json = mac.0.daemon_json.borrow().clone().expect("its daemon.json was edited");
    assert_eq!(json["name"], serde_json::json!("studio"));
}

/// D221: Change… tries the new host the same way and puts it in the old
/// one's place in `hosts`, `voice.host` with it.
#[gpui_kit::test]
fn a_host_is_reached_another_way(cx: &mut TestAppContext) {
    launch_with_settings(
        cx,
        Daemon::default(),
        Some(r#"{ "hosts": ["a", "devbox", "b"], "voice": { "host": "devbox" } }"#),
    );
    let window = cx.windows()[0];
    let devbox = cx.update(|cx| {
        let shell = shell::shell(cx).read(cx);
        shell.hosts().into_iter().find(|c| shell.host_key(*c) == "devbox").unwrap()
    });
    VisualTestContext::from_window(window, cx)
        .update(|window, cx| crate::gui::host::add::open_add(Some(devbox), window, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes(window, "ctrl-a");
    cx.simulate_input(window, "root@100.94.12.7");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    let settings = cx.update(|cx| shell::shell(cx).read(cx).settings().clone());
    assert_eq!(settings.hosts, ["a", "root@100.94.12.7", "b"]);
    assert_eq!(settings.voice.host.as_deref(), Some("root@100.94.12.7"));
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).hosts()).len(), 4);
}

/// D222: an unreachable host is tried three times five seconds apart,
/// then once a minute; ssh's words are kept for the popover, and Try again
/// starts the quick tries over.
#[gpui_kit::test]
fn an_unreachable_host_is_tried_less_often(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "hosts": ["bad-u-prod"] }"#));
    let tries = |cx: &mut TestAppContext| cx.update(|cx| shell::shell(cx).read(cx).link(1).core.tries());
    let wait = |cx: &mut TestAppContext, secs| {
        cx.executor().advance_clock(std::time::Duration::from_secs(secs));
        cx.run_until_parked();
    };
    assert_eq!(tries(cx), 1);
    wait(cx, 5);
    wait(cx, 5);
    assert_eq!(tries(cx), 3);
    wait(cx, 5);
    assert_eq!(tries(cx), 3, "no longer every five seconds");
    wait(cx, 60);
    assert_eq!(tries(cx), 4);
    let said = cx.update(|cx| shell::shell(cx).read(cx).status(1).said);
    assert!(said.is_some_and(|said| said.contains("Could not resolve hostname")));
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_host(1, false, cx)));
    cx.run_until_parked();
    assert_eq!(tries(cx), 1, "Try again starts over");
}

/// D223 for other hosts: the proxy counts the sessions there, so an
/// empty daemon of another build is replaced without a question — until the
/// link first reaches a daemon — and one with sessions is asked about.
#[gpui_kit::test]
fn another_hosts_daemon_of_another_build_is_treated_as_this_ones(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "hosts": ["empty-old-box", "old-box"] }"#));
    let state = |cx: &mut TestAppContext, host| cx.update(|cx| shell::shell(cx).read(cx).link_state_of(host).clone());
    let empty = Others::get(cx, "empty-old-box");
    assert_eq!(empty.0.replaced.get(), 1, "replaced without a question");
    assert_eq!(state(cx, 1), crate::gui::host::link::LinkState::Connected);

    let full = Others::get(cx, "old-box");
    assert_eq!(full.0.replaced.get(), 0);
    assert!(
        matches!(
            state(cx, 2),
            crate::gui::host::link::LinkState::Refused(crate::gui::host::driver::Refusal::OtherBuild {
                sessions: Some(2),
                ..
            })
        ),
        "asked, with its count"
    );

    // Reached once: from now on it is always asked.
    *empty.0.other_build.borrow_mut() = Some(Some(0));
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_host(1, false, cx)));
    cx.run_until_parked();
    assert_eq!(empty.0.replaced.get(), 1);
    assert!(matches!(state(cx, 1), crate::gui::host::link::LinkState::Refused(_)));
}

/// A terminal of a host that runs another build offers no restart: one
/// small click there would close every session on it. It says what a
/// restart would close and leads to the host's page; a start or a try
/// again stays one click.
#[gpui_kit::test]
fn a_terminal_does_not_restart_its_host_in_one_click(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "hosts": ["devbox"] }"#));
    let devbox = Others::get(cx, "devbox");
    let window = cx.windows()[0];
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let id = shell.model().windows()[0].id;
            shell.spawn_at(1, PathBuf::from("/srv"), Place::Window(id), cx);
        })
    });
    cx.run_until_parked();
    let events = devbox.0.events.borrow().clone().expect("connected");
    events.send(DriverEvent::Closed { intended: true });
    cx.run_until_parked();
    assert!(has(cx, window, "terminal-reconnect"), "stopped there: Start, one click");
    assert!(!has(cx, window, "terminal-host-settings"));

    *devbox.0.other_build.borrow_mut() = Some(Some(1));
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_host(1, false, cx)));
    cx.run_until_parked();
    assert!(matches!(
        cx.update(|cx| shell::shell(cx).read(cx).link_state_of(1).clone()),
        crate::gui::host::link::LinkState::Refused(_)
    ));
    assert!(!has(cx, window, "terminal-reconnect"), "a restart offered under the terminal");
    press(cx, window, "terminal-host-settings");
    cx.run_until_parked();
    let settings = settings_window(cx);
    assert!(has(cx, settings, "host-standing"), "the host's page");
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).settings_host()), 1);
    assert_eq!(devbox.0.replaced.get(), 0, "nothing was replaced");
}

/// The top bar's problems are every host's daemon's, not only the one
/// the settings window is about; another host's are named by it.
#[gpui_kit::test]
fn the_top_bar_says_every_hosts_problems(cx: &mut TestAppContext) {
    let (devbox, window) = with_devbox(cx);
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.set_settings_host(devbox, cx)));
    assert!(!has(cx, window, "config-problems"));
    let problem = molf_proto::DaemonProblem::NetListen { listen: "wlan0:7600".into(), detail: "port taken".into() };
    let say = |cx: &mut TestAppContext, host, problems: Vec<molf_proto::DaemonProblem>| {
        cx.update(|cx| {
            shell::shell(cx).update(cx, |shell, cx| {
                shell.on_update(
                    host,
                    Update::StateChanged(molf_proto::StateChange { problems: Some(problems), ..Default::default() }),
                    cx,
                )
            })
        });
    };
    say(cx, crate::gui::table::LOCAL, vec![problem.clone()]);
    assert!(has(cx, window, "config-problems"), "this machine's, with the settings on devbox");
    say(cx, crate::gui::table::LOCAL, Vec::new());
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.set_settings_host(0, cx)));
    say(cx, devbox, vec![problem]);
    assert!(has(cx, window, "config-problems"), "devbox's, with the settings here");
}

/// What `ssh` said is shown as it came; molf's own reason is a sentence of
/// the catalogue, never passed off as `ssh`'s words.
#[gpui_kit::test]
fn ssh_words_and_molfs_own_reasons_are_told_apart(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let open = |cx: &mut TestAppContext| {
        VisualTestContext::from_window(window, cx)
            .update(|window, cx| crate::gui::host::add::open_add(None, window, cx));
        cx.run_until_parked();
    };
    open(cx);
    cx.simulate_input(window, "bad-rednte");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert!(has(cx, window, "add-host-said"), "ssh's words in their block");

    cx.simulate_keystrokes(window, "ctrl-a");
    cx.simulate_input(window, "mute-box");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert!(has(cx, window, "add-host-failed"));
    assert!(!has(cx, window, "add-host-said"), "molf's reason is not ssh's");
}

/// Only `ssh`'s own words are shown as `ssh` said them; molf's reasons
/// are sentences of the catalogue (D222).
#[test]
fn only_ssh_words_are_shown_as_said() {
    use crate::gui::host::{driver::Failure, status::Describe as _};
    assert_eq!(Failure::Said("Permission denied (publickey).".into()).said(), Some("Permission denied (publickey)."));
    assert_eq!(Failure::NoSsh("Permission denied".into()).said(), None);
    assert!(!Failure::NoAnswer.describe().is_empty());
}

/// A try given up on for a newer one still reports its end — its killed
/// `ssh` failing — and that end is not the newer try's: the newer one's
/// question stays open, the link stays connecting, nothing is planned on
/// top of it, and what was said last is not the old try's.
#[gpui_kit::test]
fn the_end_of_an_earlier_try_is_not_the_current_ones(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "hosts": ["slow-devbox"] }"#));
    let window = cx.windows()[0];
    let first = Others::get(cx, "slow-devbox").0.events.borrow().clone().expect("a try");
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_host(1, false, cx)));
    cx.run_until_parked();
    let _askpass = ask(cx, 1, "slow-devbox");
    first.send(DriverEvent::Failed(crate::gui::host::driver::Failure::Said("Killed by signal 15.".into())));
    cx.run_until_parked();
    assert!(has(cx, window, "ask-sheet"), "the new try's question is still open");
    assert!(Others::get(cx, "slow-devbox").0.asking.get());
    cx.update(|cx| {
        let shell = shell::shell(cx).read(cx);
        assert_eq!(shell.link_state_of(1), &crate::gui::host::link::LinkState::Connecting);
        assert_eq!(shell.link(1).core.last_said(), None);
    });
}

/// RM9: another host's list that came before this machine's — before
/// the saved layout was read — still takes away the saved tabs of sessions
/// it no longer has: they are not kept as phantoms for the rest of the run.
#[gpui_kit::test]
fn a_far_list_that_came_first_still_reconciles_the_saved_tabs(cx: &mut TestAppContext) {
    let mut layout = molf_layout::Workspace::new();
    let window = layout.windows()[0].id;
    layout.open(SessionId::new(0, 41), Place::Window(window)).unwrap();
    layout.open(SessionId::new(7, 5), Place::Window(window)).unwrap();
    let windows = serde_json::json!({ "version": 1, "hosts": { "7": "devbox" }, "layout": layout }).to_string();
    // This machine's daemon answers only when the test says so: devbox's
    // list, with none of the saved sessions, is in first.
    let here = Daemon::default();
    here.0.hang.set(true);
    launch_with_files(cx, here.clone(), Some(r#"{ "hosts": ["devbox"] }"#), Some(&windows));
    assert_eq!(
        cx.update(|cx| shell::shell(cx).read(cx).link_state_of(1).clone()),
        crate::gui::host::link::LinkState::Connected
    );
    let events = here.0.events.borrow().clone().expect("a try");
    events.send(DriverEvent::Connected(None, Box::new(here.machine())));
    cx.run_until_parked();
    let tabs = model(cx).sessions();
    assert!(tabs.iter().all(|s| s.host == 0), "devbox has no such session: {tabs:?}");
}

/// D244: a pin needs the daemon. While a host has no link, its rows do
/// not change side — not by Pin, not by a drop across the link — and the
/// tab's menu does not offer Pin; within a side the order is the window's
/// and still moves.
#[gpui_kit::test]
fn a_pin_waits_for_the_host(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "hosts": ["devbox"] }"#));
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let id = shell.model().windows()[0].id;
            shell.spawn_at(1, PathBuf::from("/srv"), Place::Window(id), cx);
        })
    });
    cx.run_until_parked();
    let devbox = Others::get(cx, "devbox");
    let events = devbox.0.events.borrow().clone().expect("connected");
    events.send(DriverEvent::Closed { intended: true });
    cx.run_until_parked();
    let far = SessionId::new(1, 1);
    let order = |cx: &mut TestAppContext| {
        cx.update(|cx| shell::shell(cx).read(cx).sessions().iter().map(|(k, i)| (*k, i.pinned)).collect::<Vec<_>>())
    };
    let before = order(cx);
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.set_pinned(far, true, cx)));
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.reorder(far, 0, true, cx)));
    cx.run_until_parked();
    assert_eq!(order(cx), before, "no side changed");
    assert!(devbox.0.calls.borrow().iter().all(|call| !matches!(call, Call::SetPinned { .. })));
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.reorder(far, 0, false, cx)));
    assert_eq!(order(cx)[0].0, far, "within its side it moves");
}

/// A host taken out of `settings.json` while "Disconnect a host…"
/// still names it: choosing it then does nothing, and nothing panics.
#[gpui_kit::test]
fn removing_a_host_already_gone_does_nothing(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "hosts": ["devbox"] }"#));
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.remove_host(1, cx)));
    cx.run_until_parked();
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.remove_host(1, cx)));
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).hosts()), vec![0]);
}

/// D212: a copy of the server that fails says why where the host's
/// state is — "Couldn't install molf", the reason — and Try again copies
/// it again, rather than "Needs molf" with no way on until the next run.
#[gpui_kit::test]
fn a_failed_install_says_why_and_tries_again(cx: &mut TestAppContext) {
    use crate::gui::host::{link::LinkState, status::Action};
    launch(cx, Daemon::default());
    // This machine runs what the stand-in says it lacks: the copy goes.
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.platform = Some("Plan9 mips".into());
            shell.edit_settings(vec![molf_settings::Edit::set(&["hosts"], vec!["bare-devbox"])], cx);
        })
    });
    cx.run_until_parked();
    let bare = Others::get(cx, "bare-devbox");
    assert_eq!(bare.0.installs.get(), 1);
    let status = cx.update(|cx| shell::shell(cx).read(cx).status(1));
    assert!(matches!(
        cx.update(|cx| shell::shell(cx).read(cx).link_state_of(1).clone()),
        LinkState::InstallFailed { .. }
    ));
    assert_eq!(status.word, crate::t!("host-action-needed"));
    assert_eq!(status.title, crate::t!("host-install-failed-title", host = "bare-devbox"));
    assert!(status.detail.as_ref().is_some_and(|d| d.contains("No space left on device")), "{status:?}");
    assert_eq!(status.action, Some(Action::Retry));

    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_host(1, false, cx)));
    cx.run_until_parked();
    assert_eq!(bare.0.installs.get(), 2, "Try again copies it again");
}

/// D289: another host's round trip is measured by a call and its answer;
/// this machine's is not, and the line at the island's foot says it for
/// a terminal of that host.
#[gpui_kit::test]
fn another_hosts_round_trip_is_measured(cx: &mut TestAppContext) {
    let (devbox, window) = with_devbox(cx);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let id = shell.model().windows()[0].id;
            shell.spawn_at(devbox, PathBuf::from("/srv"), Place::Window(id), cx);
        })
    });
    cx.run_until_parked();
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.ping_hosts(false, cx)));
    cx.run_until_parked();
    cx.update(|cx| {
        let shell = shell::shell(cx).read(cx);
        assert!(shell.rtt(devbox).is_some(), "measured");
        assert!(shell.rtt(crate::gui::table::LOCAL).is_none(), "this machine is not asked");
    });
    assert!(has(cx, window, "foot-rtt"), "said under the terminal of that host");
    let devbox = Others::get(cx, "devbox");
    assert!(devbox.0.calls.borrow().iter().any(|call| matches!(call, Call::ConnectionStats)));
}

/// D312: the foot line speaks of the tab in front of the island, not of the
/// tab last looked at. With the list active, a tab that comes to the front
/// unlooked at — its neighbour closed — is the one the line names, with
/// its host and its folder.
#[gpui_kit::test]
fn the_foot_line_follows_the_tab_in_front_with_the_list_active(cx: &mut TestAppContext) {
    let (devbox, _) = with_devbox(cx);
    let id = cx.update(|cx| shell::shell(cx).read(cx).model().windows()[0].id);
    for host in [devbox, crate::gui::table::LOCAL] {
        cx.update(|cx| {
            shell::shell(cx).update(cx, |shell, cx| shell.spawn_at(host, PathBuf::from("/srv"), Place::Window(id), cx))
        });
        cx.run_until_parked();
    }
    let (here, far, last) = (SessionId::new(0, 1), SessionId::new(devbox, 1), SessionId::new(0, 2));
    let tab = |cx: &mut TestAppContext, session| model(cx).tab_of(session).expect("a tab");
    // Looked at in this order: the one far away longest ago.
    for session in [far, here, last] {
        let tab = tab(cx, session);
        cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| drop(shell.apply(cx, |ws| ws.select(tab)))));
        cx.run_until_parked();
    }
    // Into the sidebar, then the last tab goes: its neighbour comes forward.
    let list = {
        let ws = model(cx);
        ws.find_tab(ws.windows()[0].list_tab().expect("the sidebar")).unwrap().1
    };
    let gone = tab(cx, last);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            drop(shell.apply(cx, |ws| ws.focus_group(list)));
            drop(shell.apply(cx, |ws| ws.close_tab(gone)));
        })
    });
    cx.run_until_parked();
    let ws = model(cx);
    let island = ws.windows()[0].groups().find(|g| !g.only_list()).expect("the island's group");
    let in_front = island.selected().and_then(|t| t.session());
    assert_eq!(in_front, Some(far), "the neighbour in front is devbox's");
    assert_eq!(ws.windows()[0].active_group(), list, "and the list is active");
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).front_of(id)), Some(far), "not this machine's tab behind it");
}
