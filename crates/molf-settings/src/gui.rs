//! `settings.json`: what belongs to the person looking at the screen (S13).
//!
//! Every field here has its default in `defaults/settings.jsonc` and nowhere
//! else: there is no `Default` impl to become a second catalogue.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use molf_platform::Platform;

use crate::{
    Document,
    values::{HexColor, PositiveF32},
};

#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct GuiSettings {
    pub appearance: Appearance,
    pub terminal: TerminalLook,
    pub sidebar: Sidebar,
    pub agent: Agent,
    pub microphone: Microphone,
    pub voice: Voice,
    /// Other hosts whose sessions this window shows beside its own, by
    /// the name `ssh` knows them under — a host or an alias of
    /// `~/.ssh/config` (D201). The window reaches each through the system's
    /// `ssh` and starts `molf-server` there.
    pub hosts: Vec<String>,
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
    /// One factor over the whole window: the interface and every terminal's
    /// `font_size` (D159). The zoom keys write it, so it outlives a restart.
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
    /// A selection goes to the clipboard the moment it is made.
    pub copy_on_select: bool,
    /// A program may put text on the clipboard (OSC 52) — how opencode,
    /// tmux and Neovim copy. Never reading it: that is not offered at all.
    pub clipboard_write: bool,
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
    pub images: Images,
}

/// Pictures a program draws in a terminal (kitty graphics, D363), as far
/// as this window goes. Whether the daemon takes them at all is its own
/// (`terminal.images` in daemon.json).
#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct Images {
    /// Off, this window neither asks for pictures nor draws them: "not
    /// here", where the daemon's switch is "nowhere". The program still
    /// draws, and another window shows it.
    pub show: bool,
    /// Megabytes of pictures kept beyond those on the screens shown now,
    /// so that scrolling back or returning to a tab asks the daemon for
    /// nothing; the ones shown longest ago go first.
    pub cache_mb: u32,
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
    pub sound: Sound,
    /// The Dock icon bounces, the taskbar button flashes, while an agent
    /// waits and no window of molf has the focus (D301).
    pub attention: bool,
}

/// Which notifications sound (D301). The desktop owns the sound; molf only
/// says whether to play its default one. `Done` includes `Waiting`, and a
/// turn that failed and a program's notice sound with `Waiting`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Sound {
    Waiting,
    Done,
    Never,
}

/// Whose daemon turns dictation into text (D203).
#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct Voice {
    /// A host by its name in the window — this one's hostname, or a
    /// name from `hosts`; `null` chooses: the host of the session
    /// dictated into when its daemon has voice on, else the first that has.
    pub host: Option<String>,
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
            // Windows has no primary selection either (spec/windows.md).
            Platform::MacOs | Platform::Windows => &["terminal.primary_selection"],
            Platform::Linux => &[],
        }
    }
}
