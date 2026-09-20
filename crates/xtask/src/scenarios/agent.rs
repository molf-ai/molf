//! TS8/P35: real shims and hooks of local stand-in CLIs, through the GUI.
use super::{Scenario, PLAIN_SHELL};
use crate::scenario::Stage;
use molf_client::{Client, Event};
use molf_proto::{AgentState, Call, CallResult, Encoding, SessionInfo, WirePath};
use std::{fs, time::Duration};

pub const SCENARIO: Scenario = Scenario {
    name: "agent", source: "spec TS8/P35/DM15", checks: "agent hooks, prompt name, attention and manual home",
    spec: "projects.md P35", plan: &["run Claude and Codex stand-ins through their real shims", "observe working, waiting and done with a fixed manual project", "ignore a late hook after the agent exits"],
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
    stage.key("ctrl-shift-q");
    stage.wait_exit(app, SOON);
}
