//! The chat view against the real Claude Code (D200): the plugin is loaded
//! by the shim, reports to the daemon, and the tab switches to a chat that
//! sends a message and answers a permission request with a button.
//!
//! Ignored: it runs the person's own `claude` and spends their quota. Run it
//! on purpose, outside any Claude Code session (its variables would make
//! this one a child session that keeps no transcript):
//!
//! ```sh
//! env -u CLAUDECODE -u CLAUDE_CODE_CHILD_SESSION -u CLAUDE_CODE_SESSION_ID \
//!   cargo xtask live chat -- --ignored
//! ```

use std::time::Duration;

use live::{
    app::{App, Options},
    centre, role, wait_until,
};
use molf_proto::{AgentState, SessionId, SessionInfo};

const TURN: Duration = Duration::from_secs(90);

fn agent(app: &App, session: SessionId) -> Option<SessionInfo> {
    app.sessions()?.into_iter().find(|s| s.id == session && s.agent.is_some())
}

#[test]
#[ignore = "runs the real claude and spends quota"]
fn chat() {
    let app = App::launch_with(Options::default());
    let session = app.front_session();
    let marker = app.root().join("chat-allowed");
    app.command("claude --model haiku --permission-mode default");
    wait_until("the plugin to report: the session can be a chat", TURN, || {
        agent(&app, session).filter(|s| s.agent.as_ref().is_some_and(|a| a.chat))
    });

    app.key("ctrl+shift+j");
    wait_until("the chat on view", TURN, || (!app.all(&live::named(role::BUTTON, "Chat")).is_empty()).then_some(()));
    let win = app.main_window();
    app.x.type_text(win, &format!("Use the Bash tool to run exactly: touch {}", marker.display()));
    app.key("Return");

    wait_until("the permission request in the chat", TURN, || {
        agent(&app, session).filter(|s| s.agent.as_ref().is_some_and(|a| a.state == AgentState::Waiting))
    });
    let allow = live::named(role::BUTTON, "Allow");
    app.wait_for(&allow, TURN);
    // Kept where the person asks: the root goes with a passing test.
    let shots = std::env::var_os("MOLF_LIVE_SHOTS").map(std::path::PathBuf::from).unwrap_or(app.root().into());
    app.x.screenshot(&shots.join("chat-ask.png"));
    let (x, y) = centre(app.locate(1, &allow));
    app.x.move_to(x, y);
    app.x.click(1, 1);

    wait_until("the command run after Allow", TURN, || marker.exists().then_some(()));
    wait_until("the turn over", TURN, || {
        agent(&app, session).filter(|s| s.agent.as_ref().is_some_and(|a| a.state == AgentState::Done))
    });
    std::thread::sleep(Duration::from_secs(1));
    app.x.screenshot(&shots.join("chat-done.png"));
}
