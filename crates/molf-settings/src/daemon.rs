//! `daemon.json`: what belongs to the service the shells run in (C1).
//!
//! The daemon reads and watches this file itself; a window never sends it
//! configuration, and opens the file in an editor like any other (C5). Every
//! default is in `defaults/daemon.jsonc` and nowhere else.

use molf_platform::Platform;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{Document, values::Program};

#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct DaemonSettings {
    /// What this host is called everywhere it is shown (D218); `None`
    /// is its hostname.
    pub name: Option<String>,
    /// How long the daemon outlives its last session, client and job.
    pub idle_exit_seconds: u64,
    /// An icon in the system tray for as long as the daemon runs (TR1).
    pub tray: bool,
    pub terminal: TerminalService,
    pub agents: Agents,
    pub voice: Voice,
    pub net: Net,
    pub mobile: Mobile,
    pub integrations: Integrations,
}

/// The services this host is connected to (D400). Their tokens are not
/// here: `daemon.json` is shown to the settings window whole, and a token
/// never leaves the daemon (D401).
#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct Integrations {
    /// Agents started in this host's terminals get flof's MCP server, with
    /// a tool per connected integration (D404). New runs only.
    pub agents: bool,
}

/// The network listener for the phone (MB5, D126). Off by default: there
/// is no TCP port at all, and the daemon behaves as before.
#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct Net {
    pub enabled: bool,
    /// `<interface>:<port>` or `<ip>:<port>`, each. A wildcard address is
    /// not an address here: the daemon reports it and does not listen.
    pub listen: Vec<String>,
}

/// What the phone shows and the daemon decides (MB6): the extra key rows
/// above its keyboard. A property of this host, sent to the phone after
/// `Hello` and on every reread.
#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct Mobile {
    /// Rows of keys, top to bottom. A key is a name (`"ESC"`, `"/"`) or
    /// `{ "key": "-", "popup": "|" }`, where `popup` is what a swipe up
    /// types instead.
    pub extra_keys: Vec<Vec<ExtraKey>>,
}

impl Mobile {
    /// The rows of `defaults/daemon.jsonc`: what a phone shows until a
    /// daemon sends its own, and for a daemon it cannot reach. Read from
    /// the one file every default lives in, not copied into the phone.
    pub fn defaults() -> Mobile {
        let tree = crate::document::defaults::<DaemonSettings>(Platform::current());
        serde_json::from_value(tree["mobile"].clone()).expect("the embedded defaults of daemon.json fit `Mobile`")
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ExtraKey {
    Name(String),
    WithPopup {
        key: String,
        #[serde(default)]
        popup: Option<String>,
    },
}

impl ExtraKey {
    pub fn key(&self) -> &str {
        match self {
            ExtraKey::Name(key) | ExtraKey::WithPopup { key, .. } => key,
        }
    }

    pub fn popup(&self) -> Option<&str> {
        match self {
            ExtraKey::Name(_) => None,
            ExtraKey::WithPopup { popup, .. } => popup.as_deref(),
        }
    }
}

/// The half of the terminal section that is about running a shell. Fonts and
/// colours belong to whoever is looking (`TerminalLook`).
#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct TerminalService {
    /// `null` is the login shell from the password database. New sessions
    /// only: a running shell is never restarted to apply a setting (S11).
    pub shell: Option<Program>,
    pub scrollback: u32,
    pub shell_integration: bool,
    /// macOS only, absent on Linux where Alt is Alt; absent reads as
    /// `false`. New sessions only, like `shell`.
    #[serde(default)]
    pub option_as_alt: OptionAsAlt,
    /// Sessions outlive the daemon (D296): a restart brings each one back
    /// in its folder, and Claude Code with its conversation. Off: the next
    /// daemon starts with none, and none are written down.
    pub restore: bool,
}

/// What the Option key is in a terminal on a Mac: Alt — an escape before
/// the key, on both sides or one — or the layout's dead keys and special
/// characters, which is what every Mac terminal does unless asked
/// (Ghostty's `macos-option-as-alt`, kitty's `macos_option_as_alt`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum OptionAsAlt {
    /// `true` — both Option keys are Alt; `false` — neither.
    Both(bool),
    /// `"left"` or `"right"` — that Option key alone is Alt.
    Side(OptionSide),
}

impl Default for OptionAsAlt {
    fn default() -> Self {
        OptionAsAlt::Both(false)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum OptionSide {
    Left,
    Right,
}

/// The coding agents flof follows (DM15, S4).
#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct Agents {
    /// New sessions get the shims that start an agent with flof's hooks.
    /// Off: an agent runs as an ordinary program — no state, no names.
    pub track: bool,
    /// The first prompt of an agent run names the session (S4).
    pub names_from_prompt: bool,
    /// The agent's own name for the conversation renames the session as it
    /// changes, over the prompt's (D106).
    pub names_from_agent: bool,
}

/// The speech service behind `Transcribe` (V6, D101): the daemon's, so that
/// every client dictates through one configuration and one key. The
/// microphone is the window's (`microphone` in settings.json).
#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct Voice {
    /// Off until asked for (V8): no key, no microphone, no request. Told
    /// to every client, which is how the window and the phone hide theirs.
    pub enabled: bool,
    pub provider: VoiceProvider,
    pub mode: VoiceMode,
    /// BCP-47 tags of the languages spoken, as a hint; empty means detect.
    pub languages: Vec<String>,
    /// Words the recogniser should expect: names, tools, jargon.
    pub vocabulary: Vec<String>,
    pub gemini: Gemini,
}

/// Which speech service turns the recording into text. One so far; the knob
/// exists so that the second one is a value, not a file format change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum VoiceProvider {
    Gemini,
}

/// `Smart` drops fillers and self-corrections and formats numbers; `Verbatim`
/// keeps every word as said.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum VoiceMode {
    Smart,
    Verbatim,
}

#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct Gemini {
    /// `null` reads `GEMINI_API_KEY` from the daemon's environment.
    pub api_key: Option<String>,
    pub model: String,
}

impl Document for DaemonSettings {
    const FILE_NAME: &'static str = "daemon.json";
    const DEFAULTS: &'static str = include_str!("defaults/daemon.jsonc");
    const TITLE: &'static str = "flof daemon settings";
    // The phone's network (D250): "remote" means another host by `ssh`.
    const RENAMED: &'static [(&'static str, &'static str)] = &[("remote", "net")];

    fn absent_on(platform: Platform) -> &'static [&'static str] {
        match platform {
            Platform::Linux | Platform::Windows => &["terminal.option_as_alt"],
            Platform::MacOs => &[],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D404: the agents get the integrations unless told otherwise.
    #[test]
    fn the_agents_get_the_integrations_by_default() {
        let tree = crate::document::defaults::<DaemonSettings>(Platform::current());
        let settings: DaemonSettings = serde_json::from_value(tree).unwrap();
        assert!(settings.integrations.agents);
    }

    /// MB6: the phone's rows before a daemon's are the file's defaults.
    #[test]
    fn the_phones_rows_are_the_defaults() {
        let rows = Mobile::defaults().extra_keys;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][0].key(), "ESC");
        assert_eq!((rows[0][2].key(), rows[0][2].popup()), ("-", Some("|")));
        assert_eq!(rows[1][1].key(), "CTRL");
    }
}
