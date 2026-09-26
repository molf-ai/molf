//! Layer 3 on macOS (TS9): everything assembled on the real desktop, driven
//! over the protocol. What Linux checks through the accessibility tree and
//! synthetic input is layer 2's here; the daemon, the pty, the shell, the
//! state files, the second start, the crashes, the agent's hooks and the
//! tray are the real thing.

use std::{path::Path, time::Duration};

use live::{
    SOON, STARTUP, holds,
    mac::{App, Options, procs, windows},
    nonce, wait_until,
};
use molf_proto::{AgentState, SessionId, SessionInfo};

/// One daemon, detached; typing reaches a shell and its output the daemon's
/// screen; the window is on screen; `molf DIR` opens a window in the running
/// process; `--stop` ends everything.
#[test]
fn smoke() {
    let mut app = App::launch();

    let daemons = app.daemons();
    assert_eq!(daemons.len(), 1, "daemons: {daemons:?}");
    let daemon = daemons[0];
    assert_eq!(procs::session_of(daemon), Some(daemon), "the daemon leads a session of its own (setsid)");
    assert_ne!(procs::parent_of(daemon), Some(app.pid()), "the daemon is not the window's child");
    assert!(app.dirs.socket().exists(), "the socket is in the test's runtime directory");

    let line = format!("s-{}", nonce());
    app.command(&format!("echo {line}"));
    app.wait_output(&line, SOON);

    let shown = app.windows_on_screen();
    assert_eq!(shown.len(), 1, "one window on screen: {shown:?}");
    assert_eq!(shown[0].layer, 0, "an ordinary window: {shown:?}");
    let layout =
        app.wait_layout("one window with bounds", |l| l.windows().len() == 1 && l.windows()[0].bounds.is_some());
    assert_eq!(layout.windows()[0].terminals(), 1);

    // `molf DIR` a second time: the running process opens the window, the
    // second one leaves (A4), and the session is in that folder.
    let second = app.run_molf(&["/tmp"]);
    assert!(second.success(), "the second molf leaves with {:?}\n{}", second.status, second.stderr);
    app.wait_layout("two windows", |l| l.windows().len() == 2);
    wait_until("two windows on screen", SOON, || (app.windows_on_screen().len() == 2).then_some(()));
    assert_eq!(app.windows_processes(), vec![app.pid()], "one window process");
    let sessions = wait_until("two sessions", SOON, || app.sessions().filter(|s| s.len() == 2));
    assert!(sessions.iter().any(|s| s.cwd.0.ends_with("tmp")), "a session in /tmp: {sessions:?}");

    // The pty follows the size a client gave it, and the program inside
    // sees it: typed here through a client that resized nothing, the shell
    // still answers with the window's geometry.
    let front = app.front_session();
    let info = app.observer().session(front).unwrap();
    app.command("stty size");
    app.wait_output(&format!("{} {}", info.rows, info.cols), SOON);

    let pid = app.pid();
    let stop = app.run_molf(&["--stop"]);
    assert!(stop.success(), "--stop: {:?}\n{}", stop.status, stop.stderr);
    assert!(app.daemons().is_empty(), "no daemon after --stop returned");
    let window = app.wait_window_exit(SOON);
    assert!(window.success(), "the window process leaves with the daemon (D105): {window:?}");
    wait_until("nothing of the application on screen", SOON, || windows::of(pid).is_empty().then_some(()));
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
    assert_eq!(app.daemons().len(), 1, "one daemon");
    holds("one window process", Duration::from_secs(1), || app.windows_processes() == vec![stayed]);
    wait_until("the window that stayed is on screen", SOON, || (windows::of(stayed).len() == 1).then_some(()));
    procs::kill(stayed);
}

