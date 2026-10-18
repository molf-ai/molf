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
//! through the shim (`molf-server/tests/live.rs` repeats them): `SessionStart`,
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
//!
//! **Where a conversation's name comes from.** Claude Code puts it into the
//! terminal title as `<glyph> <name>`: `✳` at rest, `◐`/`◑` in turn while it
//! works. The name is the person's `/rename` if there is one, else the one
//! Claude made up, else a placeholder, `Claude Code`. None of this is
//! documented; it was read out of the 2.1.281 bundle and seen in a molf
//! terminal. The hooks do not carry the made-up name — their
//! `session_title` is the person's alone — so the title is the one place it
//! reaches us without reading Claude's files (D106).

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::{
    Signal,
    adapter::{Injection, prompt, text, utf8},
    version::Version,
};

/// Where exec form arrived (see above).
pub(crate) const MINIMUM: Version = Version([2, 1, 139]);

pub(crate) fn settings_file(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join("claude-hooks.json")
}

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

pub(crate) fn prepare(runtime_dir: &Path, hook: &Path) -> std::io::Result<Injection> {
    let file = settings_file(runtime_dir);
    let text = serde_json::to_string_pretty(&settings(utf8(hook)?)).map_err(std::io::Error::other)?;
    molf_platform::install::write_if_changed(&file, text.as_bytes(), 0o644)?;
    Ok(Injection {
        words: vec!["--settings".into(), utf8(&file)?.to_string()],
        // A second `--settings` would fight with the user's over which one
        // Claude Code honours. Theirs is a decision, ours is a convenience.
        stand_aside: &["--settings"],
    })
}

