//! The two actions the keymap machinery itself needs. The application's own
//! actions live in the application: a keymap crate has no business knowing
//! that a pane can split.

use gpui::Action;
use schemars::JsonSchema;
use serde::Deserialize;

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
