//! The two adapters (DM15) as one closed set: detect a supported version,
//! prepare a launch, translate the CLI's events into molf's signals, clean up.
//!
//! An enum and not a trait on purpose: this is not an extension point (D65),
//! and a third agent is a separate decision. What an enum still gives is what
//! the trait was for — every method is an exhaustive `match`, so the second
//! adapter cannot quietly assume the first one's API, and adding a third one
//! is a compile error everywhere it has to be thought about.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::{Signal, claude, codex, version::Version};

/// An agent CLI molf has an adapter for.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Agent {
    Claude,
    Codex,
}

impl Agent {
    pub const ALL: [Agent; 2] = [Agent::Claude, Agent::Codex];

    /// The executable's name. It is also the shim's file name and the `agent`
    /// word on the wire.
    pub fn name(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
        }
    }

    pub fn from_name(name: &str) -> Option<Agent> {
        Agent::ALL.into_iter().find(|agent| agent.name() == name)
    }

    /// The oldest release that has everything `prepare` relies on. Below it
    /// the shim is not installed at all: a CLI handed flags it does not know
    /// is a CLI that does not start.
    /// [`Agent::minimum`] as people write it, for a settings window.
    pub fn minimum_version(self) -> String {
        self.minimum().to_string()
    }

    pub(crate) fn minimum(self) -> Version {
        match self {
            Agent::Claude => claude::MINIMUM,
            Agent::Codex => codex::MINIMUM,
        }
    }

    /// The one file of this adapter's own in `runtime_dir`, if it has one.
    /// `prepare` writes it, the shim runs the CLI bare when it is gone, and
    /// uninstalling removes it — all three ask here.
    pub(crate) fn file(self, runtime_dir: &Path) -> Option<PathBuf> {
        match self {
            Agent::Claude => Some(claude::settings_file(runtime_dir)),
            Agent::Codex => None,
        }
    }

    /// Writes this adapter's own file, if any, and says what the shim adds to
    /// a launch.
    pub(crate) fn prepare(self, runtime_dir: &Path, hook: &Path) -> std::io::Result<Injection> {
        match self {
            Agent::Claude => claude::prepare(runtime_dir, hook),
            Agent::Codex => codex::prepare(hook),
        }
    }

    /// What the shim adds for flof's MCP server (D404).
    pub(crate) fn mcp(self, runtime_dir: &Path) -> std::io::Result<crate::mcp::Words> {
        match self {
            Agent::Claude => crate::mcp::claude_words(runtime_dir),
            Agent::Codex => crate::mcp::codex_words(runtime_dir),
        }
    }

    /// One event of the CLI's, as its hook reported it, into signals. An event
    /// that says nothing trustworthy about the agent's state is an empty list —
    /// never a guess (DM15, P35).
    pub(crate) fn translate(self, event: &str, payload: &Value) -> Vec<Signal> {
        match self {
            Agent::Claude => claude::translate(event, payload),
            Agent::Codex => codex::translate(event, payload),
        }
    }
}

impl Agent {
    /// The variable that names the CLI's configuration directory — its
    /// account (D295, D370).
    pub fn account_variable(self) -> &'static str {
        match self {
            Agent::Claude => "CLAUDE_CONFIG_DIR",
            Agent::Codex => "CODEX_HOME",
        }
    }

    /// The variable the shim hands the chosen account on in, to whatever
    /// the run starts: set, it decides before anything else; empty, it is
    /// the default (see `shim`).
    pub fn account_carrier(self) -> &'static str {
        match self {
            Agent::Claude => "MOLF_CLAUDE_ACCOUNT",
            Agent::Codex => "MOLF_CODEX_ACCOUNT",
        }
    }

    /// The arguments that start conversation `id` again, the person's
    /// flags from `argv` (the run's command line) carried over (D295).
    /// `None`: this CLI's conversations are not moved. Codex has accounts
    /// (D370), but a switch takes only its new runs (D371): its threads
    /// are indexed per home, and a conversation resumed under another
    /// account was not shown to work.
    pub fn resume_args(
        self,
        argv: &[String],
        runtime_dir: &Path,
        id: &str,
    ) -> Option<Result<Vec<String>, claude::Unresumable>> {
        match self {
            Agent::Claude => Some(claude::resume_args(argv, &claude::settings_file(runtime_dir), id)),
            Agent::Codex => None,
        }
    }

    /// The conversation's name in a terminal title this CLI set, as it wrote
    /// it — uncleaned. `None` for a title that is not this CLI's form, or
    /// that is the CLI's placeholder for "no name yet" (D106). Only asked
    /// while a run of this CLI is the session's current one.
    pub fn name_from_title(self, title: &str) -> Option<&str> {
        match self {
            Agent::Claude => claude::name_from_title(title),
            Agent::Codex => None,
        }
    }

    /// Whether a terminal title this CLI set says a turn runs: `Some(true)`
    /// busy, `Some(false)` not busy — at its prompt, or a dialog up. `None`
    /// for a title that says neither (D457).
    pub fn busy_from_title(self, title: &str) -> Option<bool> {
        match self {
            Agent::Claude => claude::busy_from_title(title),
            Agent::Codex => None,
        }
    }
}

/// What the shim puts into a launch of the CLI.
pub(crate) struct Injection {
    /// Words put in front of the user's own arguments.
    pub(crate) words: Vec<String>,
    /// Flags of the user's that these words would fight with (see `shim`).
    pub(crate) stand_aside: &'static [&'static str],
}

/// How much of a prompt is kept. The daemon only names the session after its
/// first words (DM16, P11: six words, 48 characters); the rest of what the user
/// typed has no business outliving the hook that carried it.
const PROMPT_KEPT: usize = 256;

pub(crate) fn prompt(payload: &Value) -> Option<Signal> {
    let text = payload.get("prompt")?.as_str()?;
    let kept: String = text.chars().take(PROMPT_KEPT).collect();
    (!kept.trim().is_empty()).then_some(Signal::Prompt { text: kept })
}

pub(crate) fn text<'a>(payload: &'a Value, field: &str) -> &'a str {
    payload.get(field).and_then(Value::as_str).unwrap_or("")
}

/// A path that goes into a hook definition or an argument as text. Such a
/// path is written into a file or a command line and read back by another
/// program; a lossy conversion would name a file that does not exist.
pub(crate) fn utf8(path: &Path) -> std::io::Result<&str> {
    path.to_str().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("not valid UTF-8, cannot be put into a hook definition: {}", path.display()),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_goes_both_ways_and_nothing_else_is_an_agent() {
        for agent in Agent::ALL {
            assert_eq!(Agent::from_name(agent.name()), Some(agent));
        }
        assert_eq!(Agent::from_name("aider"), None);
        assert_eq!(Agent::from_name("Claude"), None);
    }
}
