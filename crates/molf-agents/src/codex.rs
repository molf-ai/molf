//! Codex.
//!
//! Its hooks look like Claude Code's — the same event names, the same JSON on
//! stdin, on purpose — and differ in everything that matters for attaching
//! them (checked against the sources of `rust-v0.155.0-alpha.9.2` and the
//! installed binary of that version):
//!
//! **How hooks get in.** There is no flag that loads an extra config file
//! outside `$CODEX_HOME`. What exists is `-c key=value`, a TOML value laid over
//! the config as a layer of its own ("session flags"), and the hook engine
//! collects hooks from *every* layer — the user's `config.toml` and
//! `hooks.json`, the project's, plugins' — so ours are added to theirs and
//! replace none. Each event is a separate `-c hooks.<Event>=[…]`; a user who
//! passes the same key gets theirs, because a later flag wins.
//!
//! **How the hook is spelled.** As a shell string: Codex runs it with
//! `$SHELL -lc <command>`, the user's login shell, not `/bin/sh`. So the path
//! is quoted for a shell, then the command for TOML, then the whole `-c` value
//! for the shim's own `/bin/sh` (see `quote`). There is no exec form.
//!
//! **Trust.** A hook that does not come from managed configuration does not
//! run until the user has reviewed it: Codex shows "Hooks need review" when it
//! starts and offers to trust them, and remembers the decision in the user's
//! `config.toml` under the hook's key and a hash of its definition. Hooks given
//! by flags are no exception, so **until the user accepts that dialog once,
//! Codex reports nothing and the session shows presence only** — and
//! `codex exec`, which has no dialog, skips them silently.
//!
//! That is why the command names a stable symlink and never the real location
//! of `molf-hook`: the definition, and with it the hash, must not change when
//! molf is updated, or the user is asked again after every update.
//!
//! Two ways around the dialog exist and neither is taken here.
//! `--dangerously-bypass-hook-trust` opens the gate for *every* unreviewed
//! hook, including a cloned repository's. Passing `hooks.state.<key>
//! .trusted_hash` as one more flag does work — the engine reads hook state
//! from the flags layer too — but it is molf approving itself in a review that
//! exists for the user to do. Whether that is acceptable is the owner's call,
//! not an adapter's.
//!
//! **A side effect worth knowing.** The interactive `codex` prefers to attach
//! to a shared app-server daemon when one is running (the desktop app starts
//! one), and hooks then run *in that daemon*, with its environment — which
//! would address our events to whatever session the daemon was started from,
//! or to none. It only does so for a launch without `-c` overrides
//! (`can_reuse_implicit_local_daemon` in its TUI), so a launch through the shim
//! always runs its engine in-process, where the flags and the environment are
//! this session's. The addressing depends on that.
//!
//! **What is not used.** The older `notify` program gets a JSON argument when
//! a turn completes and needs no trust, but it is a single value: setting it
//! would replace the user's own notifier. Its sources mark it for removal.
//!
//! **What Codex cannot tell us.** Nothing between a permission request being
//! approved and the tool finishing, and nothing when a turn dies on an API
//! error — seen live: a usage limit ended the turn with no `Stop`, so the state
//! stays "working" until the next prompt or the exit. (Claude Code has
//! `StopFailure` for this; Codex has no counterpart.) It does report an
//! interrupted turn. `PermissionRequest` and `Interrupt` are in its schema and
//! sources but were not seen firing: `codex exec` never asks.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::{
    Signal,
    adapter::{Adapter, Launch, prompt, text},
    quote::{sh, toml_basic},
    version::Version,
};

pub(crate) struct Codex;

/// Seconds before Codex gives up on a hook. Generous next to `molf-hook`'s own
/// second, because a login shell with a heavy profile starts inside it.
const TIMEOUT: u64 = 5;

/// Codex clamps these two events to three seconds and says so in a warning the
/// user would see on every start; stay under the clamp.
const TIMEOUT_AT_EXIT: u64 = 2;

/// Event, and whether its payload is wanted (see the same table for Claude).
const EVENTS: &[(&str, bool)] = &[
    ("SessionStart", true),
    ("UserPromptSubmit", true),
    ("PreToolUse", false),
    ("PostToolUse", false),
    ("PermissionRequest", true),
    ("Stop", false),
    ("Interrupt", false),
    ("SessionEnd", false),
];

