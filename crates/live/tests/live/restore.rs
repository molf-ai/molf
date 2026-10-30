//! What survives what (DM13–DM20, W12). A crashed window leaves the
//! daemon and its processes untouched, and a new window puts back exactly
//! the layout that was written. A crashed daemon leaves them too: each
//! session lives in its holder, and the next daemon — started by the master
//! at once, or by the next window — takes them over, screen and all. Shut
//! down daemon ends every program, asking first while one runs; the tabs
//! coming back afterwards are `reboot`'s.

use std::time::Duration;

use live::{SOON, STARTUP, app::App, holds, nonce, procs, role, wait_until};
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

    // The daemon's worker crashes with the window open. The master starts
    // another, which takes the sessions over; the window reconnects to it.
    let workers = app.workers();
    assert_eq!(workers.len(), 1);
    let run = app.observer().run();
    procs::kill(workers[0]);
    wait_until("another worker", STARTUP, || app.workers().into_iter().find(|w| *w != workers[0]));
    wait_until("the same sessions", STARTUP, || app.sessions().filter(|s| identities(s) == identities(&before)));
    assert_ne!(app.observer().run(), run, "a new run");
    assert!(procs::alive(sleeper), "the same program");
    app.wait_screen(marked, "the mark on the new daemon's screen", |s| s.contains(&mark));

    // The whole daemon dies with the window: master and worker. The next
    // window starts a new one, which takes the sessions over; the window
    // comes back where it was, with them.
    let daemons = app.daemons();
    // The worker first: one that outlives its master by a moment hands
    // the sessions to a daemon of its own (D312), which is not a crash.
    for pid in app.workers().iter().chain(daemons.iter()) {
        procs::kill(*pid);
    }
    app.kill_window();
    wait_until("the old daemon gone", SOON, || daemons.iter().all(|pid| !procs::alive(*pid)).then_some(()));
    assert!(procs::alive(sleeper), "the program outlives its daemon");
    app.relaunch();
    let after = wait_until("the same sessions", STARTUP, || app.sessions().filter(|s| s.len() == before.len()));
    assert_eq!(identities(&after), identities(&before), "the same ids, names and order");
    assert!(procs::alive(sleeper));
    app.wait_screen(marked, "the mark after the daemon's death", |s| s.contains(&mark));
    assert_ne!(app.daemons(), daemons, "a new daemon");
    let restored = app.x.geometry(app.main_window()).unwrap();
    assert_eq!(restored, geometry, "the window where it was");

    // Shut down daemon, from the palette, with the sleep running: asked
    // first; the yes ends everything, and nothing starts it again.
    app.key("ctrl+shift+p");
    app.x.type_text(app.main_window(), "Shut down daemon");
    app.key("Return");
    let yes = live::named(role::BUTTON, "Shut down");
    wait_until("the question", SOON, || (!app.all(&yes).is_empty()).then_some(()));
    assert!(procs::alive(sleeper), "nothing stopped before the yes");
    let (x, y) = live::centre(app.locate(1, &yes));
    app.x.move_to(x, y);
    app.x.click(1, 1);
    let status = app.wait_window_exit(SOON);
    assert!(status.success(), "the window exits with {status:?}");
    wait_until("the daemon gone", SOON, || app.daemons().is_empty().then_some(()));
    wait_until("the holders gone", SOON, || app.holders().is_empty().then_some(()));
    assert!(!procs::alive(sleeper), "the sleep ended with its session");
    holds("no daemon comes back", Duration::from_secs(2), || {
        !app.observer().answers() && app.daemons().is_empty() && !app.dirs.socket().exists()
    });
}

/// Shut down daemon with nothing but a shell at its prompt asks nothing.
#[test]
fn shut_down_with_idle_shells_asks_nothing() {
    let mut app = App::launch();
    wait_until("a session", STARTUP, || app.sessions().filter(|s| !s.is_empty()));
    app.key("ctrl+shift+p");
    app.x.type_text(app.main_window(), "Shut down daemon");
    app.key("Return");
    let status = app.wait_window_exit(SOON);
    assert!(status.success(), "the window exits with {status:?}");
    wait_until("the daemon gone", SOON, || app.daemons().is_empty().then_some(()));
    wait_until("the holders gone", SOON, || app.holders().is_empty().then_some(()));
}

fn identities(sessions: &[SessionInfo]) -> Vec<(SessionId, u32, String)> {
    sessions.iter().map(|s| (s.id, s.incarnation, s.name.clone())).collect()
}
