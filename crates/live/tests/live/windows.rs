//! Layer 3 on Windows (spec/windows.md, slice 3): the window on the stand's
//! desktop with a daemon of its own. Run through the bridge, one test at a
//! time: the desktop and its keyboard are one for all of them.

use std::time::Duration;

use live::{
    SOON, STARTUP, holds, nonce, wait_until,
    win::{App, Options, procs},
};
use molf_proto::{SessionId, SessionInfo};

/// The window starts its daemon (A1) out of its own reach — no console, not
/// its child in any way that matters; typing reaches the shell, and the
/// screen reaches both the protocol and UI Automation; a key pressed in the
/// window reaches the shell; `molf DIR` opens a window in the running
/// process; `--status` and `--stop` answer from `molf.com`.
#[test]
fn smoke() {
    let mut app = App::launch();

    let daemons = app.daemons();
    assert_eq!(daemons.len(), 1, "daemons: {daemons:?}");
    assert!(app.dirs.socket().exists(), "the socket is in the test's runtime directory");
    // Given one, molf's own ConPTY: chosen before the daemon's environment
    // becomes the registry's, which does not name it (WIN8, WIN10).
    if std::env::var_os("MOLF_CONPTY").is_some() {
        let log = app.daemon_log();
        assert!(log.contains("ConPTY: molf's own"), "not molf's ConPTY:\n{log}");
    }

    // The protocol's screen and the window's own copy, read as Narrator
    // reads it, show the same line.
    let line = format!("s-{}", nonce());
    app.command(&format!("echo {line}"));
    app.wait_output(&line, SOON);
    app.wait_terminal_line(&line);

    // A real key path: UIA focus, `SendInput`, GPUI, the daemon, ConPTY.
    let typed = format!("k-{}", nonce());
    app.keys(&format!("echo {typed}"));
    app.wait_output(&typed, SOON);

    let shown = app.windows_on_screen();
    assert_eq!(shown.len(), 1, "one window on the desktop: {shown:?}");
    let layout =
        app.wait_layout("one window with bounds", |l| l.windows().len() == 1 && l.windows()[0].bounds.is_some());
    assert_eq!(layout.windows()[0].terminals(), 1);

    // `molf DIR` a second time: the running process opens the window and
    // the second start leaves (A4); the session is in that folder.
    let folder = app.root().join("second");
    std::fs::create_dir_all(&folder).unwrap();
    let second = app.run_molf(&[folder.to_str().unwrap()]);
    assert!(second.success(), "molf.com leaves with {:?}\n{}", second.status, second.stderr);
    app.wait_layout("two windows", |l| l.windows().len() == 2);
    wait_until("two windows on the desktop", SOON, || (app.windows_on_screen().len() == 2).then_some(()));
    wait_until("one window process", SOON, || (app.windows_processes() == vec![app.pid()]).then_some(()));
    let sessions = wait_until("two sessions", SOON, || app.sessions().filter(|s| s.len() == 2));
    assert!(sessions.iter().any(|s| s.cwd.0.ends_with("second")), "a session in the folder: {sessions:?}");

    // The pseudoconsole has the size a client gave it, and the program in
    // it sees that size.
    let front = app.front_session();
    let info = app.observer().session(front).unwrap();
    app.command("mode con");
    app.wait_screen(front, "mode con with the window's size", |screen| {
        let value =
            |label: &str| screen.lines().rev().find_map(|l| l.trim().strip_prefix(label).map(|v| v.trim().to_string()));
        value("Lines:") == Some(info.rows.to_string()) && value("Columns:") == Some(info.cols.to_string())
    });

    let status = app.run_molf(&["--status"]);
    assert!(status.success(), "--status: {:?}\n{}", status.status, status.stderr);
    assert!(status.stdout.contains("The daemon is running with 2 sessions."), "{}", status.stdout);

    let pid = app.pid();
    let stop = app.run_molf(&["--stop"]);
    assert!(stop.success(), "--stop: {:?}\n{}", stop.status, stop.stderr);
    assert!(stop.stdout.contains("The daemon has stopped."), "{}", stop.stdout);
    assert!(app.daemons().is_empty(), "no daemon after --stop returned");
    let window = app.wait_window_exit(SOON);
    assert!(window.success(), "the window process leaves with the daemon (D105): {window:?}");
    wait_until("nothing of the application on the desktop", SOON, || {
        live::win::windows::of(pid).is_empty().then_some(())
    });

    let status = app.run_molf(&["--status"]);
    assert_eq!(status.status.code(), Some(1), "not running is 1");
    assert!(status.stdout.contains("The daemon is not running."), "{}", status.stdout);
}

