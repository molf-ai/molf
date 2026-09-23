//! What survives what (DM13, ST, W12). A crashed window leaves the daemon
//! and its processes untouched, and a new window puts back exactly the
//! layout that was written. A crashed daemon loses the processes but not the
//! sessions: same tabs, names, folders and order, new processes that say
//! their history is gone. Quit-and-stop-all ends the daemon for good.

use std::time::Duration;

use live::{SOON, app::App, holds, nonce, procs, wait_until};
use molf_proto::{Call, CallResult, SessionId, SessionInfo};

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

    // A name of the person's and an order of the person's, over the
    // protocol: the list's own gestures are layer 2's business.
    let first = app.sessions().unwrap()[0].id;
    let name = format!("named-{}", nonce());
    rename(&app, first, &name);
    reorder(&app, marked, 0);
    let before = wait_until("the rename and the move", SOON, || {
        app.sessions().filter(|s| s[0].id == marked && s.iter().any(|s| s.name == name))
    });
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
    // TODO(lead): also read the mark in the window's own copy, once the
    // terminal's text reaches AT-SPI (see the note in `smoke`).

    // The daemon crashes with the window. A new window starts a new daemon,
    // which brings the sessions back as clean shells in the same folders,
    // under the same names and in the same order, and says what was lost.
    let daemon = app.daemons();
    assert_eq!(daemon.len(), 1);
    let run = app.observer().run();
    procs::kill(daemon[0]);
    app.kill_window();
    wait_until("the old daemon gone", SOON, || (!procs::alive(daemon[0])).then_some(()));
    let written = app.layout_written();
    app.relaunch();
    let after = wait_until("the sessions back from the state file", SOON, || {
        app.sessions().filter(|s| s.len() == before.len() && s.iter().all(|s| s.lifecycle.is_running()))
    });
    assert_ne!(app.daemons(), daemon, "a new daemon");
    // Incarnations count within one run of the daemon and start over with
    // the next; the run is what tells the old processes from the new (PR16).
    assert_ne!(app.observer().run(), run, "a new run");
    let described = |sessions: &[SessionInfo]| {
        sessions.iter().map(|s| (s.id, s.name.clone(), s.user_name.clone(), s.cwd.clone())).collect::<Vec<_>>()
    };
    assert_eq!(described(&after), described(&before), "same sessions, names, folders, order");
    for session in &after {
        assert!(session.history_lost, "{} says its history is gone", session.name);
    }
    assert_eq!(app.layout_since(written), layout);
    // TODO(lead): the "history lost" line is a plain text element, not in
    // the accessibility tree; `history_lost` above is what the window reads.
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

fn rename(app: &App, session: SessionId, name: &str) {
    let result = app.observer().call(Call::Rename { session, name: Some(name.into()) });
    assert!(matches!(result, Some(CallResult::Ok)), "rename: {result:?}");
}

fn reorder(app: &App, session: SessionId, index: u32) {
    let result = app.observer().call(Call::ReorderSession { session, index });
    assert!(matches!(result, Some(CallResult::Ok)), "reorder: {result:?}");
}
