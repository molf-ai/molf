//! `settings.json`: what belongs to the person looking at the screen (S13).
//!
//! Every field here has its default in `defaults/settings.jsonc` and nowhere
//! else: there is no `Default` impl to become a second catalogue.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use molf_platform::Platform;

use crate::{
    Document,
    values::{GhosttyTheme, HexColor, PositiveF32},
};

#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct GuiSettings {
    pub appearance: Appearance,
    pub terminal: TerminalLook,
    pub sidebar: Sidebar,
    pub agent: Agent,
    pub microphone: Microphone,
}

#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct Appearance {
    pub mode: Mode,
    /// `system`, or a language tag such as `de` or `pt-BR`. A tag nobody
    /// translated falls back to English by itself (D11), so any string is
    /// valid here.
    pub language: String,
    /// Name of the built-in theme used in light mode.
    pub light: String,
    /// Name of the built-in theme used in dark mode.
    pub dark: String,
    pub custom: Option<GhosttyTheme>,
    /// One factor over the whole window: the interface and every terminal's
    /// `font_size` (D192). The zoom keys write it, so it outlives a restart.
    pub zoom: PositiveF32,
}

/// The enums are also `Serialize`: the settings window writes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    System,
    Light,
    Dark,
}

/// The half of the terminal section that is about looking at a terminal. The
/// other half — shell, scrollback — belongs to the daemon (`TerminalService`).
#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct TerminalLook {
    pub font_family: String,
    pub font_size: PositiveF32,
    pub confirm_multiline_paste: bool,
    /// Closing the tab of a terminal a program still runs in asks first
    /// (D115); off, the tab closes and the program ends.
    pub confirm_close: bool,
    /// A selection goes to the clipboard the moment it is made.
    pub copy_on_select: bool,
    /// Linux only. Absent on macOS, where there is no primary selection to
    /// switch off; absent reads as `false`.
    #[serde(default)]
    pub primary_selection: bool,
    pub bell: Bell,
    /// `null` derives the sixteen ANSI colours from the theme. One array
    /// rather than sixteen keys, and rejected whole: fifteen colours of the
    /// person's and one of the theme's is a palette nobody chose.
    pub palette: Option<[HexColor; 16]>,
    pub cursor: Cursor,
    #[serde(default)]
    pub renderer: Option<Renderer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Renderer {
    Ghostty,
    Molf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Bell {
    Visual,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Cursor {
    Block,
    Bar,
    Underline,
}

/// The session list beside the layout (W10). Its width and whether it is
/// open are window state in `windows.json`, not settings.
#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct Sidebar {
    pub side: Side,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct Agent {
    pub notify: Notify,
    /// One agent told apart from the rest (S11): its CLI's name, and
    /// `null` for "the same as `notify`".
    pub per_agent: std::collections::BTreeMap<String, Option<Notify>>,
    pub sound: Sound,
}

impl Agent {
    /// What notifies for this agent: its own choice, else the common one.
    pub fn notify_for(&self, agent: Option<&str>) -> Notify {
        agent.and_then(|name| self.per_agent.get(name).copied().flatten()).unwrap_or(self.notify)
    }
}

/// What a notification sounds like. The desktop owns the sounds; molf only
/// says whether to play its default one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Sound {
    System,
    None,
}

/// The input this window records dictation from (V3).
#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct Microphone {
    /// A device by the name the sound system gives it; `null` follows the
    /// system's default input as it changes. A device that is not there
    /// falls back to the default.
    pub device: Option<String>,
}

/// `Done` includes `Waiting` (S11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Notify {
    Waiting,
    Done,
    Never,
}

impl Document for GuiSettings {
    const FILE_NAME: &'static str = "settings.json";
    const DEFAULTS: &'static str = include_str!("defaults/settings.jsonc");
    const TITLE: &'static str = "molf settings";

    fn absent_on(platform: Platform) -> &'static [&'static str] {
        match platform {
            Platform::MacOs => &["terminal.primary_selection"],
            Platform::Linux => &["terminal.renderer"],
        }
    }
}