/// Two `molf` at once: one daemon, one window process (D96).
#[test]
fn two_at_once() {
    let app = App::bare(Options::default());
    let mut first = app.spawn_molf(&[]);
    let mut second = app.spawn_molf(&[]);
    let (left, stayed) = wait_until("one of the two to leave", STARTUP, || {
        match (first.try_wait().ok().flatten(), second.try_wait().ok().flatten()) {
            (Some(status), None) => Some((status, second.id())),
            (None, Some(status)) => Some((status, first.id())),
            (Some(a), Some(b)) => panic!("both left: {a:?} and {b:?}"),
            (None, None) => None,
        }
    });
    assert!(left.success(), "the second window process leaves with {left:?}");
    // The master that lost the lock tries it for a moment before it leaves
    // (`master::LOCK_WAIT`, DM2), and the window it came from is gone by
    // then.
    wait_until("one daemon", STARTUP, || (app.daemons().len() == 1).then_some(()));
    holds("one window process", Duration::from_secs(1), || app.windows_processes() == vec![stayed]);
    wait_until("the window that stayed is on the desktop", SOON, || {
        (live::win::windows::of(stayed).len() == 1).then_some(())
    });
    procs::kill(stayed);
}

/// What survives what (DM5, DM13, WIN9a): a crashed window leaves the
/// daemon and what runs in its sessions untouched — the daemon is in no job
/// of the window's — and a new window puts back the layout. A crashed
/// daemon leaves them too: each session lives in its holder, and the next
/// daemon — the master's next worker, or the next window's daemon — takes
/// them over, screen and all.
#[test]
fn restore() {
    let mut app = App::launch();

    let folder = app.root().join("marked");
    std::fs::create_dir_all(&folder).unwrap();
    assert!(app.run_molf(&[folder.to_str().unwrap()]).success());
    let sessions = wait_until("two sessions", SOON, || app.sessions().filter(|s| s.len() == 2));
    let marked = sessions.iter().find(|s| s.cwd.0.ends_with("marked")).expect("the session in the folder").id;
    let mark = format!("mark-{}", nonce());
    // `ping` is the `sleep` every Windows has: a console program that runs
    // until it is ended.
    app.type_line(marked, &format!("echo {mark} & ping -n 600 127.0.0.1 >nul"));
    app.wait_output(&mark, SOON);
    let daemon = app.daemons()[0];
    let sleeper = wait_until("the ping under a holder", SOON, || {
        app.holders()
            .into_iter()
            .flat_map(procs::descendants)
            .find(|(_, line)| line.to_lowercase().starts_with("ping "))
            .map(|(pid, _)| pid)
    });
    let before = app.sessions().unwrap();
    let layout = app.wait_layout("two windows with bounds", |l| {
        l.windows().len() == 2 && l.windows().iter().all(|w| w.bounds.is_some())
    });

    app.kill_window();
    assert!(procs::alive(daemon), "the daemon outlives the window");
    assert!(procs::alive(sleeper), "the ping outlives the window");
    let written = app.layout_written();
    app.relaunch();
    let sessions = app.sessions().unwrap();
    assert_eq!(identities(&sessions), identities(&before), "same sessions, same processes");
    assert_eq!(app.layout_since(written), layout);
    assert!(procs::alive(sleeper), "the ping outlives the new window");
    app.wait_screen(marked, "the mark still on the screen", |s| s.contains(&mark));
    wait_until("both windows on the desktop again", SOON, || (app.windows_on_screen().len() == 2).then_some(()));

    // The worker ends outright with the window open: the master starts
    // another, which takes the sessions over; the window reconnects.
    let workers = app.workers();
    assert_eq!(workers.len(), 1, "workers: {workers:?}");
    let run = app.observer().run();
    procs::kill(workers[0]);
    wait_until("another worker", STARTUP, || app.workers().into_iter().find(|w| *w != workers[0]));
    wait_until("the same sessions", STARTUP, || app.sessions().filter(|s| identities(s) == identities(&before)));
    assert_ne!(app.observer().run(), run, "a new run");
    assert!(procs::alive(sleeper), "the same ping");
    app.wait_screen(marked, "the mark on the new worker's screen", |s| s.contains(&mark));

    // Master and worker together, and the window with them: the next
    // window starts a daemon, which takes the sessions over.
    let daemons = app.daemons();
    for pid in daemons.iter().chain(app.workers().iter()) {
        procs::kill(*pid);
    }
    app.kill_window();
    wait_until("the old daemon gone", SOON, || daemons.iter().all(|pid| !procs::alive(*pid)).then_some(()));
    assert!(procs::alive(sleeper), "the ping outlives its daemon");
    app.relaunch();
    let after = wait_until("the same sessions", STARTUP, || app.sessions().filter(|s| s.len() == before.len()));
    assert_eq!(identities(&after), identities(&before), "the same ids, names and order");
    assert_ne!(app.daemons(), daemons, "a new daemon");
    app.wait_screen(marked, "the mark after the daemon's death", |s| s.contains(&mark));
    assert!(procs::alive(sleeper), "the same ping, still");

    // `molf --stop` ends everything: the holders and the ping with them.
    assert!(app.run_molf(&["--stop"]).success());
    wait_until("the holders gone", Duration::from_secs(15), || app.holders().is_empty().then_some(()));
    wait_until("the ping gone with its session", Duration::from_secs(15), || (!procs::alive(sleeper)).then_some(()));
}

