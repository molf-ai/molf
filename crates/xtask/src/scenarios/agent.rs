//! TS8/P35: real shims and hooks of local stand-in CLIs, through the GUI.
use super::{Scenario, PLAIN_SHELL};
use crate::scenario::Stage;
use molf_client::{Client, Event};
use molf_proto::{AgentState, Call, CallResult, Encoding, SessionInfo, WirePath};
use std::{fs, time::Duration};

pub const SCENARIO: Scenario = Scenario {
    name: "agent", source: "spec TS8/P19/P35/DM15", checks: "agent hooks, attention, manual home and close confirmations",
    spec: "projects.md P19/P35", plan: &["run Claude and Codex stand-ins through their real shims", "observe working, waiting and done with a fixed manual project", "ignore a late hook after the agent exits", "cancel and confirm closing a session with an agent", "keep sessions added while a group confirmation is open"],
    run: Some(run), needs_app: true,
};
const SOON: Duration = Duration::from_secs(10);
fn session(stage: &mut Stage) -> Option<SessionInfo> {
    stage.session_infos().into_iter().find(|session| session.ordinal == 1)
}
fn state(stage: &mut Stage, name: &str, expected: AgentState) -> bool {
    session(stage).and_then(|session| session.agent).is_some_and(|agent| agent.name == name && agent.state == expected)
}
fn command(stage: &mut Stage, name: &str) {
    stage.key("ctrl-shift-p"); stage.type_text(name); stage.key("enter");
}
fn run(stage: &mut Stage) {
    let root = stage.out().join("project");
    stage.expect("create fixture project", fs::create_dir_all(&root).is_ok());
    super::git_ui::git(stage, &root, &["init", "-q"]);
    let fake = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/fake-bin");
    stage.prepend_path(&fake);
    stage.set_env("FAKE_AGENT_PACE", "3");
    stage.write_config("daemon.json", PLAIN_SHELL);
    let app = stage.launch("agent-window", &["--cwd", root.to_str().unwrap()]);
    let window = stage.window_of(app, Duration::from_secs(30));
    stage.focus(&window);
    stage.wait_for_screen("shell ready", 1, "$", SOON);
    let Some(first) = session(stage) else { stage.expect("session exists", false); return; };
    // Explicit map commands stand for the person's choice. Agent hooks have
    // no access to this setup; project-dialog coverage belongs to the list scenario.
    let socket = stage.dirs().runtime.join("daemon.sock");
    let (framed, hello) = molf_client::connect(&socket, Encoding::MessagePack, "agent-fixture", &[]).unwrap();
    let client = Client::start(framed, hello, Box::new(|_: Event| {})).unwrap();
    let project = WirePath::new(root.clone());
    stage.expect("register manual project", matches!(client.call_blocking(Call::CreateProject { root: project.clone() }, SOON), CallResult::Ok));
    stage.expect("file session under manual project", matches!(client.call_blocking(Call::MoveSession { session: first.id, home: Some(project.clone()) }, SOON), CallResult::Ok));
    stage.key("ctrl-shift-t");
    stage.wait_until("second terminal is available for background attention", SOON, |stage| stage.session_infos().len() == 2);
    stage.settle(400);
    stage.key("alt-1");
    stage.type_line("echo first-terminal-input");
    stage.wait_for_screen("numbered tab activation receives input", 1, "first-terminal-input", SOON);
    for name in ["claude", "codex"] {
        stage.type_line(&format!("FAKE_AGENT_LATE=1 {name}; echo {name}-returned"));
        stage.wait_until("agent reports working", SOON, |stage| state(stage, name, AgentState::Working));
        stage.key("alt-2");
        command(stage, "workspace::FocusProjects");
        stage.wait_until("prompt names the session", SOON, |stage| session(stage).is_some_and(|session| session.name == "fix the tests"));
        stage.shot(&format!("{name}-working"));
        if name == "claude" {
            stage.wait_until("permission hook reports waiting", SOON, |stage| state(stage, name, AgentState::Waiting));
            stage.shot("claude-waiting");
        } else {
            stage.wait_for_screen("unhooked approval text is visible", 1, "Allow command?", SOON);
            let checked = state(stage, name, AgentState::Working);
            stage.expect("terminal text does not invent waiting", checked);
        }
        stage.wait_until("turn reports done", SOON, |stage| state(stage, name, AgentState::Done));
        let checked = session(stage).and_then(|session| session.agent).is_some_and(|agent| !agent.seen);
        stage.expect("unfocused completion is unseen", checked);
        stage.shot(&format!("{name}-done"));
        stage.key("alt-1");
        stage.wait_until("returning to terminal marks completion seen", SOON, |stage| session(stage).and_then(|session| session.agent).is_some_and(|agent| agent.seen));
        let returned = format!("{name}-returned");
        stage.wait_until("agent returns to its shell", SOON, |stage| {
            stage.screen(1).is_some_and(|screen| screen.lines().any(|line| line.trim() == returned))
        });
        stage.settle(3000);
        let checked = session(stage).is_some_and(|session| session.agent.is_none());
        stage.expect("late hook cannot resurrect the exited agent", checked);
        let checked = session(stage).is_some_and(|session| session.home.as_ref() == Some(&project) && session.cwd == project);
        stage.expect("agent leaves manual home unchanged", checked);
    }
    stage.type_line("FAKE_AGENT_CRASH=1 codex; echo crash-returned");
    stage.wait_until("agent reports working before crash", SOON, |stage| state(stage, "codex", AgentState::Working));
    stage.wait_until("shell survives agent SIGKILL", SOON, |stage| {
        stage.screen(1).is_some_and(|screen| screen.lines().any(|line| line.trim() == "crash-returned"))
    });
    stage.wait_until("crashed agent disappears without SessionEnd", SOON, |stage| session(stage).is_some_and(|session| session.agent.is_none()));
    stage.shot("after-agent-crash");
    stage.type_line("FAKE_AGENT_NO_HOOKS=1 codex; echo presence-returned");
    stage.wait_until("agent without hooks is honestly unknown", SOON, |stage| state(stage, "codex", AgentState::Unknown));
    stage.shot("presence-only");
    stage.wait_until("presence-only process returns", SOON, |stage| {
        stage.screen(1).is_some_and(|screen| screen.lines().any(|line| line.trim() == "presence-returned"))
    });
    stage.wait_until("presence disappears after process exit", SOON, |stage| session(stage).is_some_and(|session| session.agent.is_none()));
    stage.type_line("FAKE_AGENT_PACE=30 codex");
    stage.wait_until("agent is working before close confirmation", SOON, |stage| state(stage, "codex", AgentState::Working));
    if let Some(frame) = stage.geometry(&window) { stage.click((frame.x + 110, frame.y + 127), 1); }
    command(stage, "workspace::FocusProjects");
    stage.key("delete");
    stage.settle(400);
    stage.shot("close-agent-confirmation");
    let alive = stage.session_infos().len() == 2 && session(stage).is_some_and(|s| s.lifecycle.is_running() && s.incarnation == first.incarnation && s.agent.is_some());
    stage.expect("requesting close does not kill before confirmation", alive);
    stage.key("escape");
    stage.key("escape");
    stage.key("ctrl-c");
    stage.type_line("printf 'cancelled-%s\\n' close");
    stage.wait_for_screen("cancelled close preserves shell and restores input", 1, "cancelled-close", SOON);
    stage.wait_until("interrupting the agent leaves its shell alive", SOON, |stage| session(stage).is_some_and(|s| s.agent.is_none() && s.incarnation == first.incarnation));
    stage.type_line("FAKE_AGENT_PACE=30 codex");
    stage.wait_until("another agent is working before confirmed close", SOON, |stage| state(stage, "codex", AgentState::Working));
    if let Some(frame) = stage.geometry(&window) { stage.click((frame.x + 110, frame.y + 127), 1); }
    command(stage, "workspace::FocusProjects");
    stage.key("delete");
    stage.settle(400);
    stage.key("enter");
    stage.wait_until("confirmed close removes only the target session and tab", SOON, |stage| {
        let sessions = stage.session_infos();
        sessions.len() == 1 && sessions[0].ordinal == 2 && sessions[0].lifecycle.is_running()
            && super::ownership::consistent(stage, 1, &[2])
    });
    stage.type_line("printf 'surviving-%s\\n' shell");
    stage.wait_for_screen("remaining session receives input after confirmed close", 2, "surviving-shell", SOON);
    stage.shot("after-confirmed-close");
    stage.type_line("FAKE_AGENT_PACE=30 codex");
    stage.wait_until("surviving session runs an agent before group close", SOON, |stage| stage.session_infos().iter().any(|s| s.ordinal == 2 && s.agent.as_ref().is_some_and(|a| a.state == AgentState::Working)));
    if let Some(frame) = stage.geometry(&window) {
        stage.click((frame.x + 110, frame.y + 90), 3);
        stage.key("up");
        stage.key("up");
        stage.key("enter");
        stage.settle(400);
        stage.shot("close-project-confirmation");
        let spawned = stage.cli(&["spawn", "--cwd", root.to_str().unwrap(), "--project", root.to_str().unwrap()]);
        stage.expect("another client can add a session while confirmation is open", spawned.code == Some(0));
        stage.wait_until("new project session reaches the shared map", SOON, |stage| stage.session_infos().len() == 2);
        stage.key("enter");
        stage.wait_until("group confirmation closes only sessions present when it opened", SOON, |stage| {
            let sessions = stage.session_infos();
            sessions.len() == 1 && sessions[0].ordinal == 3 && sessions[0].lifecycle.is_running()
                && super::ownership::consistent(stage, 1, &[])
        });
        stage.shot("new-session-survives-group-close");
    }
    stage.key("ctrl-shift-q");
    stage.wait_exit(app, SOON);
}
