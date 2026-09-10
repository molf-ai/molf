//! Settings and keymaps: where the files are, what is in them, and the typed
//! sections the rest of the application reads. All of it sits on the crates
//! carried over from research/settings and research/keymap.

use std::path::{Path, PathBuf};

use gpui::App;
use molf_keymap::{Commands, Keymaps, Layer as KeyLayer, Platform};
use molf_model::DockSide;
use molf_settings::{Layer, Settings};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

const DEFAULTS: &str = include_str!("../config/default.json");
const KEYMAP_DEFAULT: &str = include_str!("../keymaps/default.json");
const KEYMAP_LINUX: &str = include_str!("../keymaps/default-linux.json");
const KEYMAP_MACOS: &str = include_str!("../keymaps/default-macos.json");

#[derive(Debug, Clone)]
pub struct Paths {
    pub config_dir: PathBuf,
    pub state_dir: PathBuf,
}

impl Paths {
    /// `--config-dir` / `--state-dir` win; otherwise XDG, otherwise `~`.
    pub fn from_args(args: &[String]) -> Self {
        let value = |name: &str| {
            args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(PathBuf::from)
        };
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
        let config_dir = value("--config-dir").unwrap_or_else(|| {
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".config"))
                .join("molf-plugin-lab")
        });
        let state_dir = value("--state-dir").unwrap_or_else(|| {
            std::env::var_os("XDG_STATE_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".local/state"))
                .join("molf-plugin-lab")
        });
        Self { config_dir, state_dir }
    }

    pub fn settings(&self) -> PathBuf {
        self.config_dir.join("settings.json")
    }

    pub fn keymap(&self) -> PathBuf {
        self.config_dir.join("keymap.json")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct TerminalSettings {
    pub font_family: String,
    pub font_size: f32,
    pub scrollback: usize,
    /// A program instead of the login shell, e.g. `/usr/bin/fish`.
    pub shell: Option<String>,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self { font_family: crate::fonts::MONO_FAMILY.to_string(), font_size: 13.0, scrollback: 10_000, shell: None }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct DockSettings {
    pub projects: DockSide,
    pub git: DockSide,
}

impl Default for DockSettings {
    fn default() -> Self {
        Self { projects: DockSide::Left, git: DockSide::Right }
    }
}

/// `system` follows the desktop (the portal's colour scheme on Linux);
/// `dark` and `light` pin one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    #[default]
    System,
    Dark,
    Light,
}

/// The widget library's model: one light theme, one dark theme, and a mode
/// that picks between them — `system` following the desktop.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct AppearanceSettings {
    pub mode: ThemeChoice,
    pub light: String,
    pub dark: String,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self { mode: ThemeChoice::System, light: "Default Light".into(), dark: "Default Dark".into() }
    }
}

/// Where the terminal's live title (OSC 0/2) is allowed to show. Never in
/// the list or on the tab — that is what D21 rules out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "lowercase")]
pub enum LiveTitle {
    Never,
    #[default]
    Tooltip,
}

/// The knobs of the projects list (D20, D21). Every automatic move of the
/// list has one, so a person who dislikes it can switch it off rather than
/// fight it.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ProjectsSettings {
    /// An agent started in another project moves the session's home there.
    pub move_on_agent_start: bool,
    /// The first prompt of an agent run names a session that has no name.
    pub names_from_prompt: bool,
    pub live_title: LiveTitle,
    /// How long the cwd must sit in another project before the session is
    /// marked as being elsewhere.
    pub elsewhere_after_seconds: f64,
}

impl Default for ProjectsSettings {
    fn default() -> Self {
        Self { move_on_agent_start: true, names_from_prompt: true, live_title: LiveTitle::Tooltip, elsewhere_after_seconds: 5.0 }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub terminal: TerminalSettings,
    pub docks: DockSettings,
    pub appearance: AppearanceSettings,
    pub projects: ProjectsSettings,
    pub problems: Vec<String>,
}

pub fn load(paths: &Paths) -> Config {
    let user = std::fs::read_to_string(paths.settings()).unwrap_or_default();
    let mut settings = Settings::load(&[(Layer::Default, DEFAULTS), (Layer::User, user.as_str())]);
    let terminal: TerminalSettings = settings.section("terminal");
    let docks: DockSettings = settings.section("docks");
    let appearance: AppearanceSettings = settings.section("appearance");
    let projects: ProjectsSettings = settings.section("projects");
    let problems = settings.problems().iter().map(|p| p.to_string()).collect();
    Config { terminal, docks, appearance, projects, problems }
}

/// One value into the user's file, edited in place so their comments survive
/// (research/settings, `edit.rs`).
pub fn write_setting(paths: &Paths, path: &str, value: serde_json::Value) -> anyhow::Result<()> {
    let file = paths.settings();
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    let updated = molf_settings::edit::set(&text, path, value)?;
    std::fs::create_dir_all(paths.config_dir.as_path())?;
    std::fs::write(&file, updated)?;
    Ok(())
}

/// Bind the keys: shipped defaults, the platform's, the user's. Returns the
/// problems, each with a line, for the status bar.
pub fn apply_keymap(cx: &mut App, paths: &Paths) -> Vec<String> {
    let commands = Commands::from_app(cx);
    let user = std::fs::read_to_string(paths.keymap()).unwrap_or_default();
    let platform = match Platform::current() {
        Platform::Macos => KEYMAP_MACOS,
        _ => KEYMAP_LINUX,
    };
    // A missing user file is not a broken one: it simply contributes nothing.
    let mut layers = vec![(KeyLayer::Default, KEYMAP_DEFAULT), (KeyLayer::Platform, platform)];
    if !user.trim().is_empty() {
        layers.push((KeyLayer::User, user.as_str()));
    }
    let keymaps = Keymaps::apply(cx, &commands, &layers);
    keymaps.problems.iter().map(|p| format!("keymap {p}")).collect()
}

pub fn ensure_dir(path: &Path) {
    let _ = std::fs::create_dir_all(path);
}