/// The tray's process lives exactly as long as the daemon (TR2) and is a
/// child of it; the icon is added while it lives and again after Explorer
/// restarts; its menu opens a window and stops all sessions (TR4);
/// `"tray": false` ends it without a restart.
#[test]
fn tray() {
    let mut app = App::launch_with(Options { tray: true, ..Options::default() });
    let daemons = app.daemons();
    assert_eq!(daemons.len(), 1, "daemons: {daemons:?}");
    let tray = wait_until("the tray's process", SOON, || app.trays().first().copied());
    // The worker starts it, under the master (D308).
    let workers = app.workers();
    assert_eq!(workers.len(), 1, "workers: {workers:?}");
    assert_eq!(procs::parent_of(tray), Some(workers[0]), "the daemon's worker started it");
    assert_eq!(procs::parent_of(workers[0]), Some(daemons[0]), "under the master");
    assert_eq!(app.windows_processes(), vec![app.pid()], "the tray is not a window process");
    let added = |app: &App| app.daemon_log().matches("tray: icon added").count();
    wait_until("the icon added", SOON, || (added(&app) == 1).then_some(()));
    assert!(live::win::windows::of(tray).is_empty(), "the tray shows no window of its own");

    // A restarted Explorer makes a new taskbar; the icon comes back to it.
    app.restart_explorer();
    wait_until("the icon added again after Explorer", STARTUP, || (added(&app) == 2).then_some(()));

    // The menu: what is, then what can be done; chosen with the mouse.
    let at = |items: &[(String, (i32, i32))], name: &str| {
        items.iter().find(|(text, _)| text == name).map(|(_, at)| *at).unwrap_or_else(|| panic!("no {name}"))
    };
    let items = app.tray_menu(tray);
    let names: Vec<&str> = items.iter().map(|(text, _)| text.as_str()).collect();
    assert_eq!(names, ["1 session running", "Open window", "Shut down daemon"], "the menu");
    // With a window open, Open window is `molf` without a folder: the window
    // there comes to the front (TR4, «Расхождение»), handed the right to by
    // the `molf` the tray started.
    app.click(at(&items, "Open window"));
    wait_until("the tray's choice taken", SOON, || {
        app.daemon_log().contains("tray: menu closed chosen=1").then_some(())
    });
    wait_until("the window in front", SOON, || {
        (live::win::windows::foreground_owner() == Some(app.pid())).then_some(())
    });
    assert_eq!(app.layout().map(|l| l.windows().len()), Some(1), "raised, not opened");

    std::fs::write(app.dirs.daemon_file(), live::win::daemon_json(false)).unwrap();
    wait_until("the tray's process gone", SOON, || app.trays().is_empty().then_some(()));
    std::fs::write(app.dirs.daemon_file(), live::win::daemon_json(true)).unwrap();
    let tray = wait_until("the tray's process back", SOON, || app.trays().first().copied());

    let items = app.tray_menu(tray);
    app.click(at(&items, "Shut down daemon"));
    wait_until("the daemon stopped from the tray", SOON, || app.daemons().is_empty().then_some(()));
    wait_until("the tray to leave with the daemon", SOON, || app.trays().is_empty().then_some(()));
    let window = app.wait_window_exit(SOON);
    assert!(window.success(), "the window process leaves with {window:?}");
}

