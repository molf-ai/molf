//! Everything a key can do. Built-in actions are types (GPUI's registry is
//! static); the keymap names them `workspace::SplitRight` and so on.

use gpui::{Action, actions};
use molf_model::{DockSide, PanelKind};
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
        /// Focus the next tab in the pane.
        NextTab,
        /// Focus the previous tab in the pane.
        PrevTab,
        /// Split the active pane to the right.
        SplitRight,
        /// Split the active pane downwards.
        SplitDown,
        /// Focus the pane to the left.
        FocusLeft,
        /// Focus the pane to the right.
        FocusRight,
        /// Focus the pane above.
        FocusUp,
        /// Focus the pane below.
        FocusDown,
        /// Move the active tab one place left in its strip.
        MoveTabLeft,
        /// Move the active tab one place right in its strip.
        MoveTabRight,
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

/// Move a panel to another dock. `["workspace::MovePanel", {"panel": "git", "side": "bottom"}]`.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema, Action)]
#[action(namespace = workspace)]
pub struct MovePanel {
    pub panel: PanelKind,
    pub side: DockSide,
}
