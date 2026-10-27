//! `settings.json`: what belongs to the person looking at the screen (S13).
//!
//! Every field here has its default in `defaults/settings.jsonc` and nowhere
//! else: there is no `Default` impl to become a second catalogue.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use molf_platform::Platform;

use crate::{
    Document,
    values::{HexColor, Opacity, PositiveF32, Volume},
};

#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct GuiSettings {
    pub appearance: Appearance,
    pub window: WindowLook,
    pub terminal: TerminalLook,
    pub sidebar: Sidebar,
    pub agent: Agent,
    pub openrouter: OpenRouter,
    pub ports: Ports,
    pub microphone: Microphone,
    pub voice: Voice,
    /// Other hosts whose sessions this window shows beside its own, by
    /// the name `ssh` knows them under — a host or an alias of
    /// `~/.ssh/config` (D201). The window reaches each through the system's
    /// `ssh` and starts `molf-server` there.
    pub hosts: Vec<String>,
    /// Folders the session list groups sessions under (S12), in the order
    /// the list shows them.
    pub projects: Vec<Project>,
}

/// A named folder on one host (S12, D290). A session is filed under the
/// project whose folder holds its working directory — the deepest one when
/// several do. Unknown fields are left alone rather than refused: a newer
/// flof may write more, and refusing would drop the whole list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Project {
    pub name: String,
    /// A host by its name in the window — one of `hosts`, or this
    /// machine's hostname; absent or `null` is this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// The folder, absolute on that host; `~` is that host's home.
    pub path: String,
    /// More folders of the same project: its git worktrees beside it. One
    /// ending in `*` takes every folder whose path starts with the rest —
    /// `~/src/app-*` for worktrees made later.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worktrees: Vec<String>,
    /// The colour of its mark in the list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<HexColor>,
    /// Its mark: a Lucide icon by its name on lucide.dev, `sparkles`,
    /// `wand-sparkles`; a website's favicon by its domain,
    /// `favicon:goloveai.com`; or an image by its address,
    /// `url:https://example.com/logo.png` — fetched once and kept. Absent, a
    /// name not shipped, or an image not fetched (yet) is the name's first
    /// letter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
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

/// How much of the desktop shows through the window (D287). Not part of a
/// theme: the same see-through window suits every palette, and a theme
/// file is the widget library's, which knows nothing of it.
#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct WindowLook {
    /// 1 is an opaque window; below it the window's surfaces let the desktop
    /// through, a terminal's own default background included. Text and the
    /// colours a program paints stay opaque.
    pub opacity: Opacity,
    /// What shows through is blurred, where the desktop can blur it.
    pub blur: bool,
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
    /// A paste of several lines asks first: in a shell each line runs as a
    /// command (T5). Not while the program has bracketed paste on, where
    /// none does. "Don't ask again" in the question turns it off (D450).
    pub confirm_multiline_paste: bool,
    /// Closing the tab of a terminal a program still runs in asks first
    /// (D115); off, the tab closes and the program ends. "Don't ask again"
    /// in the question turns it off (D444).
    pub confirm_close: bool,
    /// Stop in the session list asks first when an agent runs in the
    /// session (S2); off, it stops at once. "Don't ask again" in the
    /// question turns it off (D444).
    pub confirm_stop: bool,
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
    /// How many past conversations of an agent each project offers to
    /// resume under its sessions while no agent works in it (S13, D392:
    /// its head's menu has them all); 0 shows none.
    pub conversations: u8,
    /// How many days of nothing committed or touched make a worktree whose
    /// branch is not merged old enough to clean up (D352); 0 offers only
    /// merged ones, asks the hosts nothing ahead of a look, and shows no
    /// "N old" on a project's head.
    pub stale_days: u16,
    /// What a window shows of the sessions (W13): `projects` — the tabs
    /// of one folder of the list at a time, each with its own splits, a
    /// click on a project's head or row going to it; `off` — every tab in
    /// one tree, as before.
    pub workspaces: Workspaces,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Workspaces {
    Projects,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    Right,
}