pub(crate) fn translate(event: &str, payload: &Value) -> Vec<Signal> {
    match event {
        // Compaction restarts the "session" in the middle of a turn; the
        // agent did not go anywhere and is not idle. Its transcript is the
        // same file, said again.
        "SessionStart" if text(payload, "source") == "compact" => conversation(payload).into_iter().collect(),
        "SessionStart" => std::iter::once(Signal::Started).chain(conversation(payload)).collect(),
        "UserPromptSubmit" => prompt(payload).into_iter().chain([Signal::Working]).collect(),
        "PreToolUse" | "PostToolUse" | "PostToolUseFailure" | "ElicitationResult" => vec![Signal::Working],
        // Fires the moment a permission dialog is needed. Questions to the
        // user (`AskUserQuestion`) and plan approval go through the same
        // path — their permission check answers "ask" — so this one event
        // covers "waits for a human" in all its forms.
        "PermissionRequest" => {
            let tool = text(payload, "tool_name").to_string();
            let input = payload.get("tool_input").cloned().unwrap_or(Value::Null);
            vec![Signal::Waiting { what: tool.clone() }, Signal::Asked { tool, input }]
        }
        "Elicitation" => vec![Signal::Waiting { what: "elicitation".into() }],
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

/// The run's conversation, from the fields every hook payload carries:
/// `session_id` and `transcript_path` — absolute, inside whichever
/// `CLAUDE_CONFIG_DIR` the run uses (D291). Nothing without both.
fn conversation(payload: &Value) -> Option<Signal> {
    let (id, transcript) = (text(payload, "session_id"), text(payload, "transcript_path"));
    (!id.is_empty() && !transcript.is_empty())
        .then(|| Signal::Conversation { id: id.to_string(), transcript: PathBuf::from(transcript) })
}

/// The glyphs Claude Code leads its title with. A title without one is not
/// Claude's: the shell's title can arrive while the run is still current,
/// before its `SessionEnd` has been heard. The price is that a Claude Code
/// set to show its state elsewhere (the terminal-tab status setting drops the
/// glyph) names nothing, and the prompt's name stays.
const TITLE_GLYPHS: [char; 3] = ['✳', '◐', '◑'];

/// What Claude Code shows before the conversation has a name.
const PLACEHOLDER: &str = "Claude Code";

pub(crate) fn name_from_title(title: &str) -> Option<&str> {
    let name = title.strip_prefix(TITLE_GLYPHS)?.strip_prefix(' ')?.trim();
    (!name.is_empty() && name != PLACEHOLDER).then_some(name)
}

fn settings(hook: &str) -> Value {
    let hooks: serde_json::Map<String, Value> = EVENTS
        .iter()
        .map(|&(event, wants_payload)| {
            let mut args = vec!["claude", event];
            if !wants_payload {
                args.push("-");
            }
            let timeout = if event == "SessionEnd" { TIMEOUT_AT_EXIT } else { TIMEOUT };
            // No `matcher`: an absent one matches every tool and every reason.
            let entry =
                json!([{ "hooks": [{ "type": "command", "command": hook, "args": args, "timeout": timeout }] }]);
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
        let value = settings("/opt/my apps/it's \"molf\"/molf-hook");
        let stop = &value["hooks"]["Stop"][0]["hooks"][0];
        assert_eq!(stop["command"], "/opt/my apps/it's \"molf\"/molf-hook");
        assert_eq!(stop["args"], json!(["claude", "Stop", "-"]));
        // And it survives the file: what Claude Code parses is what was meant.
        let back: Value = serde_json::from_str(&serde_json::to_string_pretty(&value).unwrap()).unwrap();
        assert_eq!(back, value);
    }

    #[test]
    fn exit_is_not_slowed_down() {
        let value = settings("/x/molf-hook");
        assert_eq!(value["hooks"]["SessionEnd"][0]["hooks"][0]["timeout"], 2);
        assert_eq!(value["hooks"]["PreToolUse"][0]["hooks"][0]["timeout"], 5);
    }

    #[test]
    fn payloads_are_asked_for_only_where_they_are_read() {
        let value = settings("/x/molf-hook");
        for (event, wants_payload) in EVENTS {
            let args = value["hooks"][event][0]["hooks"][0]["args"].as_array().unwrap();
            assert_eq!(args.len(), if *wants_payload { 2 } else { 3 }, "{event}");
        }
    }

    #[test]
    fn states_that_have_no_event_are_not_invented() {
        for event in ["SubagentStop", "PreCompact", "TaskCompleted", "MessageDisplay", "", "stop"] {
            assert_eq!(translate(event, &Value::Null), vec![], "{event}");
        }
        for kind in ["auth_success", "agent_needs_input", "agent_completed", "host_use_exit"] {
            assert_eq!(translate("Notification", &json!({ "notification_type": kind })), vec![], "{kind}");
        }
        assert_eq!(translate("SessionStart", &json!({ "source": "compact" })), vec![]);
    }

    /// D291: the transcript is where the hook says, in any configuration
    /// directory; a compaction says the same file again and starts nothing.
    #[test]
    fn a_session_start_says_where_the_conversation_is() {
        let payload = json!({
            "session_id": "5c1f",
            "transcript_path": "/home/u/.claude-secondary/projects/-srv-app/5c1f.jsonl",
            "source": "startup",
        });
        let conversation = Signal::Conversation {
            id: "5c1f".into(),
            transcript: PathBuf::from("/home/u/.claude-secondary/projects/-srv-app/5c1f.jsonl"),
        };
        assert_eq!(translate("SessionStart", &payload), vec![Signal::Started, conversation.clone()]);
        let mut compact = payload.clone();
        compact["source"] = json!("compact");
        assert_eq!(translate("SessionStart", &compact), vec![conversation]);
        assert_eq!(translate("SessionStart", &json!({ "source": "startup" })), vec![Signal::Started]);
    }

    /// D292: the question comes with what it is about.
    #[test]
    fn a_permission_request_says_what_is_asked() {
        let payload = json!({ "tool_name": "Bash", "tool_input": { "command": "rm -rf target" } });
        assert_eq!(
            translate("PermissionRequest", &payload),
            vec![
                Signal::Waiting { what: "Bash".into() },
                Signal::Asked { tool: "Bash".into(), input: json!({ "command": "rm -rf target" }) }
            ]
        );
        assert_eq!(translate("SessionEnd", &json!({ "reason": "clear" })), vec![]);
    }

    #[test]
    fn a_name_is_what_follows_claudes_glyph() {
        assert_eq!(
            name_from_title("✳ Работа с molf через собственный демон"),
            Some("Работа с molf через собственный демон")
        );
        assert_eq!(name_from_title("◐ Shim loop fix"), Some("Shim loop fix"));
        assert_eq!(name_from_title("◑ Shim loop fix"), Some("Shim loop fix"));
    }

    #[test]
    fn a_placeholder_or_someone_elses_title_is_no_name() {
        for title in ["✳ Claude Code", "◐ Claude Code", "✳ ", "✳", "", "zsh: ~/src", "Claude Code", "✳Name", "nvim ✳ x"]
        {
            assert_eq!(name_from_title(title), None, "{title:?}");
        }
    }
}
