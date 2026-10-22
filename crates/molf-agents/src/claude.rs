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
//! ends without `Stop` — there is no event for it, and `idle_prompt` does not
//! come either. Its title says most of it (D457): the glyph in front of the
//! name spins, `◐`/`◑`, exactly while the REPL is busy — a turn runs, or a
//! background agent, teammate or workflow of it does — and is `✳` otherwise:
//! at the prompt, or with a dialog up (`j7`, `ERe` and `HB` of the 2.1.308
//! bundle). Under a multiplexer it is `✳` throughout, so it only counts in a
//! run whose title has spun. Esc leaves background agents running, and with
//! them the spinning; then the conversation's last record says it, `[Request
//! interrupted by user]`. And between approving a permission request and the
//! tool finishing there is no event either.
//!
//! **A compaction the person asked for** (`/compact`, D448) is no turn: no
//! `UserPromptSubmit`, no `Stop`, and it may take a minute and more, with
//! what is typed meanwhile queued behind it. `PreCompact` and `PostCompact`
//! with `trigger: "manual"` say it is running and over (both in 2.1.77 and
//! 2.1.303); an automatic one runs inside a turn, or ahead of one in the
//! background, and says nothing of the agent. One that fails or is stopped
//! with Esc has no `PostCompact`, and ends as a stopped turn does (D457).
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
    // For their `trigger`: only the person's own compaction is a state.
    ("PreCompact", true),
    ("PostCompact", true),
    // For the turn's effort (D362): 2.1.302 puts `effort` into the hooks
    // of a turn — tool calls and its end — and not into `SessionStart` or
    // `UserPromptSubmit`; the end of a turn is the one of those that always
    // comes and carries no tool's input.
    ("Stop", true),
    ("StopFailure", true),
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
    let mut signals = signals(event, payload);
    // Whichever hook carries it (see `EVENTS`), after what the hook says of
    // the state: it is no state. A run that ends has no turn to run at.
    if event != "SessionEnd" {
        signals.extend(effort(payload));
    }
    signals
}

/// The turn's effort, as a hook carries it: `{"effort": {"level": "high"}}`
/// (2.1.302; "the same shape as the status line's"). Only a word of a few
/// lowercase letters is taken: it is shown, and a payload is no place to
/// take text to show from.
fn effort(payload: &Value) -> Option<Signal> {
    let level = payload.get("effort")?.get("level")?.as_str()?;
    let word = (1..=16).contains(&level.len()) && level.bytes().all(|b| b.is_ascii_lowercase());
    word.then(|| Signal::Effort { level: level.to_string() })
}

