mod common;
use common::*;
use molf_agents::{HookEvent, Signal};
use molf_proto::{AgentState, Call};

#[test]
fn ended_and_superseded_agent_runs_cannot_reopen_through_late_hooks() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn(&common::tmp());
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
    let session = peer.spawn(&common::tmp());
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

#[cfg(unix)]
#[test]
fn a_hidden_done_agent_reports_footer_changes_without_a_screen_subscriber() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(
        &common::tmp(),
        Some("/bin/sh"),
        &[
            "-c",
            r#"while read count; do printf '\033[2J\033[H❯\r\n────────\r\n%s shells · ↓ to manage' "$count"; done"#,
        ],
    );
    let event = |signal| {
        daemon.hub.agent_event(HookEvent {
            session: session.id.0,
            incarnation: session.incarnation,
            agent: molf_agents::Agent::Claude,
            run: "footer-test".into(),
            signal,
        })
    };
    let agent = || daemon.hub.sessions().into_iter().find(|s| s.id == session.id).unwrap().agent.unwrap();
    event(Signal::Done);
    peer.type_line(&session, "2");
    if !until(|| agent().background == 2) {
        let screen = peer.attach(session.id);
        panic!("footer was not counted: {:?}", text_of(&screen));
    }
    assert_eq!(agent().state, AgentState::Done);
    event(Signal::Idle);
    assert_eq!(agent().background, 2);
    peer.type_line(&session, "0");
    assert!(until(|| agent().background == 0));
    assert_eq!(agent().state, AgentState::Done);
    peer.ok(Call::Shutdown);
}
