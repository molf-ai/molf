//! Claude Code.
//!
//! **How hooks get in.** `claude --plugin-dir <dir>` loads one more plugin for
//! that run, and a plugin may carry hooks (`hooks/hooks.json`). Hooks of all
//! sources are merged, not replaced, so the user's own hooks (their settings,
//! the project's, other plugins') keep running next to ours; hooks matching
//! one event are started in parallel, so neither side can delay or reorder the
//! other. No file of the user's is touched. A plugin rather than `--settings`:
//! Claude Code honours one `--settings`, and a launcher of the person's own
//! may already pass one; `--plugin-dir` repeats.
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
    adapter::{Injection, prompt, text, utf8, waiting_for_tool},
    files::write_if_changed,
    version::Version,
};

/// Where exec form arrived (see above).
pub(crate) const MINIMUM: Version = Version([2, 1, 139]);

pub(crate) const RUN_MARKERS: &[&str] = &[
    "CLAUDECODE",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_PID",
    "CLAUDE_EFFORT",
];

/// What a run was started with. Beside a run marker they are that run's
/// choice, not the owner's: a daemon started from a run on one account must
/// not start every terminal on it (D177).
pub(crate) const RUN_CHOICES: &[&str] =
    &["CLAUDE_CONFIG_DIR", "CLAUDE_CODE_ENTRYPOINT", "CLAUDE_CODE_EXECPATH", "AI_AGENT"];

/// The plugin's folder: `.claude-plugin/plugin.json` names it, `hooks/hooks.json`
/// is what it brings.
pub(crate) fn plugin_dir(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join("claude-plugin")
}

pub(crate) fn hooks_file(runtime_dir: &Path) -> PathBuf {
    plugin_dir(runtime_dir).join("hooks").join("hooks.json")
}

pub(crate) fn status_dir(runtime_dir: &Path) -> PathBuf {
    plugin_dir(runtime_dir).join("status")
}

const STATUS_MODULE: &str = include_str!("claude_status.ts");

/// Where the hooks were before the plugin; a daemon of this version clears it.
const OLD_SETTINGS_FILE: &str = "claude-hooks.json";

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
    let dir = plugin_dir(runtime_dir);
    let manifest = dir.join(".claude-plugin").join("plugin.json");
    let hooks = hooks_file(runtime_dir);
    for parent in [&manifest, &hooks].into_iter().filter_map(|file| file.parent()) {
        std::fs::create_dir_all(parent)?;
    }
    write_if_changed(
        &manifest,
        serde_json::to_string_pretty(&plugin()).map_err(std::io::Error::other)?.as_bytes(),
        0o644,
    )?;
    let text = serde_json::to_string_pretty(&settings(utf8(hook)?)).map_err(std::io::Error::other)?;
    write_if_changed(&hooks, text.as_bytes(), 0o644)?;
    let status = status_dir(runtime_dir);
    for (path, content) in [
        (".claude-plugin/plugin.json", STATUS_MANIFEST),
        ("hooks/hooks.json", STATUS_HOOKS),
        ("hooks/status.ts", STATUS_MODULE),
    ] {
        let path = status.join(path);
        std::fs::create_dir_all(path.parent().expect("a plugin file is in a folder"))?;
        write_if_changed(&path, content.as_bytes(), 0o644)?;
    }
    crate::files::remove_if_present(&runtime_dir.join(OLD_SETTINGS_FILE))?;
    Ok(Injection {
        words: vec!["--plugin-dir".into(), utf8(&dir)?.to_string(), "--plugin-dir".into(), utf8(&status)?.to_string()],
        env: TERMINAL,
    })
}

/// Claude Code reports its progress with OSC 9;4 only to terminals it knows
/// draw it: Ghostty from 1.2 among them. The terminal here is Ghostty's own
/// engine, and the bar is drawn (D194); the run is told so, its shell is not.
const TERMINAL: &[(&str, &str)] = &[("TERM_PROGRAM", "ghostty"), ("TERM_PROGRAM_VERSION", "1.2.0")];

const STATUS_MANIFEST: &str = r#"{
  "name": "molf-status",
  "description": "Tells molf the moment a turn starts, runs a tool or ends, interrupted included. Added by molf's shim for this run only."
}
"#;

const STATUS_HOOKS: &str = "{ \"modules\": [\"./status.ts\"] }\n";

