//! What the two adapters have in common (DM15): detect a supported version,
//! prepare a launch, translate the CLI's events into molf's signals, clean up.
//!
//! This is an internal interface, not an extension point (D65). It exists so
//! that the second adapter could not quietly assume the first one's API — the
//! two CLIs do differ, in how hooks are attached, in how they are trusted and
//! in which events exist — and a third agent is a separate decision.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::{Signal, version::Version};

pub(crate) trait Adapter: Sync {
    /// The executable's name. It is also the shim's file name and the `agent`
    /// field on the wire.
    fn name(&self) -> &'static str;

    /// The oldest release that has everything `prepare` relies on. Below it
    /// the shim is not installed at all: a CLI handed flags it does not know
    /// is a CLI that does not start.
    fn minimum(&self) -> Version;

    /// Writes this adapter's own files into `runtime_dir` and says what the
    /// shim adds to a launch.
    fn prepare(&self, runtime_dir: &Path, hook: &Path) -> std::io::Result<Launch>;

    /// One event of the CLI's, as its hook reported it, into signals. An event
    /// that says nothing trustworthy about the agent's state is an empty list —
    /// never a guess (DM15, P35).
    fn translate(&self, event: &str, payload: &Value) -> Vec<Signal>;

    /// The files `prepare` writes, so that uninstalling removes exactly them.
    fn files(&self, runtime_dir: &Path) -> Vec<PathBuf>;
}

pub(crate) struct Launch {
    pub inject: Vec<String>,
    pub needs_file: Option<PathBuf>,
    pub stand_aside: &'static [&'static str],
}

pub(crate) static ALL: [&dyn Adapter; 2] = [&crate::claude::Claude, &crate::codex::Codex];

pub(crate) fn by_name(name: &str) -> Option<&'static dyn Adapter> {
    ALL.iter().copied().find(|adapter| adapter.name() == name)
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
