//! Every command of the first version, declared once (K10).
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
    ByVariant {
        field: &'static str,
        keys: &'static [(&'static str, &'static str)],
    },
}

impl Label {
    /// The key for a concrete invocation, e.g. a row of the keymap window.
    /// `None` if the arguments do not pick a variant.
    pub fn key_for(&self, args: Option<&Value>) -> Option<&'static str> {
        match self {
            Label::Key(key) => Some(key),
            Label::ByVariant { field, keys } => {
                let chosen = args?.get(field)?.as_str()?;
                keys.iter()
                    .find(|(variant, _)| *variant == chosen)
                    .map(|(_, key)| *key)
            }
        }
    }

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
                .map(|(variant, label)| Invocation {
                    args: Some(serde_json::json!({ *field: variant })),
                    label,
                })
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

/// `appearance.mode` as a command argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AppearanceMode {
    System,
    Light,
    Dark,
}

impl Argument for AppearanceMode {
    const TYPE: ArgType = ArgType::Choice(&["system", "light", "dark"]);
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
        gpui::actions!($namespace, [$(#[$meta])* $name]);
    };
    ($namespace:ident, $(#[$meta:meta])* $name:ident ($slot:ident : $kind:ty)) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, serde::Deserialize, schemars::JsonSchema, gpui::Action)]
        #[action(namespace = $namespace)]
        pub struct $name(pub $kind);
    };
    ($namespace:ident, $(#[$meta:meta])* $name:ident { $($field:ident : $kind:ty),+ }) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, serde::Deserialize, schemars::JsonSchema, gpui::Action)]
        #[action(namespace = $namespace)]
        #[serde(deny_unknown_fields)]
        pub struct $name { $(pub $field: $kind),+ }
    };
}

/// `Name shape [in "Context"] [, hidden] => label;` — see the module docs.
macro_rules! commands {
    ($(
        $namespace:ident {
            $(
                $(#[$meta:meta])*
                $name:ident $shape:tt $(in $context:literal)? $(, $flag:ident)? => $label:tt;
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
                    use crate::registry::{AppearanceMode, Direction};
                    $( action!($namespace, $(#[$meta])* $name $shape); )*
                }
            )*
        }
    };
}

commands! {
    workspace {
        /// A new terminal in the active pane, in the active tab's folder.
        NewTerminal () => "cmd-workspace-new-terminal";
        CloseWindow () => "cmd-workspace-close-window";
        CloseTab () => "cmd-workspace-close-tab";
        CancelDrag () in "Dragging", hidden => "cmd-workspace-cancel-drag";
        SplitRight () => "cmd-workspace-split-right";
        SplitDown () => "cmd-workspace-split-down";
        /// Take the active tab into a new window; from a window with one tab,
        /// give it back to where it was taken from (W22).
        DetachTab () => "cmd-workspace-detach-tab";
        MoveTabToWindow { tab: u64, window: u64 }, hidden => "cmd-workspace-move-tab-to-window";
        NextTab () => "cmd-workspace-next-tab";
        PreviousTab () => "cmd-workspace-previous-tab";
        MoveTabLeft () => "cmd-workspace-move-tab-left";
        MoveTabRight () => "cmd-workspace-move-tab-right";
        /// Counted from 1.
        ActivateTab (n: u64), hidden => "cmd-workspace-activate-tab";
        /// By geometry, not by the layout tree (W14).
        FocusPane { dir: Direction } => [dir:
            "up" => "cmd-workspace-focus-pane-up",
            "down" => "cmd-workspace-focus-pane-down",
            "left" => "cmd-workspace-focus-pane-left",
            "right" => "cmd-workspace-focus-pane-right",
        ];
        MoveTabToPane { dir: Direction } => [dir:
            "up" => "cmd-workspace-move-tab-to-pane-up",
            "down" => "cmd-workspace-move-tab-to-pane-down",
            "left" => "cmd-workspace-move-tab-to-pane-left",
            "right" => "cmd-workspace-move-tab-to-pane-right",
        ];
        ToggleProjects () => "cmd-workspace-toggle-projects";
        /// Into the projects list, opening it if hidden; from the list, hide
        /// it and go back to the terminal.
        FocusProjects () => "cmd-workspace-focus-projects";
        NewProject () => "cmd-workspace-new-project";
        ToggleGit () => "cmd-workspace-toggle-git";
        ToggleFiles () => "cmd-workspace-toggle-files";
        FocusFiles () => "cmd-workspace-focus-files";
        ToggleLeftDock () => "cmd-workspace-toggle-left-dock";
        ToggleRightDock () => "cmd-workspace-toggle-right-dock";
        ToggleBottomDock () => "cmd-workspace-toggle-bottom-dock";
        CommandPalette () => "cmd-workspace-command-palette";
        SwitchSession () => "cmd-workspace-switch-session";
        OpenWindow () => "cmd-workspace-open-window";
        /// Close the windows; the sessions live on in the daemon (DM5).
        Quit () => "cmd-workspace-quit";
        QuitAndStopSessions () => "cmd-workspace-quit-and-stop-sessions";
    }

    projects {
        SelectNext () in "ProjectsList", hidden => "cmd-projects-select-next";
        SelectPrevious () in "ProjectsList", hidden => "cmd-projects-select-previous";
        Collapse () in "ProjectsList", hidden => "cmd-projects-collapse";
        Expand () in "ProjectsList", hidden => "cmd-projects-expand";
        Activate () in "ProjectsList", hidden => "cmd-projects-activate";
        Rename () in "ProjectsList", hidden => "cmd-projects-rename";
        Close () in "ProjectsList", hidden => "cmd-projects-close";
        LeaveList () in "ProjectsList", hidden => "cmd-projects-leave-list";
        NewTerminalAtCursor () in "ProjectsList", hidden => "cmd-projects-new-terminal-at-cursor";
        /// File the active session, or the one under the cursor, under a project.
        MoveSession () => "cmd-projects-move-session";
        BringSelected () in "SessionSwitcher", hidden => "cmd-projects-bring-selected";
        ConfirmDialog () in "NewProjectDialog", hidden => "cmd-projects-confirm-dialog";

        // From a session's menu: the session is named by the menu.
        RenameSession { session: u64 }, hidden => "cmd-projects-rename-session";
        NewProjectFromSession { session: u64 }, hidden => "cmd-projects-new-project-from-session";
        BringHere { session: u64 }, hidden => "cmd-projects-bring-here";
        OpenInNewWindow { session: u64 }, hidden => "cmd-projects-open-in-new-window";
        CloseSession { session: u64 }, hidden => "cmd-projects-close-session";

        // From a project's menu: the project is named by its folder.
        RenameProject { project: String }, hidden => "cmd-projects-rename-project";
        RemoveProject { project: String }, hidden => "cmd-projects-remove-project";
        CloseAllSessions { project: String }, hidden => "cmd-projects-close-all-sessions";
        OpenFolder { project: String }, hidden => "cmd-projects-open-folder";
    }

    terminal {
        /// Give a key back to the program in the terminal: bound in `Terminal`,
        /// it sends the named keystroke to the pty instead of letting the
        /// application — or the widget library — have it (K5).
        SendKeystroke (keystroke: String) in "Terminal", hidden => "cmd-terminal-send-keystroke";
        Copy () in "Terminal" => "cmd-terminal-copy";
        Paste () in "Terminal" => "cmd-terminal-paste";
        Find () in "Terminal" => "cmd-terminal-find";
        FindNext () in "SearchBar", hidden => "cmd-terminal-find-next";
        FindPrevious () in "SearchBar", hidden => "cmd-terminal-find-previous";
        CloseSearch () in "SearchBar", hidden => "cmd-terminal-close-search";
        ScrollPageUp () in "Terminal" => "cmd-terminal-scroll-page-up";
        ScrollPageDown () in "Terminal" => "cmd-terminal-scroll-page-down";
        ScrollToTop () in "Terminal" => "cmd-terminal-scroll-to-top";
        ScrollToBottom () in "Terminal" => "cmd-terminal-scroll-to-bottom";
        ClearScrollback () in "Terminal" => "cmd-terminal-clear-scrollback";
        RestartSession () in "Terminal" => "cmd-terminal-restart-session";
    }

    appearance {
        /// The palette lists one entry per built-in theme; the window knows them.
        SelectTheme { name: String } => "cmd-appearance-select-theme";
        SelectMode { mode: AppearanceMode } => [mode:
            "system" => "cmd-appearance-select-mode-system",
            "light" => "cmd-appearance-select-mode-light",
            "dark" => "cmd-appearance-select-mode-dark",
        ];
    }

    settings {
        Open () => "cmd-settings-open";
        OpenFile () => "cmd-settings-open-file";
    }

    keymap {
        Open () => "cmd-keymap-open";
        OpenFile () => "cmd-keymap-open-file";
        CancelRecording () in "KeymapWindow", hidden => "cmd-keymap-cancel-recording";
    }

    git {
        FocusNext () in "GitPanel", hidden => "cmd-git-focus-next";
        FocusPrevious () in "GitPanel", hidden => "cmd-git-focus-previous";
        ToggleSelection () in "GitPanel", hidden => "cmd-git-toggle-selection";
        ExtendNext () in "GitPanel", hidden => "cmd-git-extend-next";
        ExtendPrevious () in "GitPanel", hidden => "cmd-git-extend-previous";
        SelectNext () in "GitPanel", hidden => "cmd-git-select-next";
        SelectPrevious () in "GitPanel", hidden => "cmd-git-select-previous";
        OpenDiff () in "GitPanel" => "cmd-git-open-diff";
        OpenFile () in "GitPanel" => "cmd-git-open-file";
        Stage () in "GitPanel || Viewer" => "cmd-git-stage";
        Unstage () in "GitPanel || Viewer" => "cmd-git-unstage";
        Commit () in "GitPanel" => "cmd-git-commit";
        Refresh () in "GitPanel" => "cmd-git-refresh";
        PinRepository () in "GitPanel" => "cmd-git-pin-repository";
    }

    files {
        OpenFolder () => "cmd-files-open-folder";
        SelectNext () in "FilesPanel", hidden => "cmd-files-select-next";
        SelectPrevious () in "FilesPanel", hidden => "cmd-files-select-previous";
        Expand () in "FilesPanel", hidden => "cmd-files-expand";
        Collapse () in "FilesPanel", hidden => "cmd-files-collapse";
        Open () in "FilesPanel", hidden => "cmd-files-open";
        OpenInSplit () in "FilesPanel" => "cmd-files-open-in-split";
        RevealActiveFile () => "cmd-files-reveal-active-file";
        Refresh () in "FilesPanel" => "cmd-files-refresh";
    }

    viewer {
        Find () in "Viewer" => "cmd-viewer-find";
        FindNext () in "Viewer" => "cmd-viewer-find-next";
        FindPrevious () in "Viewer" => "cmd-viewer-find-previous";
        NextChange () in "Viewer" => "cmd-viewer-next-change";
        PreviousChange () in "Viewer" => "cmd-viewer-previous-change";
        ShowSource () in "Viewer" => "cmd-viewer-show-source";
        ShowPreview () in "Viewer" => "cmd-viewer-show-preview";
        OpenLink () in "Viewer" => "cmd-viewer-open-link";
        SelectLanguage () in "Viewer" => "cmd-viewer-select-language";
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
/// `Err` is an English diagnostic (L5).
pub fn check_args(spec: &CommandSpec, args: Option<&Value>) -> Result<(), String> {
    match (&spec.args, args) {
        (Args::None, None) => Ok(()),
        (Args::None, Some(_)) => Err(format!("`{}` takes no argument", spec.id)),
        (_, None) => Err(format!(
            "`{id}` needs an argument: [\"{id}\", {example}]",
            id = spec.id,
            example = example(&spec.args)
        )),
        (Args::Value(_, kind), Some(value)) => check_value(kind, value)
            .map_err(|problem| format!("the argument of `{}` {problem}", spec.id)),
        (Args::Fields(fields), Some(Value::Object(object))) => {
            for (name, kind) in *fields {
                let value = object
                    .get(*name)
                    .ok_or_else(|| format!("`{}` needs `{name}`", spec.id))?;
                check_value(kind, value)
                    .map_err(|problem| format!("`{name}` of `{}` {problem}", spec.id))?;
            }
            match object
                .keys()
                .find(|key| !fields.iter().any(|(name, _)| name == key))
            {
                Some(unknown) => Err(format!("`{}` has no `{unknown}`", spec.id)),
                None => Ok(()),
            }
        }
        (Args::Fields(_), Some(_)) => Err(format!(
            "the argument of `{}` is an object: {}",
            spec.id,
            example(&spec.args)
        )),
    }
}

fn check_value(kind: &ArgType, value: &Value) -> Result<(), String> {
    match kind {
        ArgType::Number if value.as_u64().is_some() => Ok(()),
        ArgType::Number => Err("is a non-negative whole number".to_string()),
        ArgType::String if value.is_string() => Ok(()),
        ArgType::String => Err("is a string".to_string()),
        ArgType::Choice(choices) => match value.as_str() {
            Some(text) if choices.contains(&text) => Ok(()),
            _ => Err(format!("is one of {}", quoted(choices))),
        },
    }
}

fn quoted(choices: &[&str]) -> String {
    choices
        .iter()
        .map(|choice| format!("\"{choice}\""))
        .collect::<Vec<_>>()
        .join(", ")
}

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
            let inner: Vec<String> = fields
                .iter()
                .map(|(name, kind)| format!("\"{name}\": {}", one(kind)))
                .collect();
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
                assert!(
                    key.starts_with(&expected),
                    "{key} does not belong to {}",
                    spec.id
                );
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
            let Args::Fields(fields) = spec.args else {
                panic!("{}", spec.id)
            };
            let (_, kind) = fields.iter().find(|(name, _)| *name == field).unwrap();
            let ArgType::Choice(choices) = kind else {
                panic!("{}", spec.id)
            };
            let labelled: Vec<&str> = keys.iter().map(|(variant, _)| *variant).collect();
            assert_eq!(&labelled, choices, "{}", spec.id);
        }
        let focus = command("workspace::FocusPane").unwrap();
        assert_eq!(
            focus.label.key_for(Some(&json!({ "dir": "left" }))),
            Some("cmd-workspace-focus-pane-left")
        );
        assert_eq!(focus.label.key_for(None), None);

        let ways = focus.invocations();
        assert_eq!(ways.len(), 4);
        assert_eq!(ways[2].args, Some(json!({ "dir": "left" })));
        assert_eq!(ways[2].label, "cmd-workspace-focus-pane-left");
        for way in &ways {
            assert!(check_args(focus, way.args.as_ref()).is_ok());
        }
        assert_eq!(command("terminal::Copy").unwrap().invocations().len(), 1);
        assert!(
            command("workspace::ActivateTab")
                .unwrap()
                .invocations()
                .is_empty()
        );
    }

    #[test]
    fn arguments_are_checked_against_the_declaration() {
        let tab = command("workspace::ActivateTab").unwrap();
        assert!(check_args(tab, Some(&json!(3))).is_ok());
        assert!(check_args(tab, Some(&json!("3"))).is_err());
        assert!(
            check_args(tab, None)
                .unwrap_err()
                .contains("[\"workspace::ActivateTab\", 1]")
        );

        let focus = command("workspace::FocusPane").unwrap();
        assert!(check_args(focus, Some(&json!({ "dir": "up" }))).is_ok());
        assert!(
            check_args(focus, Some(&json!({ "dir": "north" })))
                .unwrap_err()
                .contains("\"left\"")
        );
        assert!(check_args(focus, Some(&json!({ "dir": "up", "far": true }))).is_err());
        assert!(check_args(focus, Some(&json!("up"))).is_err());

        let copy = command("terminal::Copy").unwrap();
        assert!(check_args(copy, None).is_ok());
        assert!(check_args(copy, Some(&json!(1))).is_err());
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