fn plugin() -> Value {
    json!({
        "name": "molf",
        "description": "Tells molf whether this agent is working, waiting for you or done. Added by molf's shim for this run only."
    })
}

pub(crate) fn translate(event: &str, payload: &Value) -> Vec<Signal> {
    match event {
        // Compaction restarts the "session" in the middle of a turn; the
        // agent did not go anywhere and is not idle.
        "SessionStart" if text(payload, "source") == "compact" => vec![],
        "SessionStart" => {
            let id = text(payload, "session_id");
            [Signal::Started]
                .into_iter()
                .chain((!id.is_empty()).then(|| Signal::Conversation { id: id.to_string() }))
                .collect()
        }
        "UserPromptSubmit" => prompt(payload).into_iter().chain([Signal::Working]).collect(),
        "turn.start" | "tool.call" => vec![Signal::Working],
        "turn.complete" if text(payload, "reason") == "aborted" => vec![Signal::Idle],
        "turn.complete" => vec![Signal::Done],
        "PreToolUse" | "PostToolUse" | "PostToolUseFailure" | "ElicitationResult" => vec![Signal::Working],
        // Fires the moment a permission dialog is needed. Questions to the
        // user (`AskUserQuestion`) and plan approval go through the same
        // path — their permission check answers "ask" — so this one event
        // covers "waits for a human" in all its forms.
        "PermissionRequest" => vec![waiting_for_tool(payload)],
        "Elicitation" => vec![Signal::Waiting { what: "elicitation".into(), ask: None }],
        "Notification" => match text(payload, "notification_type") {
            // The same dialog as `PermissionRequest`, announced a few
            // seconds later if nobody answered; harmless as a repeat, and
            // the only signal if a future dialog skips the hook above.
            kind @ ("permission_prompt" | "elicitation_dialog") => {
                vec![Signal::Waiting { what: kind.to_string(), ask: None }]
            }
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
    use crate::Ask;

    #[test]
    fn the_status_plugin_says_when_a_turn_runs_a_tool_and_how_it_ended() {
        assert_eq!(translate("turn.start", &json!({})), [Signal::Working]);
        assert_eq!(translate("tool.call", &json!({})), [Signal::Working]);
        assert_eq!(translate("turn.complete", &json!({ "reason": "answer" })), [Signal::Done]);
        assert_eq!(translate("turn.complete", &json!({ "reason": "error" })), [Signal::Done]);
        assert_eq!(translate("turn.complete", &json!({ "reason": "aborted" })), [Signal::Idle]);
    }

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
        for kind in ["auth_success", "agent_needs_input", "agent_completed", "computer_use_exit"] {
            assert_eq!(translate("Notification", &json!({ "notification_type": kind })), vec![], "{kind}");
        }
        assert_eq!(translate("SessionStart", &json!({ "source": "compact" })), vec![]);
        assert_eq!(translate("SessionEnd", &json!({ "reason": "clear" })), vec![]);
    }

    #[test]
    fn a_permission_names_the_file_or_the_command_and_nothing_else() {
        let asked = |tool: &str, input: Value| {
            translate("PermissionRequest", &json!({ "tool_name": tool, "tool_input": input }))
        };
        let waiting = |what: &str, ask| vec![Signal::Waiting { what: what.into(), ask }];
        assert_eq!(
            asked("Edit", json!({ "file_path": "/p/src/remote.rs" })),
            waiting("Edit", Some(Ask::Edit("/p/src/remote.rs".into())))
        );
        assert_eq!(
            asked("Write", json!({ "file_path": "/p/a.txt" })),
            waiting("Write", Some(Ask::Edit("/p/a.txt".into())))
        );
        assert_eq!(
            asked("NotebookEdit", json!({ "notebook_path": "/p/n.ipynb" })),
            waiting("NotebookEdit", Some(Ask::Edit("/p/n.ipynb".into())))
        );
        assert_eq!(
            asked("Bash", json!({ "command": "./deploy.sh" })),
            waiting("Bash", Some(Ask::Run("./deploy.sh".into())))
        );
        assert_eq!(asked("Read", json!({ "file_path": "/etc/hosts" })), waiting("Read", None));
        assert_eq!(asked("AskUserQuestion", json!({ "questions": [] })), waiting("AskUserQuestion", None));
        assert_eq!(asked("Bash", Value::Null), waiting("Bash", None));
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
