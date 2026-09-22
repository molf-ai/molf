//! Claude Code.
//!
//! **How hooks get in.** `claude --settings <file>` loads one more settings
//! source for that run. Hooks of all sources are merged, not replaced, so the
//! user's own hooks (`~/.claude/settings.json`, the project's) keep running
//! next to ours; hooks matching one event are started in parallel, so neither
//! side can delay or reorder the other. No file of the user's is touched.
//!
//! **How the hook is spelled.** In exec form — `command` plus an `args` array —
//! which Claude Code spawns directly, without a shell. A path with spaces or
//! quotes is then just a JSON string, and an event costs one process instead of
//! `$SHELL -c` plus one. Exec form exists since 2.1.139, which is what sets the
//! minimum; every event named below is older than that.
//!
//! **What was checked.** The hook schema and the payload builders were read
//! out of the 2.1.278 bundle, and two real `claude -p` runs were made with it
//! through the shim (`molf-hook/tests/live.rs` repeats them): `SessionStart`,
//! `UserPromptSubmit`, `PreToolUse`, `PermissionRequest`, `Stop` and
//! `SessionEnd` fired, in that order, next to the user's own hooks for the same
//! events. The other events below are subscribed to on the strength of the
//! bundle and the documentation; nobody has watched them fire yet, because
//! that takes an interactive session.
//!
//! **What Claude Code cannot tell us.** A turn the user interrupts with Esc
//! ends without `Stop` — there is no event for it, so the state stays
//! "working" until something else happens (`idle_prompt`, a minute later, is
//! the first thing that does). And between approving a permission request and
//! the tool finishing there is no event either.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::{
    Signal,
    adapter::{Adapter, Launch, prompt, text},
    files::write_if_changed,
    version::Version,
};

pub(crate) struct Claude;

const SETTINGS_FILE: &str = "claude-hooks.json";

/// Seconds Claude Code waits for a hook before giving up on it. `molf-hook`
/// limits itself to about one; this is the net under it.
const TIMEOUT: u64 = 5;

/// `SessionEnd` hooks share the time Claude Code allows itself for exiting, and
/// a hook's own `timeout` *raises* that allowance. Ours must not make quitting
/// slower than it is.
const TIMEOUT_AT_EXIT: u64 = 2;

/// Event, and whether its payload is wanted. Where it is not, `molf-hook`
/// throws the payload away unread by us: tool calls carry commands and file
/// contents, and nothing here has a use for them.
const EVENTS: &[(&str, bool)] = &[
    ("SessionStart", true),
    ("UserPromptSubmit", true),
    ("PreToolUse", false),
    ("PostToolUse", false),
    ("PostToolUseFailure", false),
    ("PermissionRequest", true),
    ("Notification", true),
    ("Elicitation", false),
    ("ElicitationResult", false),
    ("Stop", false),
    ("StopFailure", false),
    ("SessionEnd", true),
];

impl Adapter for Claude {
    fn name(&self) -> &'static str {
        "claude"
    }

    fn minimum(&self) -> Version {
        Version([2, 1, 139])
    }

    fn prepare(&self, runtime_dir: &Path, hook: &Path) -> std::io::Result<Launch> {
        let file = runtime_dir.join(SETTINGS_FILE);
        let text = serde_json::to_string_pretty(&settings(hook)).map_err(std::io::Error::other)?;
        write_if_changed(&file, text.as_bytes(), 0o644)?;
        Ok(Launch {
            inject: vec!["--settings".into(), file.to_string_lossy().into_owned()],
            needs_file: Some(file),
            // A second `--settings` would fight with the user's over which one
            // Claude Code honours. Theirs is a decision, ours is a convenience.
            stand_aside: &["--settings"],
        })
    }

    fn translate(&self, event: &str, payload: &Value) -> Vec<Signal> {
        match event {
            // Compaction restarts the "session" in the middle of a turn; the
            // agent did not go anywhere and is not idle.
            "SessionStart" if text(payload, "source") == "compact" => vec![],
            "SessionStart" => vec![Signal::Started],
            "UserPromptSubmit" => prompt(payload).into_iter().chain([Signal::Working]).collect(),
            "PreToolUse" | "PostToolUse" | "PostToolUseFailure" | "ElicitationResult" => vec![Signal::Working],
            // Fires the moment a permission dialog is needed. Questions to the
            // user (`AskUserQuestion`) and plan approval go through the same
            // path — their permission check answers "ask" — so this one event
            // covers "waits for a human" in all its forms.
            "PermissionRequest" => vec![Signal::Waiting {
                what: text(payload, "tool_name").to_string(),
            }],
            "Elicitation" => vec![Signal::Waiting {
                what: "elicitation".into(),
            }],
            "Notification" => match text(payload, "notification_type") {
                // The same dialog as `PermissionRequest`, announced a few
                // seconds later if nobody answered; harmless as a repeat, and
                // the only signal if a future dialog skips the hook above.
                kind @ ("permission_prompt" | "elicitation_dialog") => vec![Signal::Waiting { what: kind.to_string() }],
                "idle_prompt" => vec![Signal::Idle],
                // Login results, background agents of `claude agents`, quota
                // notices: true, but not about this agent's turn.
                _ => vec![],
            },
            // `StopFailure` is a turn that ended on an API error. For the
            // person it is the same news: the agent stopped, go and look.
            "Stop" | "StopFailure" => vec![Signal::Done],
            // `/clear` and `/resume` end the conversation, not the program; the
            // `SessionStart` that follows says what is true.
            "SessionEnd" if matches!(text(payload, "reason"), "clear" | "resume") => vec![],
            "SessionEnd" => vec![Signal::Ended],
            _ => vec![],
        }
    }

    fn files(&self, runtime_dir: &Path) -> Vec<PathBuf> {
        vec![runtime_dir.join(SETTINGS_FILE)]
    }
}