/// What survives what (DM13): a crashed window leaves the daemon and its
/// processes untouched, and a new window puts back the layout that was
/// written; a crashed daemon loses the processes but not the sessions.
#[test]
fn restore() {
    let mut app = App::launch();

    // A second window, and in it a process with a mark on screen.
    assert!(app.run_molf(&["/tmp"]).success());
    let sessions = wait_until("two sessions", SOON, || app.sessions().filter(|s| s.len() == 2));
    let marked = sessions.iter().find(|s| s.cwd.0.ends_with("tmp")).expect("the session in /tmp").id;
    let mark = format!("mark-{}", nonce());
    app.type_line(marked, &format!("sh -c 'echo {mark}; sleep 600'"));
    app.wait_output(&mark, SOON);
    let daemon = app.daemons()[0];
    let sleeper = wait_until("the sleep under the daemon", SOON, || {
        procs::descendants(daemon).into_iter().find(|(_, line)| line == "sleep 600").map(|(pid, _)| pid)
    });
    let before = app.sessions().unwrap();
    let layout = app.wait_layout("two windows with bounds", |l| {
        l.windows().len() == 2 && l.windows().iter().all(|w| w.bounds.is_some())
    });

    // The window crashes. The daemon, the sessions and the sleep stay; a new
    // window puts back the same layout, ids and all.
    app.kill_window();
    assert!(procs::alive(sleeper), "the sleep outlives the window");
    let written = app.layout_written();
    app.relaunch();
    let sessions = app.sessions().unwrap();
    assert_eq!(identities(&sessions), identities(&before), "same sessions, same processes");
    assert_eq!(app.layout_since(written), layout);
    assert!(procs::alive(sleeper), "the sleep outlives the new window");
    app.wait_screen(marked, "the mark still on the screen", |s| s.contains(&mark));
    wait_until("both windows on screen again", SOON, || (app.windows_on_screen().len() == 2).then_some(()));

    // The daemon crashes with the window. A new window starts a new daemon,
    // which brings the sessions back as clean shells in the same folders,
    // under the same names and in the same order, and says what was lost.
    let run = app.observer().run();
    procs::kill(daemon);
    app.kill_window();
    wait_until("the old daemon gone", SOON, || (!procs::alive(daemon)).then_some(()));
    let written = app.layout_written();
    app.relaunch();
    let after = wait_until("the sessions back from the state file", SOON, || {
        app.sessions().filter(|s| s.len() == before.len() && s.iter().all(|s| s.lifecycle.is_running()))
    });
    assert_ne!(app.daemons(), vec![daemon], "a new daemon");
    assert_ne!(app.observer().run(), run, "a new run");
    let described = |sessions: &[SessionInfo]| {
        sessions.iter().map(|s| (s.id, s.name.clone(), s.user_name.clone(), s.cwd.clone())).collect::<Vec<_>>()
    };
    assert_eq!(described(&after), described(&before), "same sessions, names, folders, order");
    for session in &after {
        assert!(session.history_lost, "{} says its history is gone", session.name);
    }
    assert_eq!(app.layout_since(written), layout);
    wait_until("the sleep gone with the old daemon", SOON, || (!procs::alive(sleeper)).then_some(()));
}