/// Tabs, a split and a tab torn off into a window and closed again, all
/// from the keyboard with the Windows layer's keys (windowing.md, WIN16);
/// `ctrl-v` pastes the clipboard into the terminal.
#[test]
fn layout_and_paste() {
    use xa11y::Key::{Ctrl, Shift};
    let app = App::launch();
    // The session list is a group too; the terminals' are counted.
    let groups = |l: &molf_layout::Workspace| {
        l.windows()[0].groups().filter(|g| g.tabs().iter().any(|t| t.session().is_some())).count()
    };

    app.chord('t', &[Ctrl, Shift]);
    app.wait_layout("a second tab", |l| l.windows()[0].terminals() == 2);
    app.chord('d', &[Ctrl, Shift]);
    app.wait_layout("a split beside it", |l| groups(l) == 2 && l.windows()[0].terminals() == 3);
    app.chord('n', &[Ctrl, Shift]);
    app.wait_layout("the tab torn off into a window", |l| l.windows().len() == 2);
    wait_until("two windows on the desktop", SOON, || (app.windows_on_screen().len() == 2).then_some(()));
    app.chord('w', &[Ctrl, Shift]);
    app.wait_layout("the torn-off window closed with its tab", |l| l.windows().len() == 1);

    let line = format!("p-{}", nonce());
    let copied = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", &format!("Set-Clipboard -Value 'echo {line}'")])
        .status()
        .expect("powershell runs");
    assert!(copied.success());
    app.chord('v', &[Ctrl]);
    app.keys("");
    app.wait_output(&line, SOON);
}

