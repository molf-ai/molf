//! Claude Code on OpenRouter's models (D459): what a session started by
//! `SpawnOpenRouter` is, apart from the hub — its folder, its environment,
//! the line typed at its shell, and the mark it carries instead of the key.
//!
//! OpenRouter speaks Claude Code's protocol, so Claude Code runs unchanged:
//! its address in `ANTHROPIC_BASE_URL`, the key in `ANTHROPIC_AUTH_TOKEN`,
//! `ANTHROPIC_API_KEY` set empty — not unset: a key of the person's would
//! win, and ask about itself — and a model id of OpenRouter's in every tier
//! Claude Code may pick, or `/model` and a subagent would send Claude's ids
//! through OpenRouter and the person would pay for real Claude there.
//!
//! The session is a terminal whose environment holds all of that, so every
//! `claude` started in it is on OpenRouter, and its configuration folder is
//! one of the daemon's own (`<state>/openrouter/claude`), never a
//! `~/.claude-*`: the accounts (D295, D377), their usage, "Add account" and
//! the conversations' list look only there, and a `/login` typed in it by
//! mistake cannot turn it into one of the person's accounts. The key is in
//! the environment and nowhere else of ours: not in the typed line, not in
//! `sessions.json` — the mark there is [`Profile`] — not in a log.

use std::{
    io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{accounts, entry::Meta};

/// What a session is besides its program, kept with it (D296): enough to
/// make its environment again from what the daemon holds. Never the key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum Profile {
    /// Started by `SpawnOpenRouter` with these models.
    #[serde(rename = "openrouter")]
    OpenRouter { model: String, small_model: String },
}

/// Claude Code's configuration folder for OpenRouter's sessions on this
/// host: one, since the model is a session's (`--model`), and the person's
/// answers there — the folders they trust, the bypass warning — are asked
/// once.
pub fn config_dir(state: &Path) -> PathBuf {
    state.join("openrouter").join("claude")
}

/// The session's environment: the folder, OpenRouter's address and the
/// key, and the models of every tier. `MOLF_CLAUDE_ACCOUNT` is what the
/// shim keeps over the host's and a folder's account choice (D452);
/// `CLAUDE_CONFIG_DIR` beside it holds for a `claude` started past the
/// shim. `ANTHROPIC_MODEL` is the model of a `claude` typed without
/// `--model` later in the same terminal.
pub fn env(dir: &Path, base: &str, key: &str, model: &str, small_model: &str) -> Vec<(String, String)> {
    let dir = dir.to_string_lossy();
    [
        ("MOLF_CLAUDE_ACCOUNT", dir.as_ref()),
        ("CLAUDE_CONFIG_DIR", dir.as_ref()),
        ("ANTHROPIC_BASE_URL", base),
        ("ANTHROPIC_AUTH_TOKEN", key),
        ("ANTHROPIC_API_KEY", ""),
        ("ANTHROPIC_MODEL", model),
        ("ANTHROPIC_DEFAULT_FABLE_MODEL", model),
        ("ANTHROPIC_DEFAULT_OPUS_MODEL", model),
        ("ANTHROPIC_DEFAULT_SONNET_MODEL", model),
        ("CLAUDE_CODE_SUBAGENT_MODEL", model),
        ("ANTHROPIC_DEFAULT_HAIKU_MODEL", small_model),
        // Claude Code's own telemetry and checks go to Anthropic without a
        // login of theirs to go with: nothing to send.
        ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_string(), value.to_string()))
    .collect()
}

/// `env` laid over what a session already starts with: a variable of the
/// same name is OpenRouter's from now on, not there twice.
pub fn overlay(base: &mut Vec<(String, String)>, env: Vec<(String, String)>) {
    base.retain(|(name, _)| !env.iter().any(|(ours, _)| ours == name));
    base.extend(env);
}

