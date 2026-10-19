//! `daemon.json`: what belongs to the service the shells run in (C1).
//!
//! The daemon reads and watches this file itself; a window never sends it
//! configuration, and opens the file in an editor like any other (C5). Every
//! default is in `defaults/daemon.jsonc` and nowhere else.

use molf_platform::Platform;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    Document,
    values::{CommandLine, Program},
};

#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct DaemonSettings {
    /// What this host is called everywhere it is shown (D218); `None`
    /// is its hostname.
    pub name: Option<String>,
    /// How long the daemon outlives its last session, client and job.
    pub idle_exit_seconds: u64,
    /// The icon in the menu bar or the system tray for as long as the
    /// daemon runs (TR1, D413).
    pub tray: Tray,
    pub terminal: TerminalService,
    pub agents: Agents,
    pub accounts: Accounts,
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

/// The tray's section (TR1, D413). `"tray": true` and `"tray": false` —
/// what the settings window wrote before the section had a second key —
/// still say whether it is visible: a file of the person's that says so
/// is not wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Tray {
    Section(TraySection),
    /// The switch alone: `visible`, with every other key at its default.
    Switch(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
pub struct TraySection {
    /// The helper runs and its icon is there. False: neither — which is
    /// what "Hide from menu bar" writes. Notifications are the window's.
    pub visible: bool,
    /// macOS: beside the icon, how many agents work, wait and finished
    /// unseen. Absent elsewhere, where a tray shows no text.
    #[serde(default = "counts_default")]
    pub counts: bool,
}

fn counts_default() -> bool {
    true
}

/// A key of the tray's section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayKey {
    Visible,
    Counts,
}

impl TrayKey {
    fn name(self) -> &'static str {
        match self {
            TrayKey::Visible => "visible",
            TrayKey::Counts => "counts",
        }
    }
}

impl Tray {
    pub fn visible(&self) -> bool {
        match self {
            Tray::Section(section) => section.visible,
            Tray::Switch(visible) => *visible,
        }
    }

    pub fn counts(&self) -> bool {
        match self {
            Tray::Section(section) => section.counts,
            Tray::Switch(_) => counts_default(),
        }
    }

    /// The edit — a path and a value — that sets `key` to `on` in a file
    /// whose set keys are `overridden` (`DaemonSettingsState::overridden`).
    /// Under the old switch `"tray": true` there is no section to write a
    /// key into, and the editor refuses to replace a value it would lose
    /// (S8): the switch becomes a section that keeps what it said.
    pub fn edit(&self, overridden: &[String], key: TrayKey, on: bool) -> (Vec<String>, serde_json::Value) {
        if overridden.iter().any(|set| set == "tray") {
            let mut section = serde_json::Map::new();
            section.insert("visible".into(), serde_json::Value::Bool(self.visible()));
            section.insert(key.name().into(), serde_json::Value::Bool(on));
            return (vec!["tray".into()], serde_json::Value::Object(section));
        }
        (vec!["tray".into(), key.name().into()], serde_json::Value::Bool(on))
    }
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

#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct Accounts {
    /// Percent used in either window that triggers a switch; zero disables it.
    pub auto_switch_at: crate::values::Percent,
    /// Codex changes only which account new runs start on (D371).
    pub codex_auto_switch_at: crate::values::Percent,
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
    /// Words the recogniser should expect: names, tools, jargon. Gemini's
    /// custom vocabulary, whisper's hotwords.
    pub vocabulary: Vec<String>,
    pub gemini: Gemini,
    pub whisper: Whisper,
}

/// Which speech service turns the recording into text: Google's, with a
/// key, or a model on this host (D385).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum VoiceProvider {
    Gemini,
    Whisper,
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

