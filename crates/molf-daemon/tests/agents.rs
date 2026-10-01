mod common;
use common::*;
use molf_agents::{HookEvent, Signal};
use molf_proto::{AgentState, Call};

#[test]
fn ended_and_superseded_agent_runs_cannot_reopen_through_late_hooks() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn(std::path::Path::new("/tmp"));
    let event = |run: &str, signal| {
        daemon.hub.agent_event(HookEvent {
            session: session.id.0,
            incarnation: session.incarnation,
            agent: molf_agents::Agent::Claude,
            run: run.into(),
            signal,
        })
    };
    let agent = || daemon.hub.sessions().into_iter().find(|s| s.id == session.id).unwrap().agent;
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
    assert_ne!(daemon.hub.sessions()[0].name, "late title");
    peer.ok(Call::Shutdown);
}

#[cfg(target_os = "linux")]
#[test]
fn silent_agent_exit_is_observed_without_terminal_output() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn(std::path::Path::new("/tmp"));
    let mut child = std::process::Command::new("sleep").arg("60").spawn().unwrap();
    let run = format!("{}-silent", child.id());
    daemon.hub.agent_event(HookEvent {
        session: session.id.0,
        incarnation: session.incarnation,
        agent: molf_agents::Agent::Codex,
        run: run.clone(),
        signal: Signal::Working,
    });
    // Let the shell's initial output and two cwd observations drain before
    // killing a process that has no connection to the PTY's output stream.
    std::thread::sleep(std::time::Duration::from_millis(4500));
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(until(|| daemon.hub.sessions()[0].agent.is_none()));
    daemon.hub.agent_event(HookEvent {
        session: session.id.0,
        incarnation: session.incarnation,
        agent: molf_agents::Agent::Codex,
        run,
        signal: Signal::Done,
    });
    assert!(daemon.hub.sessions()[0].agent.is_none());
    peer.ok(Call::Shutdown);
}

#[test]
fn after_a_reboot_the_conversation_that_ran_is_offered_to_resume_until_an_agent_starts() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
    let hook = |daemon: &Daemon, session: &molf_proto::SessionInfo, run: &str, signal: Signal| {
        daemon.hub.agent_event(HookEvent {
            session: session.id.0,
            incarnation: session.incarnation,
            agent: molf_agents::Agent::Claude,
            run: run.into(),
            signal,
        })
    };
    hook(&daemon, &session, "1-a", Signal::Started);
    hook(&daemon, &session, "1-a", Signal::Conversation { id: "4f1c".into() });
    peer.ok(Call::Shutdown);
    assert!(until(|| daemon.hub.has_left()));
    drop(peer);

    let next = start_in(daemon.into_temp());
    let back = next.hub.sessions().into_iter().find(|s| s.id == session.id).expect("restored");
    assert!(back.history_lost);
    assert_eq!(back.resume.as_deref(), Some("claude --resume 4f1c"));

    hook(&next, &back, "2-b", Signal::Started);
    assert!(until(|| next.hub.sessions().into_iter().find(|s| s.id == session.id).is_some_and(|s| s.resume.is_none())));
}