/// The ports sessions listen on, as their rows show them (D330, D331).
#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct Ports {
    /// Forward a port of another host here as soon as a session there
    /// listens on it, without a click, so `localhost:<port>` opens it here
    /// (D447); the browser still waits for a click. Off, the first click
    /// on the port forwards it.
    pub auto: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct Agent {
    pub notify: Notify,
    /// What plays with a note, one sound per thing an agent asks (D380).
    pub sounds: Sounds,
    /// How loud flof's own sounds play — the named ones and files; the
    /// desktop's own plays as loud as the desktop says.
    pub volume: Volume,
    /// The command line that starts the agent wherever flof starts one for
    /// the person — a new agent, a new worktree, a conversation resumed
    /// (which adds `--resume <id>` to it) — typed into the shell of a new
    /// terminal on the host, so the shell's `PATH` finds it (D318). Empty
    /// opens a plain terminal instead. By default Claude Code that asks
    /// nothing before a tool (D445).
    pub command: String,
    /// The command line of "Codex" in the "+" menu and of
    /// `workspace::NewCodex`, typed the same way (D445). Empty takes Codex
    /// out of the menu.
    pub codex_command: String,
    /// The tab bar's and a project head's "+" open the menu of Claude
    /// Code, Codex, DeepSeek on a host with OpenRouter's key, the
    /// `programs` and a terminal (D445, D459); off, "+" opens a terminal at
    /// once, as before the menu — with both command lines and their keys
    /// kept, which emptying them would not. On, a menu of a terminal alone
    /// is none either: "+" is that terminal.
    pub plus_menu: bool,
    /// More programs in the "+" menu, after Codex and DeepSeek (D459): each
    /// starts a terminal and types its command line there, as Codex's is.
    pub programs: Vec<Program>,
    /// What the "+" leaves out (D460), ticked off in the chooser a right
    /// click on a "+" opens, or its menu's last item: `"agent"`, `"codex"`,
    /// `"deepseek"`, or `"program:<label>"` for one of `programs`. The
    /// empty island leaves them out too; the keys keep working — hiding is
    /// the menu's, not the command's. A word that names nothing is left
    /// alone, so a program renamed comes back until it is hidden again.
    pub plus_hidden: Vec<String>,
}

/// One more entry of the "+" menu (D459). Unknown fields are left alone
/// rather than refused, as a project's are.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Program {
    /// What the menu says: the person's word, shown as written.
    pub label: String,
    /// What is typed into the new terminal's shell; its `PATH` finds it.
    pub command: String,
}

/// Claude Code on OpenRouter's models (D459): what the "+" menu's DeepSeek
/// offers on a host whose OpenRouter key is connected. The key is the
/// host's (Settings → Integrations); the models are this window's.
#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct OpenRouter {
    /// Model ids as OpenRouter names them, in the menu's order:
    /// `deepseek/deepseek-v3.2`, or `~deepseek/deepseek-pro-latest` for
    /// the vendor's latest of a kind. Each one is every tier of Claude
    /// Code's in the session it starts. Empty: no DeepSeek in the menu.
    pub models: Vec<String>,
    /// The model of Claude Code's small, quick requests — titles,
    /// summaries — in every session started from the menu.
    pub small_model: String,
}

/// The sound of each note an agent's request makes (S11, D380): a turn
/// finished, an answer wanted. Two, because which one it is matters more
/// than that something happened, and an ear tells them apart before an eye
/// finds the note.
#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct Sounds {
    pub done: Sound,
    pub waiting: Sound,
}

/// One sound, written as one string: `"none"`, `"system"` — the
/// desktop's own notification sound —, a sound of the system's by its name
/// (`"Glass"`: a file in `~/Library/Sounds` or `/System/Library/Sounds` on
/// a Mac, in the freedesktop sound theme on Linux), or an audio file by its
/// path. A name has no `/` in it and a path has one, so the two cannot be
/// taken for each other; a path starts at `/` or at `~`, as the file it
/// names must be the same whatever directory flof was started in.
///
/// Whether the file is there is not this type's to say: a sound on a disk
/// not mounted yet is still the person's choice. It is looked up when it
/// plays, and the desktop's own sound stands in for one that is gone.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub enum Sound {
    None,
    System,
    Named(String),
    File(String),
}

impl Sound {
    /// Audio files flof takes, by extension, on any system: what one
    /// system's player cannot decode is found out when it plays.
    pub const EXTENSIONS: &'static [&'static str] =
        &["aiff", "aif", "aifc", "caf", "wav", "mp3", "m4a", "flac", "ogg", "oga"];

    pub fn as_str(&self) -> &str {
        match self {
            Sound::None => "none",
            Sound::System => "system",
            Sound::Named(text) | Sound::File(text) => text,
        }
    }

    /// Whether `path` ends in one of [`Sound::EXTENSIONS`], in any case.
    pub fn is_audio(path: &str) -> bool {
        std::path::Path::new(path)
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| Self::EXTENSIONS.iter().any(|known| extension.eq_ignore_ascii_case(known)))
    }
}

