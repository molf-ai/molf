//! Every command of the first version, declared once (C10).
//!
//! One declaration gives a command its identifier, the catalogue key of its
//! name, the shape of its arguments and — with the `gpui` feature — the action
//! type the window dispatches. The schema of `keymap.json`, the palette and
//! the keymap window are all built from `COMMANDS`, so a command cannot exist
//! without a name a person can read, and a name cannot be derived from an
//! identifier (L4, rule 2): there is no place left to derive it in.
//!
//! The names themselves are not here. This crate carries catalogue *keys*; the
//! English lives in the window's `.ftl`, and the catalogue gate checks that
//! every key below has a message (`label_keys`).

use molf_settings::problem::ArgumentError;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

/// One command as the keymap, the palette and the keymap window see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandSpec {
    /// `workspace::SplitRight` — what a person writes in `keymap.json`.
    pub id: &'static str,
    pub label: Label,
    pub args: Args,
    /// Where the command means something: the context a new binding for it is
    /// offered in, and the "When" of a command that has no key yet. `None` is
    /// everywhere.
    pub context: Option<&'static str>,
    /// Whether the palette lists it. Commands that need an identifier only a
    /// menu knows (a session, a project, a tab) and commands that only make
    /// sense from a key (moving a cursor in a list) are not offered there.
    pub palette: bool,
    /// What must be there for the command to do anything. The palette shows
    /// a command without it dimmed, with the reason.
    pub requires: &'static [Need],
}

/// Something a command cannot run without, beyond its context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    /// A terminal in the window to act on.
    Terminal,
    /// A tab in the window to act on.
    Tab,
    /// A connection to the daemon: the command starts a shell.
    Daemon,
    /// Voice input turned on in the daemon's settings (V8).
    Voice,
    /// A paste service connected on the host the command acts on (D400).
    /// The palette does not list a command that needs it while none is,
    /// rather than dimming it: an integration not wanted is not a reason
    /// to see its commands.
    Paste,
}

/// The catalogue key of a command's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Label {
    /// One message. If the command takes arguments, the message may use them
    /// as slots under the argument names (`{ $n }`, `{ $name }`).
    Key(&'static str),
    /// One whole message per value of an enumerated argument — "Focus pane to
    /// the left" is a different sentence from "Focus pane above", not the same
    /// one with a word swapped in (L4, rule 3).
    ByVariant { field: &'static str, keys: &'static [(&'static str, &'static str)] },
}

impl Label {
    /// Every message the label may show: the catalogue gate's question.
    pub fn keys(&self) -> Vec<&'static str> {
        match self {
            Label::Key(key) => vec![key],
            Label::ByVariant { keys, .. } => keys.iter().map(|(_, key)| *key).collect(),
        }
    }
}

/// A command together with arguments it can be run with as is.
#[derive(Debug, Clone, PartialEq)]
pub struct Invocation {
    pub args: Option<Value>,
    pub label: &'static str,
}

impl CommandSpec {
    /// The ways to run this command that can be listed ahead of time: itself
    /// if it takes nothing, one per value if its label is per value. Empty for
    /// a command whose argument only the moment knows — a tab number, a theme
    /// name, a session — which the palette and the keymap window list from
    /// what exists (themes) or from what is bound (`alt-3`).
    pub fn invocations(&self) -> Vec<Invocation> {
        match (&self.label, &self.args) {
            (Label::Key(label), Args::None) => vec![Invocation { args: None, label }],
            (Label::Key(_), _) => Vec::new(),
            (Label::ByVariant { field, keys }, _) => keys
                .iter()
                .map(|(variant, label)| Invocation { args: Some(serde_json::json!({ *field: variant })), label })
                .collect(),
        }
    }
}

/// What a command takes. In the file, a command with arguments is written as
/// `[id, argument]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Args {
    None,
    /// A bare value: `["workspace::ActivateTab", 3]`. The name is the slot the
    /// value goes into in the label.
    Value(&'static str, ArgType),
    /// An object: `["workspace::FocusPane", { "dir": "left" }]`.
    Fields(&'static [(&'static str, ArgType)]),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgType {
    /// A non-negative integer.
    Number,
    String,
    Choice(&'static [&'static str]),
}

