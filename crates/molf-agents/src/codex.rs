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
//! `$SHELL -lc <command>`, the user's login shell, not `/bin/sh`. There is no
//! exec form, and no quoting that fish, a POSIX shell and nushell all read
//! alike, so the hook's path goes in unquoted and must not need quoting: an
//! absolute path of plain characters, which the runtime directory is
//! everywhere molf has run (`/run/user/<uid>/molf`, macOS's `$TMPDIR`). Any
//! other path and the adapter is not installed, rather than handing the
//! user's shell something it may read as another command. The command is then
//! spelled for TOML, and the whole `-c` value for the shim's own `/bin/sh`
//! (see `quote`).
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

use std::path::Path;

use serde_json::Value;

use crate::{
    Signal,
    adapter::{Injection, prompt, text, utf8},
    quote::{plain_path, toml_basic},
    version::Version,
};

/// The release line the mechanism was established on. Older builds have hooks
/// too, but when flags-layer hooks and the review dialog arrived was not
/// traced, and an untested claim of support is what DM15 forbids.
pub(crate) const MINIMUM: Version = Version([0, 155, 0]);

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

pub(crate) fn prepare(hook: &Path) -> std::io::Result<Injection> {
    // A profile with a space in its name is common on Windows; its 8.3 name
    // has none (plan/windows.md).
    #[cfg(windows)]
    let short = short_path(hook);
    #[cfg(windows)]
    let hook = match &short {
        Some(short) if !plain_path(utf8(hook)?) => short.as_path(),
        _ => hook,
    };
    let hook = utf8(hook)?;
    if !plain_path(hook) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("the hook path {hook:?} would need quoting, and Codex hands it to the user's $SHELL"),
        ));
    }
    Ok(Injection { words: overrides(hook), stand_aside: &[] })
}

/// The 8.3 form of `path`, when the volume keeps one.
#[cfg(windows)]
fn short_path(path: &Path) -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut buffer = vec![0u16; 1024];
    // SAFETY: a NUL-terminated input and a buffer of the length given.
    let len = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetShortPathNameW(
            wide.as_ptr(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
        )
    } as usize;
    (len > 0 && len < buffer.len()).then(|| std::ffi::OsString::from_wide(&buffer[..len]).into())
}

pub(crate) fn translate(event: &str, payload: &Value) -> Vec<Signal> {
    match event {
        "SessionStart" if text(payload, "source") == "compact" => vec![],
        "SessionStart" => vec![Signal::Started],
        "UserPromptSubmit" => prompt(payload).into_iter().chain([Signal::Working]).collect(),
        "PreToolUse" | "PostToolUse" => vec![Signal::Working],
        "PermissionRequest" => vec![Signal::Waiting { what: text(payload, "tool_name").to_string() }],
        // Root turns only: a spawned sub-agent ends with `SubagentStop`,
        // which is not subscribed to.
        "Stop" => vec![Signal::Done],
        "Interrupt" => vec![Signal::Idle],
        "SessionEnd" => vec![Signal::Ended],
        _ => vec![],
    }
}

/// The `-c` pairs, one per event.
fn overrides(hook: &str) -> Vec<String> {
    EVENTS
        .iter()
        .flat_map(|&(event, wants_payload)| {
            let mut command = format!("{hook} codex {event}");
            if !wants_payload {
                command.push_str(" -");
            }
            let timeout = if matches!(event, "SessionEnd" | "Interrupt") { TIMEOUT_AT_EXIT } else { TIMEOUT };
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

    #[cfg(unix)]
    #[test]
    fn a_plain_path_reads_plainly() {
        let words = overrides("/run/user/1000/molf/molf-hook");
        assert_eq!(words[0], "-c");
        assert_eq!(
            words[1],
            r#"hooks.SessionStart=[{hooks=[{type="command",command="/run/user/1000/molf/molf-hook codex SessionStart",timeout=5}]}]"#
        );
        assert!(words.contains(
            &r#"hooks.Stop=[{hooks=[{type="command",command="/run/user/1000/molf/molf-hook codex Stop -",timeout=5}]}]"#.to_string()
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_needs_quoting_is_refused() {
        for hook in ["/opt/my apps/molf-hook", "/opt/it's/molf-hook", "relative/molf-hook"] {
            let refused = prepare(Path::new(hook)).err().expect(hook);
            assert_eq!(refused.kind(), std::io::ErrorKind::InvalidInput);
        }
        assert!(prepare(Path::new("/run/user/1000/molf/molf-hook")).is_ok());
    }

    /// The command of every hook, as Codex hands it to `$SHELL -c`. The path
    /// is plain, so the TOML string holds it unescaped.
    #[cfg(unix)]
    fn commands(hook: &str) -> Vec<String> {
        overrides(hook)
            .iter()
            .filter_map(|word| {
                let start = word.find("command=\"")? + "command=\"".len();
                let end = word[start..].find('"')? + start;
                Some(word[start..end].to_string())
            })
            .collect()
    }

    /// Every shell on this machine that a user might have as `$SHELL` reads
    /// the command as the same argv. fish is the one that reads quotes its
    /// own way; when it is absent here, `plain_path` is what stands in for it.
    #[cfg(unix)]
    #[test]
    fn every_shell_present_runs_the_hook_with_the_same_words() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let hook = dir.path().join("molf-hook");
        let hook = hook.to_str().unwrap();
        assert!(plain_path(hook), "the temporary directory itself is not plain: {hook}");
        let out = dir.path().join("argv");
        std::fs::write(hook, format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > {}\n", out.display())).unwrap();
        std::fs::set_permissions(hook, std::fs::Permissions::from_mode(0o755)).unwrap();

        let commands = commands(hook);
        assert_eq!(commands.len(), EVENTS.len());
        let mut tried = Vec::new();
        for shell in ["sh", "bash", "zsh", "fish", "dash", "ksh", "nu", "elvish"] {
            // Present or not: a shell that cannot even run `true` is not here.
            let present = std::process::Command::new(shell)
                .args(["-c", "true"])
                .output()
                .is_ok_and(|output| output.status.success());
            if !present {
                continue;
            }
            tried.push(shell);
            for (text, &(event, wants_payload)) in commands.iter().zip(EVENTS) {
                let _ = std::fs::remove_file(&out);
                let status =
                    crate::busy::output_once_the_file_is_free(std::process::Command::new(shell).args(["-c", text]))
                        .status;
                assert!(status.success(), "{shell}: {event}");
                let mut expected = format!("codex\n{event}\n");
                if !wants_payload {
                    expected.push_str("-\n");
                }
                assert_eq!(std::fs::read_to_string(&out).unwrap(), expected, "{shell}: {event}");
            }
        }
        assert!(tried.contains(&"sh"), "{tried:?}");
    }

    #[test]
    fn exit_events_stay_under_the_clamp() {
        let words = overrides("/x/molf-hook");
        for event in ["SessionEnd", "Interrupt"] {
            let word = words.iter().find(|word| word.starts_with(&format!("hooks.{event}="))).unwrap();
            assert!(word.ends_with("timeout=2}]}]"), "{word}");
        }
    }

    #[test]
    fn states_that_have_no_event_are_not_invented() {
        for event in ["SubagentStop", "PreCompact", "PostCompact", "agent-turn-complete", "Notification", ""] {
            assert_eq!(translate(event, &Value::Null), vec![], "{event}");
        }
        assert_eq!(translate("SessionStart", &serde_json::json!({ "source": "compact" })), vec![]);
    }
}