/// The tray's process lives exactly as long as the daemon (TR2) and is a
/// child of it; the menu bar gains an item while it lives and loses it with
/// `"tray": false` (acceptance 6) and with the daemon; `--status` and
/// `--stop` answer from the command line (TR8).
#[test]
fn tray() {
    let bar_before = windows::menu_bar_items();
    let mut app = App::launch_with(Options { tray: true, ..Options::default() });
    let daemons = app.daemons();
    assert_eq!(daemons.len(), 1, "daemons: {daemons:?}");
    let tray = wait_until("the tray's process", SOON, || app.trays().first().copied());
    assert_eq!(procs::parent_of(tray), Some(daemons[0]), "the daemon started it");
    assert_eq!(app.windows_processes(), vec![app.pid()], "the tray is not a window process");
    wait_until("the item on the menu bar", SOON, || (windows::menu_bar_items() > bar_before).then_some(()));
    wait_until("the tray's own word for it", SOON, || app.daemon_log().contains("status item made").then_some(()));

    let status = app.run_molf(&["--status"]);
    assert!(status.success(), "--status: {:?}\n{}", status.status, status.stderr);
    assert!(status.stdout.contains("The daemon is running with 1 session."), "{}", status.stdout);
    let log = app.daemon_log();
    assert!(!log.contains("Connection reset"), "the command line says goodbye (PR1):\n{log}");

    // Off and on again without a restart: the process and the item follow.
    // (The helper is killed by the daemon here, so the log may well say
    // "reset" after this: that connection had no chance to say goodbye.)
    std::fs::write(app.dirs.daemon_file(), live::mac::daemon_json(false)).unwrap();
    wait_until("the tray's process gone", SOON, || app.trays().is_empty().then_some(()));
    wait_until("the item off the menu bar", SOON, || (windows::menu_bar_items() == bar_before).then_some(()));
    std::fs::write(app.dirs.daemon_file(), live::mac::daemon_json(true)).unwrap();
    wait_until("the tray's process back", SOON, || app.trays().first().copied());
    wait_until("the item back on the menu bar", SOON, || (windows::menu_bar_items() > bar_before).then_some(()));

    let stop = app.run_molf(&["--stop"]);
    assert!(stop.success(), "--stop: {:?}\n{}", stop.status, stop.stderr);
    assert!(stop.stdout.contains("The daemon has stopped."), "{}", stop.stdout);
    assert!(app.daemons().is_empty(), "no daemon after --stop returned");
    wait_until("the tray to leave with the daemon", SOON, || app.trays().is_empty().then_some(()));
    wait_until("the item gone with the daemon", SOON, || (windows::menu_bar_items() == bar_before).then_some(()));
    let window = app.wait_window_exit(SOON);
    assert!(window.success(), "the window process leaves with {window:?}");

    let status = app.run_molf(&["--status"]);
    assert_eq!(status.status.code(), Some(1), "not running is 1");
    assert!(status.stdout.contains("The daemon is not running."), "{}", status.stdout);
}

/// An agent's turn as the daemon sees it (S8–S11): the stand-in `claude`
/// from `fixtures/fake-bin`, found on `PATH` by the daemon's shim; its hooks
/// travel the real path — shim, `molf-hook`, the hook socket. The first
/// prompt names the session, the state follows the hooks, the title renames
/// it (D106), and the end of the process ends the agent.
#[test]
fn agent() {
    let fake_bin = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/fake-bin");
    let app = App::launch_with(Options {
        path_prepend: Some(fake_bin),
        dirs_in_root: vec![("FAKE_AGENT_GATE".into(), "gates".into())],
        ..Options::default()
    });
    let gates = app.root().join("gates");

    let session = app.front_session();
    app.command("claude");
    wait_until("the prompt to name the session, and the agent at work", SOON, || {
        with_agent(&app, session).filter(|s| s.name == "fix the tests" && state(s) == Some(AgentState::Working))
    });

    open(&gates, 1);
    wait_until("the agent waiting", SOON, || {
        with_agent(&app, session).filter(|s| state(s) == Some(AgentState::Waiting))
    });
    open(&gates, 2);
    // Seen at once: the session is in front of the window, and looking is
    // what marks it (S10). Out of sight it would wait for a look — layer 2.
    wait_until("the agent done, and seen in the front tab", SOON, || {
        with_agent(&app, session)
            .filter(|s| state(s) == Some(AgentState::Done) && s.agent.as_ref().is_some_and(|a| a.seen))
    });

    open(&gates, 3);
    wait_until("the agent's name for the conversation", SOON, || {
        app.observer().session(session).filter(|s| s.name == "Flaky tests in session.rs")
    });

    // The process ends: its hook says so, and so would the daemon's own
    // watch of the process had the hook not (kqueue here, pidfd on Linux).
    open(&gates, 4);
    app.wait_output("bye", SOON);
    wait_until("the agent gone with its process", SOON, || {
        app.observer().session(session).filter(|s| s.agent.is_none())
    });
}

fn identities(sessions: &[SessionInfo]) -> Vec<(SessionId, u32, String)> {
    sessions.iter().map(|s| (s.id, s.incarnation, s.name.clone())).collect()
}

fn with_agent(app: &App, session: SessionId) -> Option<SessionInfo> {
    app.observer().session(session).filter(|s| s.agent.is_some())
}

fn state(session: &SessionInfo) -> Option<AgentState> {
    session.agent.as_ref().map(|a| a.state)
}

/// Lets the stand-in agent go on past beat `n`.
fn open(gates: &Path, n: u32) {
    std::fs::write(gates.join(n.to_string()), "").expect("the gate directory exists");
}
