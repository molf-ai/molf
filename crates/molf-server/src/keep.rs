//! Sessions that outlive the daemon (D296): what each one is — its id,
//! name, folder, pin, program, and the Claude Code conversation in it — in
//! `sessions.json` of the state directory, so that the next daemon starts
//! them again. What a session showed is never written: its screen and its
//! history go with the daemon, as before (DM12).
//!
//! Written on every change that matters to a restart, through the
//! debounced writer every state file has (`persist`); taken out when the
//! person closes a session or its program ends by itself — never when the
//! daemon stops, which is exactly the end a restart is for.

use std::path::{Path, PathBuf};

use molf_platform::persist::{self, Loaded, Versioned, Writer};
use serde::{Deserialize, Serialize};

/// The file.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub version: u32,
    /// In the order of the list (S3).
    pub sessions: Vec<KeptSession>,
}

impl Versioned for Kept {
    const VERSION: u32 = 1;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeptSession {
    /// The same id again: a window's saved tab finds it (D216 made new
    /// ids random so that a tab never binds to a stranger; this one is the
    /// same session).
    pub id: u64,
    /// The person's name; the others come back by themselves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Where it was last, `cd`s included.
    pub cwd: PathBuf,
    #[serde(default)]
    pub pinned: bool,
    /// The session's own program; `None` is the shell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// The Claude Code conversation running in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude: Option<KeptClaude>,
    #[serde(default)]
    pub queue: crate::queue::Queue,
    /// Captured before shutdown kills the PTY, never inferred from old output.
    #[serde(default)]
    pub mid_turn: bool,
    /// What it was started as besides its program (D459): its environment
    /// is made again from this and what the daemon holds. Absent for
    /// every other session, and in a file of a build before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<crate::openrouter::Profile>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeptClaude {
    /// The configuration directory its conversation is in: the account it
    /// comes back on.
    pub account: PathBuf,
    /// `--resume <id>` and the person's flags (`Agent::resume_args`).
    pub resume: Vec<String>,
}

/// The file in `state`, what it holds, and the writer for it — none when
/// it could be neither read nor set aside: then nothing replaces it, and
/// sessions run as they did before D296, forgotten at the end.
pub fn open(state: &Path) -> (Vec<KeptSession>, Option<Writer>) {
    let path = state.join("sessions.json");
    match persist::load::<Kept>(&path) {
        Loaded::Absent(clearance) => (Vec::new(), Some(Writer::start(clearance))),
        Loaded::Ok(kept, clearance) => (kept.sessions, Some(Writer::start(clearance))),
        Loaded::SetAside { kept_as, reason, clearance } => {
            tracing::warn!(kept_as = %kept_as.display(), "sessions.json not read, set aside: {reason}");
            (Vec::new(), Some(Writer::start(clearance)))
        }
        Loaded::Kept { reason } => {
            tracing::warn!("sessions.json not read and left alone; sessions will not outlive the daemon: {reason}");
            (Vec::new(), None)
        }
    }
}

/// What a kept session starts as: its program, its arguments, and the
/// variables of ours it starts with — plus, for Claude Code under a shell,
/// what is typed at that shell once it is up.
#[derive(Debug, Clone, PartialEq)]
pub struct Revival {
    pub program: Option<String>,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// The account and the arguments to type `claude` with at the shell.
    pub typed: Option<(PathBuf, Vec<String>)>,
}

/// How `kept` starts again. A shell is a shell — the configured one, or
/// the program it was started with when `is_shell` says that is one — and
/// Claude Code under it is typed at it as a move does; Claude Code as the
/// session's own program starts as itself, resumed, on its account through
/// the shim (`MOLF_CLAUDE_ACCOUNT`, empty for the default). An agent with
/// nothing to resume by — a Claude Code that never said its conversation,
/// Codex — is not started again with its old arguments, which could send
/// its first prompt a second time: a shell takes its place. Any other
/// program runs again as it was.
pub fn revival(kept: &KeptSession, default_account: Option<&Path>, is_shell: impl Fn(&str) -> bool) -> Revival {
    let account_env = |claude: &KeptClaude| {
        let default = default_account.is_some_and(|d| crate::accounts::same_dir(d, &claude.account));
        let value = if default { String::new() } else { claude.account.to_string_lossy().into_owned() };
        vec![("MOLF_CLAUDE_ACCOUNT".to_string(), value)]
    };
    let typed = kept.claude.as_ref().map(|claude| (claude.account.clone(), claude.resume.clone()));
    let shell = Revival { program: None, args: Vec::new(), env: Vec::new(), typed: None };
    match (&kept.program, &kept.claude) {
        (None, _) => Revival { typed, ..shell },
        (Some(program), _) if Path::new(program).file_stem().and_then(|s| s.to_str()).is_some_and(&is_shell) => {
            Revival { program: Some(program.clone()), args: kept.args.clone(), typed, ..shell }
        }
        (Some(program), claude) => match (agent_of(program), claude) {
            (Some(molf_agents::Agent::Claude), Some(claude)) => Revival {
                program: Some(program.clone()),
                args: claude.resume.clone(),
                env: account_env(claude),
                typed: None,
            },
            (Some(_), _) => shell,
            (None, _) => {
                Revival { program: Some(program.clone()), args: kept.args.clone(), env: Vec::new(), typed: None }
            }
        },
    }
}

/// The agent a program is, by its name without folder or extension.
fn agent_of(program: &str) -> Option<molf_agents::Agent> {
    let stem = Path::new(program).file_stem()?.to_str()?;
    molf_agents::Agent::from_name(stem)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(program: Option<&str>, claude: Option<KeptClaude>) -> KeptSession {
        KeptSession {
            id: 7,
            name: None,
            cwd: "/src".into(),
            pinned: false,
            program: program.map(str::to_string),
            args: vec!["fix it".into()],
            claude,
            queue: Default::default(),
            mid_turn: false,
            profile: None,
        }
    }

    fn claude(account: &str) -> KeptClaude {
        KeptClaude { account: account.into(), resume: vec!["--resume".into(), "abc".into()] }
    }

    fn sh(name: &str) -> bool {
        matches!(name, "sh" | "zsh")
    }

    #[test]
    fn a_shell_comes_back_a_shell_and_claude_under_it_is_typed() {
        let back = revival(&kept(None, None), None, sh);
        assert_eq!((back.program, back.args, back.typed), (None, vec![], None));
        let back = revival(&kept(None, Some(claude("/h/.claude-b"))), Some(Path::new("/h/.claude")), sh);
        assert_eq!(back.program, None);
        assert_eq!(back.typed, Some(("/h/.claude-b".into(), vec!["--resume".into(), "abc".into()])));
        // A shell named as the program is that shell again, Claude typed at it.
        let back = revival(&kept(Some("/bin/zsh"), Some(claude("/h/.claude-b"))), None, sh);
        assert_eq!(back.program.as_deref(), Some("/bin/zsh"));
        assert!(back.typed.is_some());
    }

    #[test]
    fn claude_as_the_program_comes_back_resumed_on_its_account() {
        let back = revival(&kept(Some("claude"), Some(claude("/h/.claude-b"))), Some(Path::new("/h/.claude")), sh);
        assert_eq!(back.program.as_deref(), Some("claude"));
        assert_eq!(back.args, ["--resume", "abc"]);
        assert_eq!(back.env, [("MOLF_CLAUDE_ACCOUNT".to_string(), "/h/.claude-b".to_string())]);
        let back =
            revival(&kept(Some("/usr/bin/claude"), Some(claude("/h/.claude"))), Some(Path::new("/h/.claude")), sh);
        assert_eq!(back.env, [("MOLF_CLAUDE_ACCOUNT".to_string(), String::new())], "the default is no directory");
    }

    #[test]
    fn an_agent_with_nothing_to_resume_by_is_a_shell_and_a_program_runs_again() {
        for program in ["claude", "codex"] {
            let back = revival(&kept(Some(program), None), None, sh);
            assert_eq!((back.program, back.args), (None, vec![]), "{program} would send its prompt again");
        }
        let back = revival(&kept(Some("htop"), None), None, sh);
        assert_eq!((back.program.as_deref(), back.args), (Some("htop"), vec!["fix it".to_string()]));
    }

    #[test]
    fn old_sessions_have_no_interrupted_turn() {
        let session: KeptSession = serde_json::from_str(r#"{"id":7,"cwd":"/src"}"#).unwrap();
        assert!(!session.mid_turn);
        assert!(session.claude.is_none());
    }

    #[test]
    fn the_file_round_trips_and_a_bad_one_is_set_aside() {
        let state = tempfile::tempdir().unwrap();
        let (sessions, writer) = open(state.path());
        assert!(sessions.is_empty());
        let writer = writer.unwrap();
        let mut one = kept(None, Some(claude("/h/.claude")));
        one.name = Some("build".into());
        writer.save(&Kept { version: Kept::VERSION, sessions: vec![one.clone()] });
        writer.flush();
        drop(writer);
        assert_eq!(open(state.path()).0, [one]);

        std::fs::write(state.path().join("sessions.json"), "{ not json").unwrap();
        let (sessions, writer) = open(state.path());
        assert!(sessions.is_empty() && writer.is_some());
        assert!(
            std::fs::read_dir(state.path())
                .unwrap()
                .flatten()
                .any(|e| { e.file_name().to_string_lossy().starts_with("sessions.json.unusable-") })
        );
    }
}
