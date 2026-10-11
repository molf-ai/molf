//! What survives what (DM13, W12). A crashed window leaves the daemon and
//! its processes untouched, and a new window puts back exactly the layout
//! that was written. A crashed daemon takes its sessions with it: the window
//! comes back where it was, with one fresh shell. Quit-and-stop-all ends the
//! daemon for good.

use std::time::Duration;

use live::{SOON, app::App, holds, nonce, procs, wait_until};
use molf_proto::{SessionId, SessionInfo};

#[test]
fn restore() {
    let mut app = App::launch();

    // Two tabs, a split, and in the split a process with a mark on screen.
    app.key("ctrl+shift+t");
    app.wait_layout("two tabs", |l| l.windows()[0].terminals() == 2);
    app.key("ctrl+shift+d");
    app.wait_layout("a split", |l| l.windows()[0].terminals() == 3);
    let marked = app.front_session();
    let mark = format!("mark-{}", nonce());
    app.command(&format!("sh -c 'echo {mark}; sleep 600'"));
    app.wait_output(&mark, SOON);
    let sleeper = wait_until("the sleep in the split", SOON, || {
        procs::started_in(app.root(), &["sleep", "600"]).first().copied()
    });

    let before = app.sessions().unwrap();
    let layout = app.wait_layout("the layout written with its bounds", |l| l.windows()[0].bounds.is_some());
    let geometry = app.x.geometry(app.main_window()).unwrap();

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
    app.wait_terminal_line(&mark);

    // The daemon crashes with the window. A new window starts a new daemon,
    // which has none of the old sessions: the window comes back where it
    // was, with one fresh shell.
    let daemon = app.daemons();
    assert_eq!(daemon.len(), 1);
    let run = app.observer().run();
    procs::kill(daemon[0]);
    app.kill_window();
    wait_until("the old daemon gone", SOON, || (!procs::alive(daemon[0])).then_some(()));
    app.relaunch();
    let after = wait_until("one fresh shell", SOON, || app.sessions().filter(|s| s.len() == 1));
    assert!(before.iter().all(|s| s.id != after[0].id), "none of the old sessions");
    assert_ne!(app.daemons(), daemon, "a new daemon");
    assert_ne!(app.observer().run(), run, "a new run");
    let restored = app.x.geometry(app.main_window()).unwrap();
    assert_eq!(restored, geometry, "the window where it was");

    // Quit and stop all, from the palette: the daemon ends, and nothing
    // starts it again.
    app.key("ctrl+shift+p");
    app.x.type_text(app.main_window(), "Quit and stop all sessions");
    app.key("Return");
    let status = app.wait_window_exit(SOON);
    assert!(status.success(), "the window exits with {status:?}");
    wait_until("the daemon gone", SOON, || app.daemons().is_empty().then_some(()));
    holds("no daemon comes back", Duration::from_secs(2), || {
        !app.observer().answers() && app.daemons().is_empty() && !app.dirs.socket().exists()
    });
}

fn identities(sessions: &[SessionInfo]) -> Vec<(SessionId, u32, String)> {
    sessions.iter().map(|s| (s.id, s.incarnation, s.name.clone())).collect()
}