/// A Rust type that can be a command argument, tied to how the registry
/// describes it — so the action type and its schema come from one spelling.
pub trait Argument {
    const TYPE: ArgType;
}

impl Argument for u64 {
    const TYPE: ArgType = ArgType::Number;
}

impl Argument for String {
    const TYPE: ArgType = ArgType::String;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Argument for Direction {
    const TYPE: ArgType = ArgType::Choice(&["up", "down", "left", "right"]);
}

macro_rules! args {
    (()) => { Args::None };
    (($slot:ident : $kind:ty)) => { Args::Value(stringify!($slot), <$kind as Argument>::TYPE) };
    ({ $($field:ident : $kind:ty),+ }) => {
        Args::Fields(&[$((stringify!($field), <$kind as Argument>::TYPE)),+])
    };
}

macro_rules! label {
    ($key:literal) => { Label::Key($key) };
    ([$field:ident : $($variant:literal => $key:literal),+ $(,)?]) => {
        Label::ByVariant { field: stringify!($field), keys: &[$(($variant, $key)),+] }
    };
}

macro_rules! context {
    () => {
        None
    };
    ($context:literal) => {
        Some($context)
    };
}

macro_rules! palette {
    () => {
        true
    };
    (hidden) => {
        false
    };
}

#[cfg(feature = "gpui")]
macro_rules! action {
    ($namespace:ident, $(#[$meta:meta])* $name:ident ()) => {
        gpui_kit::actions!($namespace, [$(#[$meta])* $name]);
    };
    ($namespace:ident, $(#[$meta:meta])* $name:ident ($slot:ident : $kind:ty)) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, serde::Deserialize, schemars::JsonSchema, gpui_kit::Action)]
        #[action(namespace = $namespace)]
        pub struct $name(pub $kind);
    };
    ($namespace:ident, $(#[$meta:meta])* $name:ident { $($field:ident : $kind:ty),+ }) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, serde::Deserialize, schemars::JsonSchema, gpui_kit::Action)]
        #[action(namespace = $namespace)]
        #[serde(deny_unknown_fields)]
        pub struct $name { $(pub $field: $kind),+ }
    };
}

/// `Name shape [in "Context"] [needs [Need, …]] [, hidden] => label;` — see
/// the module docs.
macro_rules! commands {
    ($(
        $namespace:ident {
            $(
                $(#[$meta:meta])*
                $name:ident $shape:tt $(in $context:literal)? $(needs [$($need:ident),+])? $(, $flag:ident)? => $label:tt;
            )*
        }
    )*) => {
        /// Every command of the first version, in the order of K10.
        pub const COMMANDS: &[CommandSpec] = &[
            $($(
                CommandSpec {
                    id: concat!(stringify!($namespace), "::", stringify!($name)),
                    label: label!($label),
                    args: args!($shape),
                    context: context!($($context)?),
                    palette: palette!($($flag)?),
                    requires: &[$($(Need::$need),+)?],
                },
            )*)*
        ];

        /// The GPUI action types, one module per namespace:
        /// `actions::workspace::SplitRight`.
        #[cfg(feature = "gpui")]
        pub mod actions {
            $(
                pub mod $namespace {
                    #[allow(unused_imports)]
                    use crate::registry::Direction;
                    $( action!($namespace, $(#[$meta])* $name $shape); )*
                }
            )*
        }
    };
}

commands! {
    workspace {
        /// A new terminal in the active group, in the active tab's folder
        /// (S5).
        NewTerminal () needs [Daemon] => "cmd-workspace-new-terminal";
        /// A new terminal running `agent.command` (D318) where the session
        /// in front works — the top of its worktree — on its host.
        NewAgent () needs [Daemon] => "cmd-workspace-new-agent";
        /// The same with `agent.codex_command` (D445): "Codex" of the "+"
        /// menu.
        NewCodex () needs [Daemon] => "cmd-workspace-new-codex";
        /// The sheet for a new git worktree of a project, made on its host,
        /// with an agent in it (D315).
        NewWorktree () needs [Daemon] => "cmd-workspace-new-worktree";
        /// A new terminal in the active group on a host chosen from the
        /// window's (spec/remote.md RM12), in its home.
        NewSessionOn () => "cmd-workspace-new-session-on";
        /// Another host into the window, chosen from `~/.ssh/config` or
        /// typed: its name joins `hosts` in `settings.json`.
        ConnectHost () => "cmd-workspace-connect-host";
        /// Another host out of the window: its name leaves `hosts`,
        /// its sessions run on there (D211).
        DisconnectHost () => "cmd-workspace-disconnect-host";
        /// Close the active tab: a pinned session's is hidden and lives on in
        /// the list; any other session ends, with a question when a program
        /// is running in it (D115).
        CloseTab () needs [Tab] => "cmd-workspace-close-tab";
        CancelDrag () in "Dragging", hidden => "cmd-workspace-cancel-drag";
        SplitRight () needs [Daemon] => "cmd-workspace-split-right";
        SplitDown () needs [Daemon] => "cmd-workspace-split-down";
        /// Take the active tab into a new window; from a window with one tab,
        /// give it back to where it was taken from (W11).
        DetachTab () needs [Tab] => "cmd-workspace-detach-tab";
        /// The active tab into window number `window` (W11).
        MoveTabToWindow { window: u64 } needs [Tab] => "cmd-workspace-move-tab-to-window";
        NextTab () needs [Tab] => "cmd-workspace-next-tab";
        PreviousTab () needs [Tab] => "cmd-workspace-previous-tab";
        MoveTabLeft () needs [Tab] => "cmd-workspace-move-tab-left";
        MoveTabRight () needs [Tab] => "cmd-workspace-move-tab-right";
        /// Counted from 1; nine is the last tab, however many there are.
        ActivateTab (n: u64), hidden => "cmd-workspace-activate-tab";
        /// By geometry, not by the layout tree (W11).
        FocusPane { dir: Direction } => [dir:
            "up" => "cmd-workspace-focus-pane-up",
            "down" => "cmd-workspace-focus-pane-down",
            "left" => "cmd-workspace-focus-pane-left",
            "right" => "cmd-workspace-focus-pane-right",
        ];
        MoveTabToPane { dir: Direction } needs [Tab] => [dir:
            "up" => "cmd-workspace-move-tab-to-pane-up",
            "down" => "cmd-workspace-move-tab-to-pane-down",
            "left" => "cmd-workspace-move-tab-to-pane-left",
            "right" => "cmd-workspace-move-tab-to-pane-right",
        ];
        ToggleSidebar () => "cmd-workspace-toggle-sidebar";
        /// The Changes panel at the window's right edge: the repository of
        /// the session in front (D300).
        ToggleChanges () => "cmd-workspace-toggle-changes";
        /// Into the session list, opening it if hidden (W10, S2).
        FocusSidebar () => "cmd-workspace-focus-sidebar";
        CommandPalette () => "cmd-workspace-command-palette";
        SwitchSession () => "cmd-workspace-switch-session";
        /// A project of the list chosen by name: the window shows its tabs
        /// (W13).
        SwitchProject () => "cmd-workspace-switch-project";
        /// The next folder of the list that has sessions or tabs here, and
        /// the one before (W13).
        NextProject () => "cmd-workspace-next-project";
        PreviousProject () => "cmd-workspace-previous-project";
        NewWindow () needs [Daemon] => "cmd-workspace-new-window";
        /// Close the windows; the sessions live on in the daemon (W9).
        Quit () => "cmd-workspace-quit";
        QuitAndStopSessions () => "cmd-workspace-quit-and-stop-sessions";
    }

    sessions {
        SelectNext () in "SessionList", hidden => "cmd-sessions-select-next";
        SelectPrevious () in "SessionList", hidden => "cmd-sessions-select-previous";
        Show () in "SessionList", hidden => "cmd-sessions-show";
        /// The `n`-th row of the list, counted from 1 in the list's own order
        /// (S3), shown as a click on it would.
        ShowNth (n: u64), hidden => "cmd-sessions-show-nth";
        Rename () in "SessionList", hidden => "cmd-sessions-rename";
        ResetName () in "SessionList", hidden => "cmd-sessions-reset-name";
        OpenInNewWindow () in "SessionList", hidden => "cmd-sessions-open-in-new-window";
        Stop () in "SessionList", hidden => "cmd-sessions-stop";
        /// The row under the list's cursor, or else the active tab's session
        /// (D115). No key by default: the menu and the palette.
        TogglePin () needs [Terminal], hidden => "cmd-sessions-toggle-pin";
        LeaveList () in "SessionList", hidden => "cmd-sessions-leave-list";
    }

    projects {
        /// A folder on one of the window's hosts as a project: the list
        /// groups the sessions in it under its name (S12, D290).
        Add () => "cmd-projects-add";
        /// Another folder of a project — a git worktree beside it.
        AddFolder () => "cmd-projects-add-folder";
        /// A project out of `projects`; its sessions run on, under "Other".
        Remove () => "cmd-projects-remove";
    }

    switcher {
        /// The chosen session into this window, rather than shown where it
        /// is (S6).
        ShowHere () in "SessionSwitcher", hidden => "cmd-switcher-show-here";
    }

    terminal {
        /// Give a key back to the program in the terminal: bound in `Terminal`,
        /// it sends the named keystroke to the pty instead of letting the
        /// application — or the widget library — have it (C8).
        SendKeystroke (keystroke: String) in "Terminal" needs [Terminal], hidden => "cmd-terminal-send-keystroke";
        Copy () in "Terminal" needs [Terminal] => "cmd-terminal-copy";
        Paste () in "Terminal" needs [Terminal] => "cmd-terminal-paste";
        Find () in "Terminal" needs [Terminal] => "cmd-terminal-find";
        FindNext () in "SearchBar" needs [Terminal], hidden => "cmd-terminal-find-next";
        FindPrevious () in "SearchBar" needs [Terminal], hidden => "cmd-terminal-find-previous";
        CloseSearch () in "SearchBar" needs [Terminal], hidden => "cmd-terminal-close-search";
        ScrollPageUp () in "Terminal" needs [Terminal] => "cmd-terminal-scroll-page-up";
        ScrollPageDown () in "Terminal" needs [Terminal] => "cmd-terminal-scroll-page-down";
        ScrollToTop () in "Terminal" needs [Terminal] => "cmd-terminal-scroll-to-top";
        ScrollToBottom () in "Terminal" needs [Terminal] => "cmd-terminal-scroll-to-bottom";
        /// A field under the terminal to write a whole message in, sent at
        /// once — paste and Enter by the daemon (D291) — or the field put
        /// away again. Without a context: it works from the field as well.
        ToggleCompose () needs [Terminal] => "cmd-terminal-toggle-compose";
        /// The agent's conversation as a chat in place of its terminal, or
        /// the terminal back (D292). Nothing where no agent tells where its
        /// conversation is.
        ToggleChat () needs [Terminal] => "cmd-terminal-toggle-chat";
    }

    voice {
        /// Start recording the microphone into this terminal; pressed again,
        /// stop and turn the recording into text there (V1).
        Dictate () in "Terminal" needs [Terminal, Voice] => "cmd-voice-dictate";
        /// Throw the recording away, or the text if it is already on its way.
        Cancel () in "Terminal" needs [Terminal] => "cmd-voice-cancel";
    }

    appearance {
        /// Browse every theme with an in-memory preview until confirmed.
        BrowseThemes () => "cmd-appearance-browse-themes";
        /// The palette lists one entry per built-in theme; the window knows them.
        SelectTheme { name: String } => "cmd-appearance-select-theme";
        /// Three commands rather than one with a slot: a word is never put
        /// into a translated sentence (X4 in the archive).
        SelectModeSystem () => "cmd-appearance-select-mode-system";
        SelectModeLight () => "cmd-appearance-select-mode-light";
        SelectModeDark () => "cmd-appearance-select-mode-dark";
        /// The whole window, interface and terminals, one stop up or down;
        /// written to `appearance.zoom` (D159).
        ZoomIn () => "cmd-appearance-zoom-in";
        ZoomOut () => "cmd-appearance-zoom-out";
        /// Back to 100%: the key leaves `settings.json`.
        ResetZoom () => "cmd-appearance-reset-zoom";
    }

    settings {
        /// The settings window (C13), or the open one brought forward.
        Open () => "cmd-settings-open";
        OpenFile () => "cmd-settings-open-file";
    }

    keymap {
        OpenFile () => "cmd-keymap-open-file";
    }

    integrations {
        /// The clipboard's text published on paste.dev.su through the host
        /// of the tab in front; the page's address replaces it (D405).
        PublishClipboard () needs [Paste] => "cmd-integrations-publish-clipboard";
    }

    daemon {
        OpenFile () => "cmd-daemon-open-file";
        /// The pairing dialog (MB4): a code for the phone, five minutes.
        PairPhone () needs [Daemon] => "cmd-daemon-pair-phone";
        /// The paired phones, each with a Revoke.
        PairedDevices () needs [Daemon] => "cmd-daemon-paired-devices";
    }
}

pub fn command(id: &str) -> Option<&'static CommandSpec> {
    COMMANDS.iter().find(|spec| spec.id == id)
}

/// Every catalogue key the registry names, for the catalogue gate of the crate
/// that owns the `.ftl`: each must have a message, and a `cmd-*` message that
/// is not in this list names a command that is gone.
pub fn label_keys() -> Vec<&'static str> {
    COMMANDS.iter().flat_map(|spec| spec.label.keys()).collect()
}

/// Check the arguments written in a keymap against what the command takes.
pub fn check_args(spec: &CommandSpec, args: Option<&Value>) -> Result<(), ArgumentError> {
    match (&spec.args, args) {
        (Args::None, None) => Ok(()),
        (Args::None, Some(_)) => Err(ArgumentError::Unexpected),
        (_, None) => Err(ArgumentError::Missing { example: format!("[\"{}\", {}]", spec.id, example(&spec.args)) }),
        (Args::Value(_, kind), Some(value)) => check_value(None, kind, value),
        (Args::Fields(fields), Some(Value::Object(object))) => {
            for (name, kind) in *fields {
                let value = object.get(*name).ok_or_else(|| ArgumentError::MissingField { field: name.to_string() })?;
                check_value(Some(name), kind, value)?;
            }
            match object.keys().find(|key| !fields.iter().any(|(name, _)| name == key)) {
                Some(unknown) => Err(ArgumentError::UnknownField { field: unknown.clone() }),
                None => Ok(()),
            }
        }
        (Args::Fields(_), Some(_)) => Err(ArgumentError::NotAnObject { example: example(&spec.args) }),
    }
}

fn check_value(field: Option<&str>, kind: &ArgType, value: &Value) -> Result<(), ArgumentError> {
    let field = field.map(str::to_string);
    match kind {
        ArgType::Number if value.as_u64().is_some() => Ok(()),
        ArgType::Number => Err(ArgumentError::NotANumber { field }),
        ArgType::String if value.is_string() => Ok(()),
        ArgType::String => Err(ArgumentError::NotAString { field }),
        ArgType::Choice(choices) => match value.as_str() {
            Some(text) if choices.contains(&text) => Ok(()),
            _ => Err(ArgumentError::NotAChoice { field, choices: quoted(choices) }),
        },
    }
}

fn quoted(choices: &[&str]) -> String {
    choices.iter().map(|choice| format!("\"{choice}\"")).collect::<Vec<_>>().join(", ")
}

/// An argument that would fit, as JSON — code, not prose, so it needs no
/// translation.
fn example(args: &Args) -> String {
    let one = |kind: &ArgType| match kind {
        ArgType::Number => "1".to_string(),
        ArgType::String => "\"…\"".to_string(),
        ArgType::Choice(choices) => format!("\"{}\"", choices[0]),
    };
    match args {
        Args::None => String::new(),
        Args::Value(_, kind) => one(kind),
        Args::Fields(fields) => {
            let inner: Vec<String> = fields.iter().map(|(name, kind)| format!("\"{name}\": {}", one(kind))).collect();
            format!("{{ {} }}", inner.join(", "))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use serde_json::json;

    use super::*;

    #[test]
    fn ids_and_label_keys_are_unique_and_follow_the_id() {
        let mut ids = HashSet::new();
        let mut keys = HashSet::new();
        for spec in COMMANDS {
            assert!(ids.insert(spec.id), "{} is declared twice", spec.id);
            let (namespace, name) = spec.id.split_once("::").unwrap();
            let mut expected = format!("cmd-{namespace}");
            for character in name.chars() {
                if character.is_ascii_uppercase() {
                    expected.push('-');
                }
                expected.push(character.to_ascii_lowercase());
            }
            let label_keys = spec.label.keys();
            assert!(!label_keys.is_empty());
            for key in label_keys {
                // Not a derivation of the name — the catalogue holds that — but
                // a convention that lets a person find the message of a command.
                assert!(key.starts_with(&expected), "{key} does not belong to {}", spec.id);
                assert!(keys.insert(key), "{key} names two commands");
            }
        }
        assert_eq!(label_keys().len(), keys.len());
    }

    #[test]
    fn a_variant_label_covers_every_choice() {
        for spec in COMMANDS {
            let Label::ByVariant { field, keys } = spec.label else {
                continue;
            };
            let Args::Fields(fields) = spec.args else { panic!("{}", spec.id) };
            let (_, kind) = fields.iter().find(|(name, _)| *name == field).unwrap();
            let ArgType::Choice(choices) = kind else { panic!("{}", spec.id) };
            let labelled: Vec<&str> = keys.iter().map(|(variant, _)| *variant).collect();
            assert_eq!(&labelled, choices, "{}", spec.id);
        }
        let focus = command("workspace::FocusPane").unwrap();
        let ways = focus.invocations();
        assert_eq!(ways.len(), 4);
        assert_eq!(ways[2].args, Some(json!({ "dir": "left" })));
        assert_eq!(ways[2].label, "cmd-workspace-focus-pane-left");
        for way in &ways {
            assert!(check_args(focus, way.args.as_ref()).is_ok());
        }
        assert_eq!(command("terminal::Copy").unwrap().invocations().len(), 1);
        assert!(command("workspace::ActivateTab").unwrap().invocations().is_empty());
    }

    #[test]
    fn arguments_are_checked_against_the_declaration() {
        let tab = command("workspace::ActivateTab").unwrap();
        assert!(check_args(tab, Some(&json!(3))).is_ok());
        assert!(check_args(tab, Some(&json!("3"))).is_err());
        assert_eq!(
            check_args(tab, None),
            Err(ArgumentError::Missing { example: "[\"workspace::ActivateTab\", 1]".to_string() })
        );

        let focus = command("workspace::FocusPane").unwrap();
        assert!(check_args(focus, Some(&json!({ "dir": "up" }))).is_ok());
        assert_eq!(
            check_args(focus, Some(&json!({ "dir": "north" }))),
            Err(ArgumentError::NotAChoice {
                field: Some("dir".to_string()),
                choices: "\"up\", \"down\", \"left\", \"right\"".to_string()
            })
        );
        assert!(check_args(focus, Some(&json!({ "dir": "up", "far": true }))).is_err());
        assert!(check_args(focus, Some(&json!("up"))).is_err());

        let copy = command("terminal::Copy").unwrap();
        assert!(check_args(copy, None).is_ok());
        assert!(check_args(copy, Some(&json!(1))).is_err());
    }

    #[test]
    fn every_terminal_command_needs_a_terminal() {
        for spec in COMMANDS.iter().filter(|spec| spec.id.starts_with("terminal::")) {
            assert_eq!(spec.requires, [Need::Terminal], "{}", spec.id);
        }
        assert_eq!(command("workspace::NewWindow").unwrap().requires, [Need::Daemon]);
        assert_eq!(command("workspace::Quit").unwrap().requires, []);
    }

    #[test]
    fn every_context_a_command_names_exists() {
        for spec in COMMANDS {
            if let Some(context) = spec.context {
                let names = crate::context::check(context).expect("valid command context predicate");
                for name in names {
                    assert!(crate::context::CONTEXTS.contains(&name.as_str()), "{}: {context}", spec.id);
                }
            }
        }
    }
}