impl TryFrom<String> for Sound {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let path_like = text.contains(['/', '\\']) || text.starts_with('~');
        match text.as_str() {
            "" => Err("an empty sound: \"none\" is silence".into()),
            "none" => Ok(Sound::None),
            "system" => Ok(Sound::System),
            _ if !path_like => Ok(Sound::Named(text)),
            _ if !(std::path::Path::new(&text).is_absolute() || text.starts_with("~/")) => {
                Err(format!("`{text}` is a path from nowhere: start it at / or at ~/"))
            }
            _ if !Self::is_audio(&text) => {
                Err(format!("`{text}` is not an audio file: .{}", Self::EXTENSIONS.join(", .")))
            }
            _ => Ok(Sound::File(text)),
        }
    }
}

/// Written the way it is read: the settings window writes the choice back.
impl Serialize for Sound {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl JsonSchema for Sound {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Sound".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "minLength": 1,
            "examples": ["none", "system", "Glass", "~/Sounds/done.wav"]
        })
    }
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
    const TITLE: &'static str = "flof settings";

    fn absent_on(platform: Platform) -> &'static [&'static str] {
        match platform {
            // Windows has no primary selection either (plan/windows.md).
            Platform::MacOs | Platform::Windows => &["terminal.primary_selection"],
            Platform::Linux => &[],
        }
    }

    /// `agent.sound` — `"system"` or `"none"` for every note — was one
    /// sound before there were two (D381): it is read as both, unless the
    /// file says one of them itself. A person who silenced flof stays
    /// silenced by a new build.
    fn migrate(user: &mut serde_json::Value) {
        let Some(agent) = user.get_mut("agent").and_then(serde_json::Value::as_object_mut) else { return };
        let Some(old) = agent.get("sound").cloned() else { return };
        agent.retain(|key, _| key != "sound");
        let sounds = agent.entry("sounds").or_insert_with(|| serde_json::json!({}));
        // A `sounds` that is not an object is the person's mistake, said
        // as such by the type; the old key does not paper over it.
        if let Some(sounds) = sounds.as_object_mut() {
            for event in ["done", "waiting"] {
                sounds.entry(event).or_insert_with(|| old.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn sound(text: &str) -> Result<Sound, String> {
        Sound::try_from(text.to_string())
    }

    #[test]
    fn a_sound_is_none_system_a_name_or_an_audio_file() {
        assert_eq!(sound("none"), Ok(Sound::None));
        assert_eq!(sound("system"), Ok(Sound::System));
        assert_eq!(sound("Glass"), Ok(Sound::Named("Glass".into())));
        assert_eq!(sound("message-new-instant"), Ok(Sound::Named("message-new-instant".into())));
        assert_eq!(sound("~/Sounds/peon.WAV"), Ok(Sound::File("~/Sounds/peon.WAV".into())));
        let absolute = if cfg!(windows) { r"C:\Sounds\Hero.aiff" } else { "/System/Library/Sounds/Hero.aiff" };
        assert_eq!(sound(absolute), Ok(Sound::File(absolute.into())));
        #[cfg(windows)]
        assert!(sound("/System/Library/Sounds/Hero.aiff").is_err(), "a Windows absolute path needs a drive or share");
        for bad in ["", "Sounds/peon.wav", "~peon.wav", "~/notes.txt", "~/no-extension", "~"] {
            assert!(sound(bad).is_err(), "{bad:?}");
        }
        // Written back as it was read.
        let written = serde_json::to_value(sound("~/Sounds/peon.wav").unwrap()).unwrap();
        assert_eq!(written, json!("~/Sounds/peon.wav"));
        assert_eq!(serde_json::to_value(Sound::System).unwrap(), json!("system"));
    }

    #[test]
    fn the_one_old_sound_is_read_as_both() {
        let mut user = json!({ "agent": { "notify": "waiting", "sound": "none" } });
        GuiSettings::migrate(&mut user);
        assert_eq!(user, json!({ "agent": { "notify": "waiting", "sounds": { "done": "none", "waiting": "none" } } }));

        // What the file says of the new keys stands.
        let mut user = json!({ "agent": { "sound": "system", "sounds": { "done": "Hero" } } });
        GuiSettings::migrate(&mut user);
        assert_eq!(user, json!({ "agent": { "sounds": { "done": "Hero", "waiting": "system" } } }));

        // Nothing old, nothing moved.
        let mut user = json!({ "agent": { "sounds": { "done": "Hero" } }, "hosts": [] });
        let before = user.clone();
        GuiSettings::migrate(&mut user);
        assert_eq!(user, before);
    }
}