fn signals(event: &str, payload: &Value) -> Vec<Signal> {
    match event {
        // Compaction restarts the "session" in the middle of a turn; the
        // agent did not go anywhere and is not idle.
        "SessionStart" if text(payload, "source") == "compact" => vec![],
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
        // The person's compaction: busy with no turn, and at the prompt
        // again after (see the module's comment).
        "PreCompact" if text(payload, "trigger") == "manual" => vec![Signal::Working],
        "PostCompact" if text(payload, "trigger") == "manual" => vec![Signal::Idle],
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

/// The conversation a `SessionStart` names: its id and its file, both or
/// nothing. The id goes into a command line typed at a shell when the
/// session moves to another account (D295), so only what a UUID is made of
/// is taken: anything else is a payload nobody should type.
fn conversation(payload: &Value) -> Option<Signal> {
    let id = text(payload, "session_id");
    let transcript = text(payload, "transcript_path");
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    if id.is_empty() || id.len() > 128 || !id.chars().all(plain) || transcript.is_empty() {
        return None;
    }
    Some(Signal::Conversation { id: id.to_string(), transcript: PathBuf::from(transcript) })
}

/// Why a run cannot be started again on another account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unresumable {
    /// `-p`: it answers once and ends; there is no conversation to go back
    /// to at a prompt.
    NotInteractive,
}

/// How many words follow a flag. `Many` is commander's variadic option,
/// which takes every word up to the next flag — so a prompt after it was
/// never a prompt, and is carried as the flag's.
#[derive(Clone, Copy)]
enum Arity {
    None,
    One,
    Many,
}

/// The flags of the person's own that a resumed run keeps: the model, the
/// permissions, the tools, the prompts and directories it was given. Read
/// out of `claude --help` of 2.1.281. Everything else is left behind — the
/// prompt it was started with (it would be sent again), `--resume`,
/// `--continue`, `--session-id`, `--fork-session`, and whatever this list
/// does not know, which is safer dropped than misread.
const CARRIED: &[(&str, Arity)] = &[
    ("--model", Arity::One),
    ("--permission-mode", Arity::One),
    ("--dangerously-skip-permissions", Arity::None),
    ("--allow-dangerously-skip-permissions", Arity::None),
    ("--allowedTools", Arity::Many),
    ("--allowed-tools", Arity::Many),
    ("--disallowedTools", Arity::Many),
    ("--disallowed-tools", Arity::Many),
    ("--tools", Arity::Many),
    ("--add-dir", Arity::Many),
    ("--mcp-config", Arity::Many),
    ("--strict-mcp-config", Arity::None),
    ("--append-system-prompt", Arity::One),
    ("--system-prompt", Arity::One),
    ("--agent", Arity::One),
    ("--agents", Arity::One),
    ("--setting-sources", Arity::One),
    ("--plugin-dir", Arity::One),
    ("--betas", Arity::Many),
    ("--ide", Arity::None),
    ("--chrome", Arity::None),
    ("--no-chrome", Arity::None),
    ("--verbose", Arity::None),
];

/// The arguments that start the conversation `id` again, with the person's
/// flags from `argv` — the command line of the run, as the system has it —
/// carried over. What the person typed is what follows the hooks' words
/// (`--settings <settings>`), which the shim puts first; without them in
/// `argv` nothing is carried, rather than a guess at where the person's
/// words begin.
pub(crate) fn resume_args(argv: &[String], settings: &Path, id: &str) -> Result<Vec<String>, Unresumable> {
    let ours = argv.windows(2).position(|pair| pair[0] == "--settings" && Path::new(&pair[1]) == settings);
    let print = |word: &String| word == "-p" || word == "--print";
    let theirs = match ours {
        Some(at) => &argv[at + 2..],
        None if argv.iter().any(print) => return Err(Unresumable::NotInteractive),
        None => &[][..],
    };
    let mut carried = vec!["--resume".to_string(), id.to_string()];
    // The shim's own MCP word (D404) comes back with the next launch; carried
    // too, the server would be there twice.
    let server = settings.parent().map(|runtime| format!("--mcp-config={}", crate::mcp::mcp_file(runtime).display()));
    let mut words = theirs.iter().peekable();
    while let Some(word) = words.next() {
        if word == "--" {
            break;
        }
        if Some(word) == server.as_ref() {
            continue;
        }
        if print(word) {
            return Err(Unresumable::NotInteractive);
        }
        let (flag, inline) = match word.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value)),
            _ => (word.as_str(), None),
        };
        let Some(&(_, arity)) = CARRIED.iter().find(|(name, _)| *name == flag) else { continue };
        carried.push(word.clone());
        match (arity, inline) {
            (Arity::None, _) | (_, Some(_)) => {}
            (Arity::One, None) => carried.extend(words.next().cloned()),
            (Arity::Many, None) => {
                while let Some(value) = words.next_if(|value| !value.starts_with('-')) {
                    carried.push(value.clone());
                }
            }
        }
    }
    Ok(carried)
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

