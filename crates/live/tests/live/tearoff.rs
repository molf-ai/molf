//! A tab carried out of the window by the mouse becomes a window of its own
//! at the release point, with the same process in it; carried back, it
//! rejoins the first window and the second one closes. What layer 2 cannot show: real X windows, a
//! real pointer grab, and the drop outside every window.

use live::{SOON, app::App, centre, named, nonce, procs, role, wait_until};
use molf_layout::Workspace;
use molf_proto::{Call, CallResult, SessionId};

#[test]
fn tearoff() {
    let app = App::launch();

    // A second tab with a running process and a name of its own, so its tab
    // can be told apart from the first.
    app.key("ctrl+shift+t");
    app.wait_layout("two tabs", |l| l.windows()[0].terminals() == 2);
    let torn = app.front_session();
    let name = format!("torn-{}", nonce());
    let renamed = app.observer().call(Call::Rename { session: torn, name: Some(name.clone()) });
    assert!(matches!(renamed, Some(CallResult::Ok)), "rename: {renamed:?}");
    app.command("sleep 600");
    let sleeper = wait_until("the sleep", SOON, || procs::started_in(app.root(), &["sleep", "600"]).first().copied());
    let incarnation = app.observer().session(torn).unwrap().incarnation;
    let tab = named(role::TAB, &name);
    app.wait_for(&tab, SOON);

    // Out of the window, onto empty desktop: the window's right edge is at
    // 1352 on a 1600-wide screen, see `env::SCREEN`.
    let release = (1450, 500);
    drag_until(&app, 1, &tab, release, "a second window", |l| l.windows().len() == 2);
    wait_until("two mapped X windows", SOON, || (app.x_windows().len() == 2).then_some(()));
    let second = app.x_window(2);
    let (x, y, _, _) = app.x.geometry(second).unwrap();
    // The window puts the tab's strip under the pointer: its corner is a
    // little above and to the left of the release.
    assert!(near((x, y), (release.0 - 60, release.1 - 15)), "window 2 at {x},{y}, released at {release:?}");
    let layout = app.layout().unwrap();
    assert_eq!(window_of(&layout, torn), Some(2));
    assert_eq!(app.observer().session(torn).unwrap().incarnation, incarnation, "the same process");
    assert!(procs::alive(sleeper));

    // Typing in the new window reaches the tab's process.
    let typed = format!("t-{}", nonce());
    app.x.key(second, "ctrl+c");
    app.x.command(second, &format!("echo {typed}"));
    assert_eq!(app.wait_output(&typed, SOON), torn);

    // Back onto the first window: one window again, the second X window gone,
    // every session shown exactly once.
    let target = app.locate(app.main_window(), &named(role::TERMINAL, "Terminal"));
    drag_until(&app, 2, &tab, centre(target), "one window", |l| l.windows().len() == 1);
    wait_until("the second X window destroyed", SOON, || (app.x_windows().len() == 1).then_some(()));
    let layout = app.layout().unwrap();
    assert_eq!(window_of(&layout, torn), Some(1));
    assert_each_once(&app, &layout);

    // The last tab of a window, dragged to empty desktop, goes where any tab
    // released there goes: a new window at the release point. The window it
    // leaves has no tab and closes, as a window without tabs does beside
    // other windows.
    drag_until(&app, 1, &tab, release, "the tab out again", |l| l.windows().len() == 2);
    // Mapped, not only written down: until then `x_window(2)` finds the first
    // window, titled as the only one.
    wait_until("two mapped X windows again", SOON, || (app.x_windows().len() == 2).then_some(()));
    let before = app.x_window(2);
    let elsewhere = (400, 930);
    drag_until(&app, 2, &tab, elsewhere, "the last tab in a window of its own", |l| {
        l.windows().len() == 2
            && l.windows()
                .iter()
                .any(|w| w.bounds.is_some_and(|b| near((b.x as i32, b.y as i32), (elsewhere.0 - 60, elsewhere.1 - 15))))
    });
    wait_until("the window it left destroyed", SOON, || {
        let windows = app.x_windows();
        (windows.len() == 2 && !windows.contains(&before)).then_some(())
    });
    assert_each_once(&app, &app.layout().unwrap());
    assert_eq!(app.observer().session(torn).unwrap().incarnation, incarnation, "still the same process");
}

/// Drags the tab `selector` of window `from` to `to` until the written
/// layout passes `done`. A drag that never began — the model unchanged,
/// the gesture lost to a pointer that was not yet where X said — is tried
/// again, at most twice more; a drag that began and ended elsewhere fails.
fn drag_until(app: &App, from: u32, selector: &str, to: (i32, i32), what: &str, done: impl Fn(&Workspace) -> bool) {
    for _ in 0..3 {
        let before = app.layout().unwrap();
        let start = centre(app.locate(app.x_window(from), selector));
        app.drag(start, to);
        if live::poll(SOON, || app.layout().filter(|l| done(l))).is_some() {
            return;
        }
        assert!(app.layout().unwrap() == before, "the drag began and did not end in {what}");
        // Said, so that a run that needed it is not mistaken for a clean one.
        eprintln!("tearoff: the drag for {what} did not begin; trying again");
    }
    panic!("the drag for {what} never began, three times");
}

fn window_of(layout: &Workspace, session: SessionId) -> Option<u32> {
    let id = molf_layout::SessionId::new(0, session.0);
    layout.windows().iter().find(|w| w.tabs().any(|t| t.session() == Some(id))).map(|w| w.number)
}

fn assert_each_once(app: &App, layout: &Workspace) {
    let shown: Vec<_> = layout.windows().iter().flat_map(|w| w.tabs()).filter_map(|t| t.session()).collect();
    let mut sessions: Vec<_> =
        app.sessions().unwrap().into_iter().map(|s| molf_layout::SessionId::new(0, s.id.0)).collect();
    let mut sorted = shown.clone();
    sorted.sort();
    sessions.sort();
    assert_eq!(sorted, sessions, "every session shown exactly once: {shown:?}");
}

fn near(a: (i32, i32), b: (i32, i32)) -> bool {
    (a.0 - b.0).abs() <= 8 && (a.1 - b.1).abs() <= 8
}
