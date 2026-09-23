//! An agent's turn as the person sees it (sessions.md, "Агенты"; S8–S11):
//! the first prompt names the session, the state follows the hooks, a
//! request made out of sight reaches the desktop as one notification, and
//! looking at the session marks it seen.
//!
//! The agent is the stand-in `claude` from `fixtures/fake-bin`, found on
//! `PATH` by the daemon's shim exactly as the real one is; its hooks travel
//! the real path — shim, `molf-hook`, the daemon's hook socket. The test
//! opens each beat of its turn with a gate file.

use std::path::Path;

use live::{
    SOON,
    app::{App, Options},
    holds, wait_until,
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
    let working = wait_until("the prompt to name the session, and the agent at work", SOON, || {
        with_agent(&app, session).filter(|s| s.name == "fix the tests" && state(s) == Some(AgentState::Working))
    });
    assert!(app.notifications().is_empty(), "nothing to tell yet: {:?}", app.notifications());

    // Out of sight: another tab in front. The agent then asks for something.
    app.key("ctrl+shift+t");
    wait_until("another tab in front", SOON, || (app.front_session() != session).then_some(()));
    open(&gates, 1);
    wait_until("the agent waiting", SOON, || with_agent(&app, session).filter(|s| state(s) == Some(AgentState::Waiting)));
    let notes = wait_until("a notification", SOON, || Some(app.notifications()).filter(|n| !n.is_empty()));
    assert_eq!(notes.len(), 1, "exactly one: {notes:?}");
    assert!(notes[0].summary.contains(&working.name), "it names the session: {notes:?}");

    // The turn ends out of sight: one more notification, and no more.
    open(&gates, 2);
    wait_until("the agent done", SOON, || with_agent(&app, session).filter(|s| state(s) == Some(AgentState::Done)));
    wait_until("the second notification", SOON, || (app.notifications().len() == 2).then_some(()));
    assert!(app.notifications()[1].summary.contains(&working.name), "{:?}", app.notifications());
    holds("no third notification", std::time::Duration::from_millis(500), || app.notifications().len() == 2);
    assert!(!with_agent(&app, session).unwrap().agent.unwrap().seen, "nobody has looked yet");

    // Looking at it in the focused window is what marks it seen.
    app.key("alt+1");
    wait_until("the session marked seen", SOON, || {
        with_agent(&app, session).filter(|s| s.agent.as_ref().is_some_and(|a| a.seen))
    });
    assert_eq!(app.notifications().len(), 2, "looking notifies nobody");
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