/// A tab carried out of the window by the mouse becomes a window of its own
/// with the same process; carried back onto the first window it rejoins it
/// and the second closes (windowing.md, acceptance 2 and 3).
#[test]
fn a_tab_dragged_out_and_back() {
    use xa11y::Key::{Ctrl, Shift};
    let app = App::launch();
    app.chord('t', &[Ctrl, Shift]);
    app.wait_layout("two tabs", |l| l.windows()[0].terminals() == 2);
    let torn = app.front_session();
    let name = format!("torn-{}", nonce());
    app.observer().call(molf_proto::Call::Rename { session: torn, name: Some(name.clone()) });
    let incarnation =
        wait_until("the session renamed", SOON, || app.observer().session(torn).filter(|s| s.name == name)).incarnation;
    let tab = live::named(live::role::TAB, &name);
    let centre = |bounds: live::win::Rect| (bounds.x + bounds.width as i32 / 2, bounds.y + bounds.height as i32 / 2);
    let at = |app: &App| {
        let found = app.wait_for(&tab, SOON).into_iter().next().unwrap();
        centre(found.data().bounds.expect("a tab with bounds"))
    };

    // Out, onto empty desktop to the right of the window.
    let first = app.windows_on_screen().into_iter().next().unwrap();
    let (_, top, right, _) = live::win::windows::rect(first.hwnd);
    app.drag(at(&app), (right + 40, top + 200));
    app.wait_layout("a second window", |l| l.windows().len() == 2);
    wait_until("two windows on the desktop", SOON, || (app.windows_on_screen().len() == 2).then_some(()));
    assert_eq!(app.observer().session(torn).unwrap().incarnation, incarnation, "the same process");

    // Back onto the first window's terminal.
    // Where the first window still shows: the second, moved onto the
    // display, lies over most of it.
    let (left, top, _, bottom) = live::win::windows::rect(first.hwnd);
    let second = app.windows_on_screen().into_iter().find(|w| w.hwnd != first.hwnd).unwrap();
    let (second_left, _, _, _) = live::win::windows::rect(second.hwnd);
    assert!(second_left > left + 40, "the second window covers the first: {second_left} over {left}");
    let from = at(&app);
    let to = (left + 20, (top + bottom) / 2);
    app.drag(from, to);
    let back = live::poll(SOON, || app.layout().filter(|l| l.windows().len() == 1 && l.windows()[0].terminals() == 2));
    if back.is_none() {
        let windows: Vec<_> =
            app.windows_on_screen().into_iter().map(|w| (w.title.clone(), live::win::windows::rect(w.hwnd))).collect();
        let layout = app.layout().map(|l| l.windows().iter().map(|w| w.terminals()).collect::<Vec<_>>());
        panic!("the tab dragged from {from:?} to {to:?} did not rejoin: terminals per window {layout:?}; {windows:?}");
    }
    wait_until("one window on the desktop", SOON, || (app.windows_on_screen().len() == 1).then_some(()));
}

/// A layout with AltGr and dead keys (WIN16): `@` is AltGr+Q and `ê` is
/// `^` then `e` on the German one — typed through it, with the keys a
/// keyboard sends, the characters reach the shell.
#[test]
fn altgr_and_dead_keys_of_another_layout() {
    const VK_RMENU: u16 = 0xa5;
    const VK_OEM_5: u16 = 0xdc;
    let (q, e) = (u16::from(b'Q'), u16::from(b'E'));
    let app = App::launch();
    app.german_keyboard();

    let mark = format!("a{}", nonce());
    app.type_text(&format!("echo {mark}"));
    app.virtual_keys(&[(VK_RMENU, true), (q, true), (q, false), (VK_RMENU, false)]);
    app.keys("b");
    let typed = live::poll(SOON, || app.screen(app.front_session()).filter(|s| s.contains(&format!("{mark}@b"))));
    assert!(typed.is_some(), "AltGr+Q gave no @:\n{}", app.screen(app.front_session()).unwrap_or_default());

    app.type_text(&format!("echo {mark}"));
    app.virtual_keys(&[(VK_OEM_5, true), (VK_OEM_5, false), (e, true), (e, false)]);
    app.keys("");
    app.wait_output(&format!("{mark}\u{ea}"), SOON);
}

