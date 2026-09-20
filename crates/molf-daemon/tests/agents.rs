mod common;
use common::*;
use molf_agents::{HookEvent, Signal};
use molf_proto::{AgentState, Call};

#[test]
fn ended_and_superseded_agent_runs_cannot_reopen_through_late_hooks() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn(std::path::Path::new("/tmp"));
    let event = |run: &str, signal| daemon.hub.agent_event(HookEvent {
        session: session.id.0, incarnation: session.incarnation,
        agent: "claude".into(), run: run.into(), signal,
    });
    let agent = || daemon.hub.snapshot().0.into_iter().find(|s| s.id == session.id).unwrap().agent;
    event("first", Signal::Started);
    event("first", Signal::Ended);
    for signal in [Signal::Done, Signal::Started, Signal::Working, Signal::Prompt { text: "late title".into() }] {
        event("first", signal);
        assert!(agent().is_none());
    }
    // A partial hook installation may first report a prompt, without Start.
    event("second", Signal::Prompt { text: "new prompt".into() });
    assert_eq!(agent().unwrap().state, AgentState::Working);
    event("third", Signal::Started);
    event("second", Signal::Started);
    event("second", Signal::Ended);
    assert_eq!(agent().unwrap().state, AgentState::Present);
    event("third", Signal::Ended);
    event("second", Signal::Done);
    assert!(agent().is_none());
    assert_ne!(daemon.hub.snapshot().0[0].name, "late title");
    peer.ok(Call::Shutdown);
}
