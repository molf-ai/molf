//! Everything a key can do. Built-in actions are types (GPUI's registry is
//! static); the keymap names them `workspace::SplitRight` and so on.

use gpui::{Action, actions};
use schemars::JsonSchema;
use serde::Deserialize;

pub use molf_keymap::actions::SendKeystroke;

actions!(
    workspace,
    [
        /// Open a new terminal in the active pane, in the active tab's folder.
        NewTerminal,
        /// Close the active tab.
        CloseTab,
        /// Split the active pane to the right.
        SplitRight,
        /// Split the active pane downwards.
        SplitDown,
        /// Take the active tab into a new window.
        DetachTab,
        /// Show or hide the projects panel.
        ToggleProjects,
        /// Show or hide the source control panel.
        ToggleGit,
        /// Show or hide the left dock.
        ToggleLeftDock,
        /// Show or hide the right dock.
        ToggleRightDock,
        /// Show or hide the bottom dock.
        ToggleBottomDock,
        /// Show the command palette.
        CommandPalette,
        /// Quit, writing the state first.
        Quit,
    ]
);

/// Use a theme by name for the mode it belongs to.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema, Action)]
#[action(namespace = appearance)]
pub struct SelectTheme {
    pub name: String,
}

/// `system`, `light` or `dark`.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema, Action)]
#[action(namespace = appearance)]
pub struct SelectMode {
    pub mode: String,
}

/// Pin or unpin a project by its root path.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema, Action)]
#[action(namespace = projects)]
pub struct TogglePin {
    pub root: String,
}