/// Another host over the system's `ssh` (spec/remote.md RM4,
/// spec/windows.md slice 9): Win32-OpenSSH reaches an `sshd` on the host
/// running the stand (`stand_far.rs`), `molf-server proxy` there starts a
/// daemon, a session it shows comes into the window's list, and what is
/// typed in its tab here is read over there.
#[test]
#[ignore = "run by `cargo xtask windows-live hosts`, with the far side on the host"]
fn a_host_over_ssh() {
    use xa11y::Key::Ctrl;
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is the step's to set"));
    let (host, name, typed) = (var("MOLF_TEST_HOST"), var("MOLF_TEST_FAR_NAME"), var("MOLF_TEST_FAR_TYPED"));
    let app =
        App::launch_with(Options { settings: Some(format!(r#"{{ "hosts": ["{host}"] }}"#)), ..Options::default() });
    let row = live::named(live::role::LIST_ITEM, &name);
    app.wait_for(&row, std::time::Duration::from_secs(300));
    // The far host's rows come after this machine's: the second.
    app.chord('2', &[Ctrl]);
    app.wait_terminal_line(&name);
    // A click into the terminal that shows it: the row brought it forward,
    // the keyboard stays where it was until a hand moves it.
    let terminal = app
        .all(live::role::TERMINAL)
        .into_iter()
        .find(|terminal| terminal.data().value.as_deref().is_some_and(|text| text.contains(&name)))
        .expect("the far session's terminal");
    let bounds = terminal.data().bounds.expect("a terminal with bounds");
    app.click((bounds.x + bounds.width as i32 / 2, bounds.y + bounds.height as i32 / 2));
    app.keys(&format!("echo {typed}"));
    // Run over there and shown here: the shell there printed it back.
    app.wait_terminal_line(&typed);
}

/// A key behind a passphrase (D201, D213), on Windows: Win32-OpenSSH asks
/// through `SSH_ASKPASS` — `molf.exe`, a window program whose answer goes
/// out on the pipe `ssh` gave it — and the window asks in a sheet. Each
/// question is answered until the far session shows: without
/// `ControlMaster` every `ssh` of the window asks its own (#405).
#[test]
#[ignore = "run by `cargo xtask windows-live hosts`, with the far side on the host"]
fn a_host_behind_a_passphrase() {
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is the step's to set"));
    let (host, name, passphrase) = (var("MOLF_TEST_HOST"), var("MOLF_TEST_FAR_NAME"), var("MOLF_TEST_PASSPHRASE"));
    let app =
        App::launch_with(Options { settings: Some(format!(r#"{{ "hosts": ["{host}"] }}"#)), ..Options::default() });
    let (connect, row) = (live::named(live::role::BUTTON, "Connect"), live::named(live::role::LIST_ITEM, &name));
    let mut asked = 0;
    let found = live::poll(Duration::from_secs(300), || {
        if !app.all(&connect).is_empty() {
            asked += 1;
            app.keys(&passphrase);
            let answered = live::poll(SOON, || app.all(&connect).is_empty().then_some(()));
            assert!(
                answered.is_some(),
                "question {asked} stayed after the answer. The tree:\n{}\nThe window's log:\n{}",
                app.dump(),
                app.window_log()
            );
        }
        (!app.all(&row).is_empty()).then_some(())
    });
    assert!(
        found.is_some(),
        "the far session never showed after {asked} questions. The tree:\n{}\nThe window's log:\n{}",
        app.dump(),
        app.window_log()
    );
    assert!(asked > 0, "the far host was reached without its passphrase");
    eprintln!("the passphrase was asked {asked} times");
    // `ssh` runs without a console of its own: one would open an empty
    // terminal window over molf's and take the keyboard.
    let stray: Vec<String> = live::win::windows::all()
        .into_iter()
        .map(|window| window.title)
        .filter(|title| title.to_lowercase().contains("ssh"))
        .collect();
    assert!(stray.is_empty(), "windows of ssh on the desktop: {stray:?}");
}

fn identities(sessions: &[SessionInfo]) -> Vec<(SessionId, u32, String)> {
    sessions.iter().map(|s| (s.id, s.incarnation, s.name.clone())).collect()
}

/// An agent's turn as the daemon sees it (S8–S11), on Windows: the stand-in
/// `claude.cmd` from `fixtures/fake-bin` reports through OSC 7501 (D297),
/// through ConPTY. The state follows its reports, the title names the
/// session (D106), and its last report ends the agent.
///
/// A session's environment on Windows is the person's from the registry
/// (D266), not the window's: the stand-in and its gates are named in the
/// shell itself, as an agent installed in a folder of the person's own
/// would be.
#[test]
fn agent() {
    let fake_bin = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures").join("fake-bin");
    let app = App::launch();
    let gates = app.root().join("gates");
    std::fs::create_dir_all(&gates).unwrap();

    let session = app.front_session();
    app.command(&format!(
        "set \"PATH=%PATH%;{}\" & set \"FAKE_AGENT_GATE={}\" & claude",
        fake_bin.display(),
        gates.display()
    ));
    let working =
        live::poll(SOON, || with_agent(&app, session).filter(|s| state(s) == Some(molf_proto::AgentState::Working)));
    if working.is_none() {
        let info = app.observer().session(session);
        let screen = app.screen(session).unwrap_or_default();
        panic!(
            "the agent never showed at work: {info:?}\nThe screen:\n{screen}\nThe daemon's log:\n{}",
            app.daemon_log()
        );
    }

    open(&gates, 1);
    wait_until("the agent waiting", SOON, || {
        with_agent(&app, session).filter(|s| state(s) == Some(molf_proto::AgentState::Waiting))
    });
    open(&gates, 2);
    wait_until("the agent done, and seen in the front tab", SOON, || {
        with_agent(&app, session)
            .filter(|s| state(s) == Some(molf_proto::AgentState::Done) && s.agent.as_ref().is_some_and(|a| a.seen))
    });

    open(&gates, 3);
    wait_until("the agent's name for the conversation", SOON, || {
        app.observer().session(session).filter(|s| s.name == "Flaky tests in session.rs")
    });

    // Its last report clears it, as Claude Code does on its way out.
    open(&gates, 4);
    app.wait_output("bye", SOON);
    wait_until("the agent gone with its process", SOON, || {
        app.observer().session(session).filter(|s| s.agent.is_none())
    });
}

/// A turn in a tab nobody looks at is news (S11): a toast with the
/// session's name, shown by the shell through GPUI's notifications and the
/// app identity molf registers (WIN17).
#[test]
fn an_agent_waiting_out_of_sight_is_a_toast() {
    use xa11y::Key::{Ctrl, Shift};
    let fake_bin = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures").join("fake-bin");
    let app = App::launch();
    let gates = app.root().join("gates");
    std::fs::create_dir_all(&gates).unwrap();
    let session = app.front_session();
    // Another tab in front: the agent's is out of sight.
    app.chord('t', &[Ctrl, Shift]);
    app.wait_layout("a second tab in front", |l| {
        l.front_session().is_some_and(|front| front.id != session.0) && l.windows()[0].terminals() == 2
    });
    app.type_line(
        session,
        &format!("set \"PATH=%PATH%;{}\" & set \"FAKE_AGENT_GATE={}\" & claude", fake_bin.display(), gates.display()),
    );
    wait_until("the agent at work", SOON, || with_agent(&app, session));
    // A name of this run's own: the shell keeps other runs' toasts.
    let name = format!("toast-{}", nonce());
    app.observer().call(molf_proto::Call::Rename { session, name: Some(name.clone()) });
    wait_until("the session renamed", SOON, || app.observer().session(session).filter(|s| s.name == name));
    open(&gates, 1);
    wait_until("the agent waiting", SOON, || {
        with_agent(&app, session).filter(|s| state(s) == Some(molf_proto::AgentState::Waiting))
    });
    wait_until("a toast with the session's name", SOON, || (app.toasts_saying(&name) == 1).then_some(()));
    // The agent ends: its note is taken back, not left to time out.
    open(&gates, 2);
    open(&gates, 3);
    open(&gates, 4);
    app.wait_output("bye", SOON);
    wait_until("the toast taken back with the agent's end", SOON, || (app.toasts_saying(&name) == 0).then_some(()));
}

/// A window started without a console — a shortcut, opened by Explorer,
/// whose "Start in" is System32 — opens its first terminal at home, not in
/// the launcher's folder (S5); started from a terminal it keeps that folder,
/// as every other test here does.
#[test]
fn a_shortcut_opens_at_home() {
    let app = App::bare(Options::default());
    let shortcut = app.root().join("molf.lnk");
    let quoted: Vec<String> = app.dirs.as_args().iter().map(|arg| format!("\"{arg}\"")).collect();
    let script = format!(
        "$s = (New-Object -ComObject WScript.Shell).CreateShortcut('{}'); $s.TargetPath = '{}'; \
         $s.Arguments = '{}'; $s.WorkingDirectory = \"$env:SystemRoot\\System32\"; $s.Save()",
        shortcut.display(),
        app.binary().display(),
        quoted.join(" "),
    );
    let made = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &script]).status();
    assert!(made.is_ok_and(|status| status.success()), "the shortcut was not made");
    // Explorer opens it as a double click does: molf.exe is its child, with
    // no console to inherit.
    let _ = std::process::Command::new("explorer.exe").arg(&shortcut).status();
    let sessions = wait_until("the first terminal", STARTUP, || app.sessions().filter(|s| !s.is_empty()));
    let home = std::path::PathBuf::from(std::env::var("USERPROFILE").expect("a profile"));
    assert_eq!(sessions[0].cwd.0, home, "the first terminal's folder");
}

/// The settings window (C13, C14): opened by the window's button, a choice in it
/// lands in `settings.json` and shows as made, and its own button closes
/// it.
#[test]
fn settings() {
    use live::{named, role};
    let app = App::launch();
    app.press(&named(role::BUTTON, "Settings"));
    let titled = |title: &str| app.windows_on_screen().iter().any(|window| window.title == title);
    wait_until("the settings window on the desktop", SOON, || titled("Settings").then_some(()));
    app.press(&named(role::RADIO, "Light"));
    wait_until("settings.json says light", SOON, || {
        let written = std::fs::read_to_string(app.dirs.settings_file()).ok()?;
        let value: serde_json::Value = serde_json::from_str(&written).ok()?;
        (value["appearance"]["mode"] == "light").then_some(())
    });
    wait_until("Light shown as picked", SOON, || {
        let light = app.all(&named(role::RADIO, "Light")).into_iter().next()?;
        (light.data().states.checked == Some(xa11y::Toggled::On)).then_some(())
    });
    app.press(&named(role::BUTTON, "Close settings"));
    wait_until("the settings window gone", SOON, || (!titled("Settings")).then_some(()));
}

/// Dictation through WASAPI (V1, WIN20): the key opens the default
/// microphone and the pill shows, the key again closes it and judges what
/// it heard. The stand's microphone records zeros, so the window says it
/// heard only silence — which it can say only of samples that came. A
/// microphone that hears something gets as far as the daemon, which has no
/// key here and says so; either way the capture worked.
#[test]
fn dictation_hears_the_microphone() {
    use xa11y::Key::Ctrl;
    let app = App::launch();
    app.chord('q', &[Ctrl]);
    app.wait_for(&live::named(live::role::BUTTON, "Stop and paste here"), SOON);
    // Long enough for silence to be worth naming.
    std::thread::sleep(Duration::from_secs(1));
    app.chord('q', &[Ctrl]);
    let said = live::poll(SOON, || {
        app.all(live::role::LABEL)
            .into_iter()
            .filter_map(|label| label.data().name.clone().or(label.data().value.clone()))
            .find(|name| {
                name.starts_with("The microphone gave only silence") || name.starts_with("Dictation needs an API key")
            })
    });
    let said = said.unwrap_or_else(|| panic!("the window said nothing of the recording. The tree:\n{}", app.dump()));
    eprintln!("dictation: {said}");
}

fn with_agent(app: &App, session: SessionId) -> Option<SessionInfo> {
    app.observer().session(session).filter(|s| s.agent.is_some())
}

fn state(session: &SessionInfo) -> Option<molf_proto::AgentState> {
    session.agent.as_ref().map(|a| a.state)
}

/// Lets the stand-in agent go on past beat `n`.
fn open(gates: &std::path::Path, n: u32) {
    std::fs::write(gates.join(n.to_string()), "").expect("the gate directory exists");
}
