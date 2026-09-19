//! What the agent's hooks mean, reduced to what a sidebar shows.
//!
//! The mechanism moved to the daemon (`molf_daemon::agent`): a shim in the
//! pty's `PATH` and a socket belong to the machine running the shell, and a
//! window on a laptop cannot put either onto a server. What is left here is
//! the part that is about the interface — turning a stream of hook events
//! into three states — and it is unchanged from `research/assembly`.

use serde_json::Value;

/// What the hooks say, reduced to what a sidebar shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentState {
    /// A prompt was submitted or a tool is running.
    Working,
    /// The agent asked something — a permission, a question — and waits.
    Waiting(String),
    /// The turn ended; the agent waits for the next prompt.
    Done,
}

/// The reducer, the way paneflow and orca both spell it: prompts and tools
/// mean working, a permission or a question means waiting, Stop means the
/// turn is over.
pub fn reduce(current: Option<AgentState>, event: &str, payload: &Value) -> Option<AgentState> {
    match event {
        "SessionStart" => Some(current.unwrap_or(AgentState::Done)),
        "UserPromptSubmit" | "PreToolUse" | "PostToolUse" => Some(AgentState::Working),
        "PermissionRequest" => Some(AgentState::Waiting(
            payload.get("tool_name").and_then(Value::as_str).unwrap_or("permission").to_string(),
        )),
        "Notification" => {
            let kind = payload.get("notification_type").and_then(Value::as_str).unwrap_or("");
            if matches!(kind, "permission_prompt" | "elicitation_dialog" | "idle_prompt") {
                let message = payload.get("message").and_then(Value::as_str).unwrap_or(kind);
                Some(AgentState::Waiting(message.to_string()))
            } else {
                current
            }
        }
        "Stop" => Some(AgentState::Done),
        "SessionEnd" => None,
        _ => current,
    }
}