/// The folder, made for its owner alone, and Claude Code's first-run file
/// in it when there is none: `hasCompletedOnboarding`, or its theme and
/// welcome screens stand between the person and the prompt. Never written
/// over — Claude Code rewrites the file while it runs, the folders trusted
/// and the warnings answered in it — and nothing more seeded: the bypass
/// warning and the trust of a folder are the person's, answered once.
pub fn prepare(dir: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)?;
    let mut file = std::fs::OpenOptions::new();
    file.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut file, 0o600);
    match file.open(dir.join(".claude.json")) {
        Ok(mut file) => io::Write::write_all(&mut file, b"{\"hasCompletedOnboarding\":true}\n"),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

/// What is typed at the session's shell: `claude`, the person's flags and
/// the model — a model of `~vendor/…` quoted, since a shell reads `~word`
/// as a home.
pub fn line(shell: &str, flags: &[String], model: &str) -> String {
    let mut args = flags.to_vec();
    args.extend(["--model".to_string(), model.to_string()]);
    accounts::moves::plain_line(shell, "claude", &args)
}

/// The model of a kept run's arguments (`--model X`, `--model=X`): the
/// last one, as Claude Code takes the last of a flag said twice.
pub fn model_of(args: &[String]) -> Option<&str> {
    args.iter().enumerate().rev().find_map(|(at, word)| match word.strip_prefix("--model") {
        Some("") => args.get(at + 1).map(String::as_str),
        Some(inline) => inline.strip_prefix('='),
        None => None,
    })
}

/// Whether `model` is one of OpenRouter's, `vendor/name`, and so no name
/// of Claude Code's own — `opus`, `claude-opus-4-1` — which OpenRouter
/// would take to Anthropic's models on the person's key: what a run
/// started by hand in OpenRouter's folder is brought back on.
pub fn routed(model: &str) -> bool {
    molf_proto::openrouter_model_ok(model)
        && model
            .trim_start_matches('~')
            .split_once('/')
            .is_some_and(|(vendor, name)| !vendor.is_empty() && !name.is_empty())
}

/// Whether `meta`'s Claude Code is out of the person's accounts' reach: an
/// OpenRouter session, or a conversation in OpenRouter's folder however it
/// was started. Such a run has no account to move to, follow or switch
/// (D295, D422, D452), and its queue does not wait for one (D421).
pub fn outside_accounts(meta: &Meta, dir: &Path) -> bool {
    meta.profile.is_some()
        || meta
            .agent
            .conversation()
            .and_then(|conversation| accounts::account_of(&conversation.transcript))
            .is_some_and(|account| accounts::same_dir(account, dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(list: &[&str]) -> Vec<String> {
        list.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn the_line_has_the_flags_and_the_model_quoted_where_a_shell_would_read_it() {
        let flags = words(&["--dangerously-skip-permissions"]);
        assert_eq!(
            line("zsh", &flags, "~deepseek/deepseek-pro-latest"),
            " claude --dangerously-skip-permissions --model '~deepseek/deepseek-pro-latest'"
        );
        assert_eq!(line("bash", &[], "deepseek/deepseek-v3.2"), " claude --model deepseek/deepseek-v3.2");
        assert_eq!(line("nu", &[], "~x/y"), " claude --model '~x/y'");
    }

    #[test]
    fn every_tier_is_the_model_and_the_small_one_is_its_own() {
        let env = env(Path::new("/s/openrouter/claude"), "https://openrouter.ai/api", "sk-or-v1-x", "pro", "flash");
        let get = |name: &str| env.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str());
        for tier in [
            "ANTHROPIC_MODEL",
            "ANTHROPIC_DEFAULT_FABLE_MODEL",
            "ANTHROPIC_DEFAULT_OPUS_MODEL",
            "ANTHROPIC_DEFAULT_SONNET_MODEL",
            "CLAUDE_CODE_SUBAGENT_MODEL",
        ] {
            assert_eq!(get(tier), Some("pro"), "{tier}");
        }
        assert_eq!(get("ANTHROPIC_DEFAULT_HAIKU_MODEL"), Some("flash"));
        assert_eq!(get("ANTHROPIC_API_KEY"), Some(""), "set, and empty");
        assert_eq!(get("MOLF_CLAUDE_ACCOUNT"), Some("/s/openrouter/claude"));
        assert_eq!(get("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"), Some("1"));

        let mut base = vec![("MOLF_CLAUDE_ACCOUNT".to_string(), "/h/.claude-b".to_string())];
        overlay(&mut base, env.clone());
        assert_eq!(base.iter().filter(|(key, _)| key == "MOLF_CLAUDE_ACCOUNT").count(), 1);
        assert_eq!(base.len(), env.len());
    }

    #[test]
    fn the_model_of_kept_arguments_is_the_last_one_said() {
        assert_eq!(model_of(&words(&["--resume", "x", "--model", "~a/b"])), Some("~a/b"));
        assert_eq!(model_of(&words(&["--model=c/d"])), Some("c/d"));
        assert_eq!(model_of(&words(&["--resume", "x", "--models"])), None);
        assert_eq!(model_of(&words(&["--model"])), None);
        let twice = words(&["--resume", "x", "--model", "opus", "--dangerously-skip-permissions", "--model", "~a/b"]);
        assert_eq!(model_of(&twice), Some("~a/b"), "Claude Code runs on the last");
        assert_eq!(model_of(&words(&["--model=c/d", "--model", "e/f"])), Some("e/f"));
    }

    #[test]
    fn a_model_brought_back_is_openrouters_and_no_name_of_claude_codes() {
        for theirs in ["~deepseek/deepseek-pro-latest", "deepseek/deepseek-v3.2", "qwen/qwen3-coder:free"] {
            assert!(routed(theirs), "{theirs}");
        }
        for claudes in ["opus", "sonnet", "haiku", "fable", "claude-opus-4-1", "", "/x", "x/", "~/x", "a b/c"] {
            assert!(!routed(claudes), "{claudes:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_folder_is_private_and_its_first_run_file_is_written_once() {
        use std::os::unix::fs::PermissionsExt as _;
        let state = tempfile::tempdir().unwrap();
        let dir = config_dir(state.path());
        prepare(&dir).unwrap();
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&dir), mode(dir.parent().unwrap())), (0o700, 0o700));
        let seeded = dir.join(".claude.json");
        assert_eq!(mode(&seeded), 0o600);
        let value: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&seeded).unwrap()).unwrap();
        assert_eq!(value, serde_json::json!({ "hasCompletedOnboarding": true }));

        // Claude Code's own since: never touched again.
        std::fs::write(&seeded, r#"{"hasCompletedOnboarding":true,"projects":{"/src":{}}}"#).unwrap();
        prepare(&dir).unwrap();
        assert!(std::fs::read_to_string(&seeded).unwrap().contains("projects"));
    }

    #[test]
    fn the_profile_is_kept_as_its_models_and_nothing_else() {
        let profile = Profile::OpenRouter { model: "pro".into(), small_model: "flash".into() };
        assert_eq!(
            serde_json::to_value(&profile).unwrap(),
            serde_json::json!({ "kind": "openrouter", "model": "pro", "small_model": "flash" })
        );
    }
}
