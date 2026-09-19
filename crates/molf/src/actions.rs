//! Everything a key can do. Built-in actions are types (GPUI's registry is
//! static); the keymap names them `workspace::SplitRight` and so on.

use gpui::{Action, actions};
use schemars::JsonSchema;
use serde::Deserialize;

pub use molf_keymap::actions::SendKeystroke;

actions!(
    workspace,
    [
        /// Open a new terminal in the active pane, in the active tab's folder
        /// and under its project.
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
        /// Put the keyboard into the projects list (opening it if hidden);
        /// from the list, hide it and go back to the terminal.
        FocusProjects,
        /// Register a project: a dialog with a path, prefilled from the
        /// active terminal.
        NewProject,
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
        /// Find a session by name, project, branch, folder or title.
        SwitchSession,
        /// Quit, writing the state first.
        Quit,
    ]
);

actions!(
    projects,
    [
        /// Cursor down in the projects list.
        SelectNext,
        /// Cursor up in the projects list.
        SelectPrevious,
        /// Fold the project under the cursor, or go from a session to it.
        Collapse,
        /// Unfold the project under the cursor, or go to its first session.
        Expand,
        /// Show the session under the cursor; fold or unfold a project.
        Activate,
        /// Rename the session or project under the cursor.
        Rename,
        /// Close the session under the cursor, or remove the project.
        Close,
        /// Back to the terminal.
        LeaveList,
        /// A new terminal from the row under the cursor: in that project, or
        /// beside that session, or free.
        NewTerminalAtCursor,
        /// Pick the project to file the active session (or the session under
        /// the cursor) under.
        MoveSession,
        /// In the session switcher: bring the selected session into this window.
        BringSelected,
        /// In the new-project dialog: create, or show what already covers
        /// the path. Bound to Enter above the field, so the dialog's own
        /// Enter never closes it first.
        ConfirmDialog,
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

/// Start renaming a session, by tab id.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema, Action)]
#[action(namespace = projects)]
pub struct RenameSession {
    pub tab: u64,
}

/// "Move to new project…": the new-project dialog, prefilled from this
/// session's folder, filing the session under the project it makes.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema, Action)]
#[action(namespace = projects)]
pub struct NewProjectFromSession {
    pub tab: u64,
}

/// Move a tab into another window, by ids.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema, Action)]
#[action(namespace = workspace)]
pub struct MoveTabToWindow {
    pub tab: u64,
    pub window: u64,
}