/// The local recogniser (D385): faster-whisper in a Python process the
/// daemon starts, keeps loaded between recordings and ends when idle.
#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct Whisper {
    /// The Python that runs it, with arguments if need be; `None` is
    /// `python3` on the daemon's PATH. A leading `~/` is the home.
    pub command: Option<CommandLine>,
    /// A faster-whisper model name, a Hugging Face repository, or a folder.
    pub model: String,
    /// The language spoken, as whisper names it (`"ru"`; the daemon reads
    /// a tag such as `"ru-RU"` as its first part); `None` detects it in
    /// each recording.
    pub language: Option<String>,
    pub device: WhisperDevice,
    pub compute_type: WhisperCompute,
    /// What whisper reads before a recording: spellings to prefer and
    /// punctuation to copy. Its terms, split at commas, are hotwords as
    /// well: whisper reads a prompt before the first 30 seconds only.
    pub prompt: String,
    /// Minutes without a recording before the model leaves memory; `0`
    /// after each recording; `None` keeps it while the daemon runs. More
    /// than a clock can count is `None` too.
    pub unload_after_minutes: Option<u64>,
}

/// Where the model runs: `Auto` is the GPU when CTranslate2 sees one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum WhisperDevice {
    Auto,
    Cuda,
    Cpu,
}

impl WhisperDevice {
    /// As faster-whisper names it.
    pub fn as_str(self) -> &'static str {
        match self {
            WhisperDevice::Auto => "auto",
            WhisperDevice::Cuda => "cuda",
            WhisperDevice::Cpu => "cpu",
        }
    }
}

/// CTranslate2's computation types; `Auto` is float16 on the GPU and int8
/// on the processor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WhisperCompute {
    Auto,
    Float16,
    Bfloat16,
    Float32,
    Int8Float16,
    Int8Bfloat16,
    Int8Float32,
    Int8,
    Int16,
}

impl WhisperCompute {
    /// As CTranslate2 names it.
    pub fn as_str(self) -> &'static str {
        match self {
            WhisperCompute::Auto => "auto",
            WhisperCompute::Float16 => "float16",
            WhisperCompute::Bfloat16 => "bfloat16",
            WhisperCompute::Float32 => "float32",
            WhisperCompute::Int8Float16 => "int8_float16",
            WhisperCompute::Int8Bfloat16 => "int8_bfloat16",
            WhisperCompute::Int8Float32 => "int8_float32",
            WhisperCompute::Int8 => "int8",
            WhisperCompute::Int16 => "int16",
        }
    }
}

impl Document for DaemonSettings {
    const FILE_NAME: &'static str = "daemon.json";
    const DEFAULTS: &'static str = include_str!("defaults/daemon.jsonc");
    const TITLE: &'static str = "flof daemon settings";
    // The phone's network (D250): "remote" means another host by `ssh`.
    const RENAMED: &'static [(&'static str, &'static str)] = &[("remote", "net")];

    fn absent_on(platform: Platform) -> &'static [&'static str] {
        match platform {
            Platform::Linux | Platform::Windows => &["terminal.option_as_alt", "tray.counts"],
            Platform::MacOs => &[],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D413: the tray's section, and the switch the settings window wrote
    /// before it, both read; an edit goes into whichever the file has.
    #[test]
    fn the_tray_is_a_section_and_the_old_switch_still_reads() {
        let read = |text: &str| serde_json::from_str::<Tray>(text).unwrap();
        assert_eq!(read("false"), Tray::Switch(false));
        assert!(!read("false").visible() && read("false").counts());
        let section = read(r#"{ "visible": true, "counts": false }"#);
        assert!(section.visible() && !section.counts());
        assert!(read(r#"{ "visible": false }"#).counts(), "counts is absent off macOS");
        assert!(serde_json::from_str::<Tray>(r#""yes""#).is_err());

        let none: [String; 0] = [];
        let path = |keys: &[&str]| keys.iter().map(|key| key.to_string()).collect::<Vec<_>>();
        assert_eq!(read("true").edit(&none, TrayKey::Visible, false), (path(&["tray", "visible"]), false.into()));
        let set = ["tray".to_string()];
        assert_eq!(
            read("true").edit(&set, TrayKey::Counts, false),
            (path(&["tray"]), serde_json::json!({ "visible": true, "counts": false })),
            "the switch becomes a section and keeps what it said"
        );
        assert_eq!(
            read("true").edit(&set, TrayKey::Visible, false),
            (path(&["tray"]), serde_json::json!({ "visible": false }))
        );
        let inside = ["tray.visible".to_string()];
        assert_eq!(section.edit(&inside, TrayKey::Counts, true), (path(&["tray", "counts"]), true.into()));
    }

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
