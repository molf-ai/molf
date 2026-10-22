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

/// D457: a turn stopped with Esc ends without a hook. Claude Code's empty
/// input line on the screen, through two looks of the process poll, ends
/// "working" — under a title glyph at rest, or under a spinning one (a
/// background agent) once the conversation's last word is the Esc. A dialog,
/// or a spinning glyph with nothing on record, keeps it.
#[cfg(unix)]
#[test]
fn an_esc_at_the_prompt_ends_working_and_a_dialog_or_a_running_turn_keeps_it() {
    use std::time::Duration;
    let poll = Duration::from_millis(100);
    let daemon = start_timed(molf_server::Timing { proc_poll: poll, ..Default::default() });
    let peer = connect(&daemon);
    let rule = "─".repeat(20);
    // Claude Code's input line between its two rules, the cursor in it.
    let prompt = format!("{rule}\\r\\n❯ \\r\\n{rule}\\033[A\\033[3G");
    let dialog = "Bash command\\r\\n❯ 1. Yes\\r\\n  2. No".to_string();
    let stop = r#"{"type":"user","timestamp":"2099-01-01T00:00:00Z","message":{"content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#;
    let working = r#"{"type":"assistant","timestamp":"2099-01-01T00:00:00Z","message":{"content":"…"}}"#;
    let title = |id| daemon.hub.sessions().into_iter().find(|s| s.id == id).unwrap().title;
    let state = |id| daemon.hub.sessions().into_iter().find(|s| s.id == id).unwrap().agent.map(|a| a.state);
    // Screen, last glyph, last record, and whether "working" ends.
    let cases = [
        (prompt.clone(), "✳", working, true),
        (dialog, "✳", working, false),
        (prompt.clone(), "◑", stop, true),
        (prompt, "◑", working, false),
    ];
    let mut ran = Vec::new();
    for (screen, glyph, record, ends) in cases {
        let dir = tempfile::tempdir().unwrap();
        let transcript = dir.path().join("conversation.jsonl");
        std::fs::write(&transcript, format!("{record}\n")).unwrap();
        let script = format!(
            "cd \"$1\"; until [ -e spin ]; do sleep 0.05; done; printf '\\033]0;◐ Fix\\007'; \
             until [ -e rest ]; do sleep 0.05; done; printf '\\033[2J\\033[H{screen}'; \
             printf '\\033]0;{glyph} Fix\\007'; sleep 60"
        );
        let session =
            peer.spawn_program(dir.path(), Some(common::sh()), &["-c", &script, "sh", &common::sh_path(dir.path())]);
        let conversation = Signal::Conversation { id: "c".into(), transcript: transcript.clone() };
        for signal in [Signal::Started, conversation, Signal::Prompt { text: "go".into() }] {
            daemon.hub.agent_event(HookEvent {
                session: session.id.0,
                incarnation: session.incarnation,
                agent: molf_agents::Agent::Claude,
                run: "rest".into(),
                signal,
            });
        }
        std::fs::write(dir.path().join("spin"), "").unwrap();
        assert!(until(|| title(session.id) == "◐ Fix"), "{:?}", title(session.id));
        std::fs::write(dir.path().join("rest"), "").unwrap();
        assert!(until(|| title(session.id) == format!("{glyph} Fix")), "{:?}", title(session.id));
        ran.push((session.id, ends, dir));
    }
    for (id, ends, _) in &ran {
        if *ends {
            assert!(until(|| state(*id) == Some(AgentState::Present)), "{:?}", state(*id));
        }
    }
    std::thread::sleep(poll * 10);
    for (case, (id, ends, _)) in ran.iter().enumerate() {
        let expected = if *ends { AgentState::Present } else { AgentState::Working };
        assert_eq!(state(*id), Some(expected), "case {case}");
    }
    peer.ok(Call::Shutdown);
}