/// The glyph in front of the name: spinning while a turn runs, at rest
/// otherwise (see the module's comment). Whatever the name, placeholder
/// included.
pub(crate) fn busy_from_title(title: &str) -> Option<bool> {
    let mut chars = title.chars();
    let glyph = chars.next()?;
    if chars.next() != Some(' ') {
        return None;
    }
    match glyph {
        '◐' | '◑' => Some(true),
        '✳' => Some(false),
        _ => None,
    }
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
        let tool = &value["hooks"]["PreToolUse"][0]["hooks"][0];
        assert_eq!(tool["command"], "/opt/my apps/it's \"molf\"/molf-hook");
        assert_eq!(tool["args"], json!(["claude", "PreToolUse", "-"]));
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
        for event in ["SubagentStop", "PreCompact", "PostCompact", "TaskCompleted", "MessageDisplay", "", "stop"] {
            assert_eq!(translate(event, &Value::Null), vec![], "{event}");
        }
        for kind in ["auth_success", "agent_needs_input", "agent_completed", "host_use_exit"] {
            assert_eq!(translate("Notification", &json!({ "notification_type": kind })), vec![], "{kind}");
        }
        assert_eq!(translate("SessionStart", &json!({ "source": "compact" })), vec![]);
    }

    /// D448: the person's `/compact` runs with no turn's hooks; its own two
    /// say it is busy and done. An automatic one is inside a turn or ahead
    /// of one in the background, and says nothing.
    #[test]
    fn a_compaction_asked_for_is_work_and_its_end_the_prompt() {
        let manual = json!({ "trigger": "manual", "custom_instructions": null });
        assert_eq!(translate("PreCompact", &manual), vec![Signal::Working]);
        let done = json!({ "trigger": "manual", "compact_summary": "what was said" });
        assert_eq!(translate("PostCompact", &done), vec![Signal::Idle]);
        for event in ["PreCompact", "PostCompact"] {
            assert_eq!(translate(event, &json!({ "trigger": "auto" })), vec![], "{event}");
        }
        let value = settings("/x/molf-hook");
        for event in ["PreCompact", "PostCompact"] {
            assert_eq!(value["hooks"][event][0]["hooks"][0]["args"], json!(["claude", event]), "with its payload");
        }
    }

    /// D292: the transcript is where the hook says, in any configuration
    /// directory; a compaction keeps the file and starts nothing.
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
        assert_eq!(translate("SessionStart", &compact), vec![]);
        assert_eq!(translate("SessionStart", &json!({ "source": "startup" })), vec![Signal::Started]);
    }

    /// D293: the question comes with what it is about.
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

    /// D362: a turn's hooks carry its effort, in 2.1.302's shape; it comes
    /// after what the hook says of the state, and only as a plain word.
    #[test]
    fn a_turns_hook_says_its_effort() {
        let stop = json!({
            "session_id": "5c1f",
            "hook_event_name": "Stop",
            "stop_hook_active": false,
            "effort": { "level": "xhigh" },
        });
        assert_eq!(translate("Stop", &stop), vec![Signal::Done, Signal::Effort { level: "xhigh".into() }]);
        let asked = json!({ "tool_name": "Bash", "tool_input": {}, "effort": { "level": "high" } });
        assert_eq!(translate("PermissionRequest", &asked).last(), Some(&Signal::Effort { level: "high".into() }));
        assert_eq!(translate("Stop", &json!({ "stop_hook_active": false })), vec![Signal::Done], "a model without it");
        for odd in [json!("high"), json!({ "level": "HIGH" }), json!({ "level": "very high" }), json!({ "level": "" })]
        {
            assert_eq!(translate("Stop", &json!({ "effort": odd })), vec![Signal::Done], "{odd}");
        }
        let end = json!({ "reason": "exit", "effort": { "level": "high" } });
        assert_eq!(translate("SessionEnd", &end), vec![Signal::Ended], "a run that ends runs at nothing");
    }

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn a_session_start_names_its_conversation() {
        let payload = json!({
            "session_id": "bde77d13-17d4-4614-a0a9-91babfc1b3d6",
            "transcript_path": "/home/u/.claude/projects/-tmp-x/bde77d13-17d4-4614-a0a9-91babfc1b3d6.jsonl",
            "source": "resume",
        });
        assert_eq!(
            translate("SessionStart", &payload),
            vec![
                Signal::Started,
                Signal::Conversation {
                    id: "bde77d13-17d4-4614-a0a9-91babfc1b3d6".into(),
                    transcript: "/home/u/.claude/projects/-tmp-x/bde77d13-17d4-4614-a0a9-91babfc1b3d6.jsonl".into(),
                }
            ]
        );
        // Half an address is none; an id a shell would read as more than
        // an id is none either.
        for payload in [
            json!({ "session_id": "abc" }),
            json!({ "transcript_path": "/t.jsonl" }),
            json!({ "session_id": "abc; echo hi", "transcript_path": "/t.jsonl" }),
        ] {
            assert_eq!(translate("SessionStart", &payload), vec![Signal::Started], "{payload}");
        }
    }

    #[test]
    fn a_resumed_run_keeps_the_persons_flags_and_not_their_prompt() {
        let settings = Path::new("/run/molf/claude-hooks.json");
        let argv = words(
            "node /usr/lib/claude/cli.js --settings /run/molf/claude-hooks.json --model opus
             --permission-mode=acceptEdits --resume old-id --add-dir /a /b --verbose fix the bug",
        );
        assert_eq!(
            resume_args(&argv, settings, "new-id").unwrap(),
            words("--resume new-id --model opus --permission-mode=acceptEdits --add-dir /a /b --verbose")
        );
        // A word after `--` is a prompt, and stays behind.
        let argv = words("claude --settings /run/molf/claude-hooks.json --dangerously-skip-permissions -- --model x");
        assert_eq!(resume_args(&argv, settings, "i").unwrap(), words("--resume i --dangerously-skip-permissions"));
        // A prompt with spaces stays one word, and stays behind.
        let mut argv = words("claude --settings /run/molf/claude-hooks.json --append-system-prompt");
        argv.extend(["be brief".to_string(), "what now".to_string()]);
        let mut expected = words("--resume i --append-system-prompt");
        expected.push("be brief".into());
        assert_eq!(resume_args(&argv, settings, "i").unwrap(), expected);
    }

    #[test]
    fn the_shims_mcp_word_is_not_carried_and_the_persons_is() {
        let settings = Path::new("/run/molf/claude-hooks.json");
        let argv = words(
            "claude --settings /run/molf/claude-hooks.json --mcp-config=/run/molf/mcp.json
             --mcp-config=/home/u/mine.json --model opus",
        );
        assert_eq!(
            resume_args(&argv, settings, "i").unwrap(),
            words("--resume i --mcp-config=/home/u/mine.json --model opus")
        );
    }

    #[test]
    fn without_the_hooks_words_nothing_is_carried_and_print_is_not_resumed() {
        let settings = Path::new("/run/molf/claude-hooks.json");
        assert_eq!(resume_args(&words("claude --model opus"), settings, "i").unwrap(), words("--resume i"));
        assert_eq!(resume_args(&[], settings, "i").unwrap(), words("--resume i"));
        let print = words("claude --settings /run/molf/claude-hooks.json -p hello");
        assert_eq!(resume_args(&print, settings, "i"), Err(Unresumable::NotInteractive));
        assert_eq!(resume_args(&words("claude --print hello"), settings, "i"), Err(Unresumable::NotInteractive));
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
    fn the_glyph_says_whether_a_turn_runs() {
        assert_eq!(busy_from_title("◐ Shim loop fix"), Some(true));
        assert_eq!(busy_from_title("◑ Claude Code"), Some(true));
        assert_eq!(busy_from_title("✳ Claude Code"), Some(false));
        assert_eq!(busy_from_title("✳ "), Some(false));
        for title in ["✳", "", "zsh: ~/src", "Claude Code", "✳Name", "nvim ✳ x", "◒ x", "· x"] {
            assert_eq!(busy_from_title(title), None, "{title:?}");
        }
    }

    #[test]
    fn a_placeholder_or_someone_elses_title_is_no_name() {
        for title in ["✳ Claude Code", "◐ Claude Code", "✳ ", "✳", "", "zsh: ~/src", "Claude Code", "✳Name", "nvim ✳ x"]
        {
            assert_eq!(name_from_title(title), None, "{title:?}");
        }
    }
}
