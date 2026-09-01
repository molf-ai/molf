//! The actions this spike can dispatch.
//!
//! Two kinds on purpose, because the whole question of plugin commands lives in
//! the difference:
//!
//!   * built-in actions are types, registered before `main` by GPUI's `inventory`
//!     collector, and a listener asks for them by type — `on_action::<SplitRight>`;
//!   * a plugin command cannot be a type: it is discovered at runtime from a
//!     manifest, and GPUI's `ActionRegistry` is `pub(crate)` with `&'static str`
//!     names, so nothing outside GPUI can add one. It is carried by a single
//!     parameterised action instead.

use gpui::{Action, actions};
use schemars::JsonSchema;
use serde::Deserialize;

actions!(
    workspace,
    [
        /// Split the active pane to the right.
        SplitRight,
        /// Split the active pane downwards.
        SplitDown,
        /// Close the active tab.
        CloseTab,
        /// Focus the next tab in the pane.
        NextTab,
        /// Focus the previous tab in the pane.
        PrevTab,
        /// Open a new terminal tab.
        NewTerminal,
        /// Show the command palette.
        CommandPalette,
    ]
);

/// Send a keystroke to the terminal's pty instead of letting the application
/// have it. This is how a key is *given back* to the shell — the same trick Zed
/// uses (`terminal::SendKeystroke`), and it is what makes "who owns this key"
/// answerable in the keymap file rather than in code.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema, Action)]
#[action(namespace = terminal)]
pub struct SendKeystroke(pub String);

/// Run a command contributed by a plugin.
///
/// The user never writes this action out: they write `scm::commit`, and the
/// loader turns the name into this action after finding it in the plugin
/// manifests. The indirection exists because plugin commands are data, and
/// GPUI's action registry only holds types.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema, Action)]
#[action(namespace = plugin)]
pub struct Run {
    /// Id of the plugin that owns the command.
    pub plugin: String,
    /// Id of the command inside that plugin.
    pub command: String,
}