impl Adapter for Codex {
    fn name(&self) -> &'static str {
        "codex"
    }

    /// The release line the mechanism was established on. Older builds have
    /// hooks too, but when flags-layer hooks and the review dialog arrived was
    /// not traced, and an untested claim of support is what DM15 forbids.
    fn minimum(&self) -> Version {
        Version([0, 155, 0])
    }

    fn prepare(&self, _runtime_dir: &Path, hook: &Path) -> std::io::Result<Launch> {
        Ok(Launch {
            inject: overrides(hook),
            needs_file: None,
            stand_aside: &[],
        })
    }

    fn translate(&self, event: &str, payload: &Value) -> Vec<Signal> {
        match event {
            "SessionStart" if text(payload, "source") == "compact" => vec![],
            "SessionStart" => vec![Signal::Started],
            "UserPromptSubmit" => prompt(payload).into_iter().chain([Signal::Working]).collect(),
            "PreToolUse" | "PostToolUse" => vec![Signal::Working],
            "PermissionRequest" => vec![Signal::Waiting {
                what: text(payload, "tool_name").to_string(),
            }],
            // Root turns only: a spawned sub-agent ends with `SubagentStop`,
            // which is not subscribed to.
            "Stop" => vec![Signal::Done],
            "Interrupt" => vec![Signal::Idle],
            "SessionEnd" => vec![Signal::Ended],
            _ => vec![],
        }
    }

    fn files(&self, _runtime_dir: &Path) -> Vec<PathBuf> {
        vec![]
    }
}

/// The `-c` pairs, one per event.
fn overrides(hook: &Path) -> Vec<String> {
    EVENTS
        .iter()
        .flat_map(|&(event, wants_payload)| {
            let mut command = format!("{} codex {event}", sh(&hook.to_string_lossy()));
            if !wants_payload {
                command.push_str(" -");
            }
            let timeout = if matches!(event, "SessionEnd" | "Interrupt") {
                TIMEOUT_AT_EXIT
            } else {
                TIMEOUT
            };
            let value = format!(
                "hooks.{event}=[{{hooks=[{{type=\"command\",command={},timeout={timeout}}}]}}]",
                toml_basic(&command)
            );
            ["-c".to_string(), value]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_path_reads_plainly() {
        let words = overrides(Path::new("/run/user/1000/molf/molf-hook"));
        assert_eq!(words[0], "-c");
        assert_eq!(
            words[1],
            r#"hooks.SessionStart=[{hooks=[{type="command",command="/run/user/1000/molf/molf-hook codex SessionStart",timeout=5}]}]"#
        );
        assert!(words.contains(
            &r#"hooks.Stop=[{hooks=[{type="command",command="/run/user/1000/molf/molf-hook codex Stop -",timeout=5}]}]"#.to_string()
        ));
    }

    #[test]
    fn a_hard_path_is_quoted_for_the_shell_and_then_for_toml() {
        let words = overrides(Path::new("/opt/my apps/it's \"molf\"/molf-hook"));
        let stop = words.iter().find(|word| word.starts_with("hooks.Stop=")).unwrap();
        // Shell: '/opt/my apps/it'\''s "molf"/molf-hook' — then TOML escapes
        // the backslash and the double quotes of that.
        assert_eq!(
            stop,
            r#"hooks.Stop=[{hooks=[{type="command",command="'/opt/my apps/it'\\''s \"molf\"/molf-hook' codex Stop -",timeout=5}]}]"#
        );
    }

    #[test]
    fn exit_events_stay_under_the_clamp() {
        let words = overrides(Path::new("/x/molf-hook"));
        for event in ["SessionEnd", "Interrupt"] {
            let word = words
                .iter()
                .find(|word| word.starts_with(&format!("hooks.{event}=")))
                .unwrap();
            assert!(word.ends_with("timeout=2}]}]"), "{word}");
        }
    }

    #[test]
    fn states_that_have_no_event_are_not_invented() {
        let codex = Codex;
        for event in [
            "SubagentStop",
            "PreCompact",
            "PostCompact",
            "agent-turn-complete",
            "Notification",
            "",
        ] {
            assert_eq!(codex.translate(event, &Value::Null), vec![], "{event}");
        }
        assert_eq!(
            codex.translate("SessionStart", &serde_json::json!({ "source": "compact" })),
            vec![]
        );
    }
}