fn settings(hook: &Path) -> Value {
    let hooks: serde_json::Map<String, Value> = EVENTS
        .iter()
        .map(|&(event, wants_payload)| {
            let mut args = vec!["claude", event];
            if !wants_payload {
                args.push("-");
            }
            let timeout = if event == "SessionEnd" { TIMEOUT_AT_EXIT } else { TIMEOUT };
            // No `matcher`: an absent one matches every tool and every reason.
            let entry = json!([{ "hooks": [{ "type": "command", "command": hook.to_string_lossy(), "args": args, "timeout": timeout }] }]);
            (event.to_string(), entry)
        })
        .collect();
    json!({ "hooks": hooks })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_with_spaces_and_quotes_needs_no_quoting_in_exec_form() {
        let hook = Path::new("/opt/my apps/it's \"molf\"/molf-hook");
        let value = settings(hook);
        let stop = &value["hooks"]["Stop"][0]["hooks"][0];
        assert_eq!(stop["command"], "/opt/my apps/it's \"molf\"/molf-hook");
        assert_eq!(stop["args"], json!(["claude", "Stop", "-"]));
        // And it survives the file: what Claude Code parses is what was meant.
        let back: Value = serde_json::from_str(&serde_json::to_string_pretty(&value).unwrap()).unwrap();
        assert_eq!(back, value);
    }

    #[test]
    fn exit_is_not_slowed_down() {
        let value = settings(Path::new("/x/molf-hook"));
        assert_eq!(value["hooks"]["SessionEnd"][0]["hooks"][0]["timeout"], 2);
        assert_eq!(value["hooks"]["PreToolUse"][0]["hooks"][0]["timeout"], 5);
    }

    #[test]
    fn payloads_are_asked_for_only_where_they_are_read() {
        let value = settings(Path::new("/x/molf-hook"));
        for (event, wants_payload) in EVENTS {
            let args = value["hooks"][event][0]["hooks"][0]["args"].as_array().unwrap();
            assert_eq!(args.len(), if *wants_payload { 2 } else { 3 }, "{event}");
        }
    }

    #[test]
    fn states_that_have_no_event_are_not_invented() {
        let claude = Claude;
        for event in [
            "SubagentStop",
            "PreCompact",
            "TaskCompleted",
            "MessageDisplay",
            "",
            "stop",
        ] {
            assert_eq!(claude.translate(event, &Value::Null), vec![], "{event}");
        }
        for kind in [
            "auth_success",
            "agent_needs_input",
            "agent_completed",
            "computer_use_exit",
        ] {
            assert_eq!(
                claude.translate("Notification", &json!({ "notification_type": kind })),
                vec![],
                "{kind}"
            );
        }
        assert_eq!(
            claude.translate("SessionStart", &json!({ "source": "compact" })),
            vec![]
        );
        assert_eq!(claude.translate("SessionEnd", &json!({ "reason": "clear" })), vec![]);
    }
}
