//! The conversation between the host and a plugin.
//!
//! The shape of the conversation is chosen so that the plugin has **no way at
//! all to block the host**. That is stronger than "the plugin runs in a
//! sandbox": a sandbox limits what it can do to the machine, while the shape
//! of the conversation limits how much of our time it can take.
//!
//! Three rules, from which everything else follows.
//!
//! **The plugin module has no imports.** It cannot read a file, cannot start a
//! program, cannot learn the time — not because we forbade it, but because
//! there is nowhere for it to get such a function from. Everything it needs
//! from outside it **asks for as an effect** and receives back as the next
//! event. Interrupting a runaway computation always works: there is no call
//! inside the plugin it could get stuck in such a way that it could not be
//! interrupted.
//!
//! **The plugin's answer is a snapshot, not a draw command.** The host stores
//! the snapshot on its side and replays it for as many frames as needed. The
//! plugin is not on the path of a frame; while it is thinking, the previous
//! snapshot stays on screen.
//!
//! **Input field values travel in events, not in the snapshot.** Otherwise a
//! character typed while the snapshot was in flight is lost.

use serde::{Deserialize, Serialize};

use crate::node::{Node, Tone};

/// What happened. Host → plugin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    /// The panel was opened or shown again. The first event in a plugin's life.
    Activate,

    /// A button was pressed or a command was chosen from the palette.
    Action {
        id: String,
        /// The values of the input fields at the moment of the press. The host
        /// sends them itself — the plugin has no other way to learn them.
        #[serde(default)]
        inputs: Vec<InputValue>,
    },

    /// An action in a list row or in a section header.
    RowAction {
        list: String,
        row: String,
        action: String,
        #[serde(default)]
        inputs: Vec<InputValue>,
    },

    /// A row checkbox was toggled.
    Toggle { list: String, row: String, checked: bool },

    /// A row was expanded or collapsed. For rows marked `lazy` this also means
    /// "send the children".
    Expand { list: String, row: String, open: bool },

    /// The selection in a list moved. It arrives coalesced: a run of steps
    /// through the list collapses into its start and its end.
    Select { list: String, row: Option<String> },

    /// The answer to an `Effect::Run` effect.
    ProcessDone {
        call: u32,
        code: i32,
        stdout: String,
        stderr: String,
    },
}

/// The value of an input field at the moment of an event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputValue {
    pub id: String,
    pub value: String,
}

/// What the plugin answers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Response {
    /// The new panel snapshot. `None` means "nothing changed", and the host
    /// leaves what is already drawn alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panel: Option<Node>,

    /// The contribution to the status bar. Also a snapshot, also optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<StatusItem>,

    /// What the host should do on the plugin's behalf.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
}

impl Response {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn panel(panel: Node) -> Self {
        Self { panel: Some(panel), ..Default::default() }
    }

    pub fn with_effect(mut self, e: Effect) -> Self {
        self.effects.push(e);
        self
    }

    pub fn with_status(mut self, s: StatusItem) -> Self {
        self.status = Some(s);
        self
    }
}

/// The plugin's line in the status bar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusItem {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<crate::node::Icon>,
    #[serde(default)]
    pub tone: Tone,
    /// The command to run when it is clicked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
}

/// A request to the host. The plugin's only way to affect anything beyond its
/// own panel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Effect {
    /// Run a program. The answer arrives as a `ProcessDone` event with the
    /// same `call`. The allowed programs are listed in the manifest and are
    /// checked by the host before the run, not by the plugin.
    Run {
        call: u32,
        program: String,
        args: Vec<String>,
    },

    /// Put text into an input field. Needed for exactly two things: clearing
    /// the field after a submit and pre-filling a draft. Without this effect
    /// the plugin is blind to its own form — a hole found in the previous
    /// round.
    SetInput { id: String, value: String },

    /// Say something to the human. The presentation is the host's, so that a
    /// plugin's message cannot be passed off as a message from the
    /// application.
    Notify { text: String, tone: Tone },
}
