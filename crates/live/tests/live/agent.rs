//! An agent's turn as the person sees it (spec sessions.md, S8–S11): the
//! state follows what the agent reports, a request made out of sight reaches
//! the desktop as one notification, looking at the session marks it seen,
//! and the name the agent gives the conversation in the terminal title names
//! the session.
//!
//! The agent is the stand-in `claude` from `fixtures/fake-bin`: it asks the
//! terminal for OSC 7501 the way the real one does and reports through it
//! (D297). The test opens each beat of its turn with a gate file.

use std::{path::Path, time::Duration};

use live::{
    SOON,
    app::{App, Options},
    centre, holds, poll, role, wait_until,
};
use molf_proto::{AgentState, SessionId, SessionInfo};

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
    let working = wait_until("the agent at work", SOON, || {
        with_agent(&app, session).filter(|s| state(s) == Some(AgentState::Working))
    });
    assert!(app.notifications().is_empty(), "nothing to tell yet: {:?}", app.notifications());

    // Stopping a session with a living agent asks first, and "no" leaves it
    // be (S2). The question's buttons are named as they read.
    // With the mouse, as a hand does it: the cross shows only while the
    // pointer is over the row, and the first click may land before the frame
    // that shows it — so the click is repeated until the question is up.
    let stop = format!("{} {}", live::named(role::LIST_ITEM, &working.name), live::named(role::BUTTON, "Stop"));
    let (x, y) = centre(app.locate(1, &stop));
    let cancel = live::named(role::BUTTON, "Cancel");
    wait_until("the question after a click on the row's Stop", SOON, || {
        app.x.move_to(x, y);
        app.x.click(1, 1);
        poll(Duration::from_millis(500), || (!app.all(&cancel).is_empty()).then_some(()))
    });
    let stops = app.all(&live::named(role::BUTTON, "Stop"));
    assert_eq!(stops.len(), 2, "the row's Stop and the question's. The tree:\n{}", app.dump());
    let (x, y) = centre(app.locate(1, &cancel));
    app.x.move_to(x, y);
    app.x.click(1, 1);
    wait_until("the question gone", SOON, || app.all(&cancel).is_empty().then_some(()));
    holds("the session kept", Duration::from_millis(300), || with_agent(&app, session).is_some());

    // Out of sight: another tab in front. The agent then asks for something.
    app.key("ctrl+shift+t");
    wait_until("another tab in front", SOON, || (app.front_session() != session).then_some(()));
    open(&gates, 1);
    wait_until("the agent waiting", SOON, || {
        with_agent(&app, session).filter(|s| state(s) == Some(AgentState::Waiting))
    });
    let notes = wait_until("a notification", SOON, || Some(app.notifications()).filter(|n| !n.is_empty()));
    assert_eq!(notes.len(), 1, "exactly one: {notes:?}");
    let note = &notes[0];
    assert_eq!(note.summary, working.name, "the session's name is the title: {note:?}");
    // What it needs, then its own question (D299).
    assert_eq!(note.body, "Needs your permission\nAllow Bash(cargo test)?", "{note:?}");
    assert_eq!((note.app_icon.as_str(), note.desktop_entry.as_deref()), ("molf", Some("molf")), "{note:?}");

    // The turn ends out of sight: one more notification, and no more.
    open(&gates, 2);
    wait_until("the agent done", SOON, || with_agent(&app, session).filter(|s| state(s) == Some(AgentState::Done)));
    wait_until("the second notification", SOON, || (app.notifications().len() == 2).then_some(()));
    let notes = app.notifications();
    assert_eq!(notes[1].summary, working.name, "{notes:?}");
    assert_eq!(notes[1].body.lines().next(), Some("Finished its turn"), "{notes:?}");
    // One note per session on screen: the request went when the agent went
    // back to work, or the newer note took its place.
    assert!(notes[0].closed || notes[1].replaces_id == notes[0].id, "two notes for one session: {notes:?}");
    holds("no third notification", std::time::Duration::from_millis(500), || app.notifications().len() == 2);
    assert!(!with_agent(&app, session).unwrap().agent.unwrap().seen, "nobody has looked yet");

    // Looking at it in the focused window is what marks it seen.
    app.key("alt+1");
    wait_until("the session marked seen", SOON, || {
        with_agent(&app, session).filter(|s| s.agent.as_ref().is_some_and(|a| a.seen))
    });
    assert_eq!(app.notifications().len(), 2, "looking notifies nobody");
    wait_until("the note taken back once seen", SOON, || app.notifications()[1].closed.then_some(()));

    // Claude Code names the conversation in the terminal title; before, its
    // placeholder there named nothing (D106).
    assert_ne!(working.name, "Claude Code", "the placeholder is no name");
    open(&gates, 3);
    let named = live::named(role::LIST_ITEM, "Flaky tests in session.rs");
    wait_until("the agent's name for the conversation in the list", SOON, || {
        (!app.all(&named).is_empty()).then_some(())
    });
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
