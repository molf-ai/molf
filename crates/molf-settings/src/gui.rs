//! `settings.json`: what belongs to the person looking at the screen (S13).
//!
//! Every field here has its default in `defaults/settings.jsonc` and nowhere
//! else. `Default` below is the emergency line of S2 — used only if settling
//! the layers fails in a way the loader did not foresee — and a test holds it
//! equal to the embedded document so it cannot become a second catalogue.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Document, Platform, Rule};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GuiSettings {
    pub appearance: Appearance,
    pub terminal: TerminalLook,
    pub viewer: Viewer,
    pub files: Files,
    pub docks: Docks,
    pub agent: Agent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    System,
    Light,
    Dark,
}

/// The half of the terminal section that is about looking at a terminal. The
/// other half — shell, scrollback — belongs to the daemon (`TerminalService`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TerminalLook {
    pub font_family: String,
    #[schemars(extend("exclusiveMinimum" = 0))]
    pub font_size: f32,
    pub confirm_multiline_paste: bool,
    /// Linux only. Absent on macOS, where there is no primary selection to
    /// switch off; absent reads as `false`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub primary_selection: bool,
    pub bell: Bell,
    /// `null` derives the sixteen ANSI colours from the theme.
    #[schemars(length(equal = 16), inner(regex(pattern = "^#[0-9a-fA-F]{6}$")))]
    pub palette: Option<Vec<String>>,
    pub cursor: Cursor,
}

fn is_false(value: &bool) -> bool {
    !*value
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Viewer {
    pub font_family: String,
    #[schemars(extend("exclusiveMinimum" = 0))]
    pub font_size: f32,
    pub wrap: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Files {
    pub icons: bool,
    pub show_hidden: bool,
}

/// Which dock a panel lives in. A preference; the dock's width and whether it
/// is open are window state (ST5), not settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Docks {
    pub projects: DockSide,
    pub files: DockSide,
    pub git: DockSide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DockSide {
    Left,
    Right,
    Bottom,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Agent {
    pub notify: Notify,
}

/// `Done` includes `Waiting` (P33).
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
            Platform::Linux => &[],
        }
    }

    fn rules() -> &'static [Rule<Self>] {
        &[
            Rule {
                keys: &["terminal.font_size"],
                check: |settings| positive_size(settings.terminal.font_size),
            },
            Rule {
                keys: &["viewer.font_size"],
                check: |settings| positive_size(settings.viewer.font_size),
            },
            // One key, but a dependent set all the same: fifteen colours of
            // the person's and one of the theme's is a palette nobody chose,
            // so one bad entry rejects the sixteen together.
            Rule {
                keys: &["terminal.palette"],
                check: |settings| palette(&settings.terminal.palette),
            },
        ]
    }
}

fn positive_size(size: f32) -> Result<(), String> {
    if size.is_finite() && size > 0.0 {
        Ok(())
    } else {
        Err(format!("a font size is a positive number, not {size}"))
    }
}

fn palette(palette: &Option<Vec<String>>) -> Result<(), String> {
    let Some(colors) = palette else { return Ok(()) };
    if colors.len() != 16 {
        return Err(format!(
            "a palette is exactly 16 colours, not {}",
            colors.len()
        ));
    }
    for (index, color) in colors.iter().enumerate() {
        let hex = color.strip_prefix('#').unwrap_or("");
        if hex.len() != 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(format!(
                "colour {index} of the palette is `{color}`, expected `#rrggbb`"
            ));
        }
    }
    Ok(())
}

impl Default for GuiSettings {
    fn default() -> Self {
        Self {
            appearance: Appearance {
                mode: Mode::System,
                language: "system".to_string(),
                light: "Default Light".to_string(),
                dark: "Default Dark".to_string(),
            },
            terminal: TerminalLook {
                font_family: "Lilex".to_string(),
                font_size: 13.0,
                confirm_multiline_paste: true,
                primary_selection: cfg!(not(target_os = "macos")),
                bell: Bell::Visual,
                palette: None,
                cursor: Cursor::Block,
            },
            viewer: Viewer {
                font_family: "Lilex".to_string(),
                font_size: 13.0,
                wrap: false,
            },
            files: Files {
                icons: true,
                show_hidden: true,
            },
            docks: Docks {
                projects: DockSide::Left,
                files: DockSide::Left,
                git: DockSide::Right,
            },
            agent: Agent {
                notify: Notify::Done,
            },
        }
    }
}
