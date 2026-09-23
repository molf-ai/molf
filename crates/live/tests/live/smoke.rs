//! Everything assembled: one daemon, detached; typing reaches a shell and its
//! output reaches both the daemon's screen and the window's copy; the
//! default keys split and open tabs; the pty follows the window's size;
//! `molf DIR` opens a window in the running process; Quit leaves the daemon.

use std::time::Duration;

use live::{
    SOON, STARTUP,
    app::{App, Options},
    nonce, procs, role, wait_until,
};

#[test]
fn smoke() {
    let mut app = App::launch();

    // One daemon, out of the window's process tree and session, serving the
    // socket in this test's runtime directory.
    let daemons = app.daemons();
    assert_eq!(daemons.len(), 1, "daemons: {daemons:?}");
    let daemon = daemons[0];
    assert_eq!(procs::session_of(daemon), Some(daemon), "the daemon leads a session of its own (setsid)");
    assert_ne!(procs::parent_of(daemon), Some(app.pid()), "the daemon is not the window's child");
    assert!(app.dirs.socket().exists(), "the socket is in the test's runtime directory");

    // Input to output, through the daemon.
    //
    // TODO(lead): the window's own copy of the screen is not readable here.
    // The terminal publishes it as `aria_value`, and AccessKit's AT-SPI
    // adapter exposes a string value only as the name of a `Label`; a
    // `Terminal` shows text only through text-run children (GPUI's
    // `a11y_synthetic_children`). So a screen reader on Linux cannot read the
    // terminal either — a product bug, reported, not fixed in this slice.
    // Once the terminal has text runs, assert here that
    // `app.all(role::TERMINAL)[0].data().value` contains `line`.
    let line = format!("s-{}", nonce());
    app.command(&format!("echo {line}"));
    let first = app.wait_output(&line, SOON);

    // What the accessibility tree names: the window, a tab per session named
    // as the session is, the terminal.
    app.one(&live::named(role::WINDOW, "molf"));
    app.one(&live::named(role::TERMINAL, "Terminal"));
    let name = app.sessions().unwrap().into_iter().find(|s| s.id == first).unwrap().name;
    app.one(&live::named(role::TAB, &name));
    // TODO(lead, after the GUI merge): assert the accessible names of the
    // list's `+`, Stop and Bring here, and of the dialog buttons. On this
    // base they are unnamed `button` nodes — see the tree in any evidence.

    // Split right, then a new tab in the new group: three terminals in two
    // groups beside the list.
    app.key("ctrl+shift+d");
    app.wait_layout("a split", |l| terminal_groups(l) == 2);
    app.key("ctrl+shift+t");
    let layout = app.wait_layout("three terminals", |l| l.windows()[0].terminals() == 3);
    assert_eq!(terminal_groups(&layout), 2);
    wait_until("three sessions", SOON, || (app.sessions()?.len() == 3).then_some(()));
    let names: Vec<String> = app.sessions().unwrap().into_iter().map(|s| s.name).collect();
    let tabs = app.names(role::TAB);
    for name in &names {
        assert!(tabs.contains(name), "no tab named {name:?} among {tabs:?}");
    }

    // The pty follows the window: a larger window, a larger terminal, and
    // the program inside sees it.
    let front = app.front_session();
    let before = app.observer().session(front).unwrap();
    let win = app.main_window();
    app.x.resize(win, 1500, 950);
    let after = wait_until("the pty to grow with the window", SOON, || {
        app.observer().session(front).filter(|s| s.cols > before.cols && s.rows > before.rows)
    });
    app.command("stty size");
    app.wait_output(&format!("{} {}", after.rows, after.cols), SOON);

    // ctrl-c reaches the foreground program as an interrupt.
    let back = format!("c-{}", nonce());
    app.command("sleep 600");
    app.wait_screen(front, "sleep to start", |s| s.contains("sleep 600"));
    app.key("ctrl+c");
    app.command(&format!("echo {back}"));
    app.wait_output(&back, SOON);

    // `molf DIR` while a window runs: a new window in the running process,
    // with a terminal in that folder, and the second process leaves at once.
    let second = app.run_molf(&["/tmp"]);
    assert!(second.success(), "the second molf: {:?}\n{}", second.status, second.stderr);
    wait_until("a second X window of the first process", SOON, || (app.x_windows().len() == 2).then_some(()));
    let layout = app.wait_layout("two windows", |l| l.windows().len() == 2);
    let opened = layout.windows().iter().find(|w| w.number == 2).expect("window 2");
    let in_tmp = opened.tabs().find_map(|t| t.session()).expect("a terminal in window 2");
    let session = app.observer().session(molf_proto::SessionId(in_tmp.0)).unwrap();
    assert_eq!(session.cwd.as_path(), std::path::Path::new("/tmp"));
    assert_eq!(app.windows_processes(), vec![app.pid()], "one window process");

    // Quit closes the windows and leaves the daemon with every session.
    app.key("ctrl+shift+q");
    let status = app.wait_window_exit(SOON);
    assert!(status.success(), "Quit exits with {status:?}");
    assert_eq!(app.daemons(), vec![daemon], "the same daemon runs on");
    assert_eq!(app.sessions().map(|s| s.len()), Some(4), "every session lives on");
}

/// Two `molf` started at the same moment with no daemon running: the lock
/// lets one daemon serve (DM2), and the seat lets one process keep the
/// windows (A4); the other hands its window over and leaves with 0.
#[test]
fn two_at_once() {
    let app = App::bare(Options::default());
    let mut first = app.spawn_molf(&[]);
    let mut second = app.spawn_molf(&[]);
    let (left, stayed) = wait_until("one of the two to leave", STARTUP, || {
        match (first.exited(), second.exited()) {
            (Some(status), None) => Some((status, second.pid())),
            (None, Some(status)) => Some((status, first.pid())),
            (Some(a), Some(b)) => panic!("both left: {a:?} and {b:?}"),
            (None, None) => None,
        }
    });
    assert!(left.success(), "the second window process leaves with {left:?}");
    assert_eq!(app.daemons().len(), 1, "one daemon");
    live::holds("one window process", Duration::from_secs(1), || app.windows_processes() == vec![stayed]);
    // Without a folder the second start only brings the first window
    // forward; it opens none of its own.
    wait_until("the window that stayed is mapped", SOON, || (app.x.windows_of(stayed).len() == 1).then_some(()));
}

fn terminal_groups(layout: &molf_layout::Workspace) -> usize {
    layout.windows()[0].groups().filter(|g| g.tabs().iter().any(|t| t.session().is_some())).count()
}
