//! Input on its way to a pty (PR12).
//!
//! The window sends what happened — a key went down, text was committed, a
//! paste — and the engine on the daemon turns it into bytes with the modes of
//! the program that will read them (T20). The window has no encoding table.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::session::SessionId;

/// Positional, like the screen rows: `(input_id, session, incarnation, event)`.
///
/// `input_id` grows by one per connection and comes back in
/// `Update::InputRejected`. The incarnation keeps a keystroke that was already
/// in flight from landing in the shell that replaced the one it was typed at.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Input(pub u64, pub SessionId, pub u32, pub InputEvent);

impl Input {
    pub fn input_id(&self) -> u64 {
        self.0
    }
    pub fn session(&self) -> SessionId {
        self.1
    }
    pub fn incarnation(&self) -> u32 {
        self.2
    }
    pub fn event(&self) -> &InputEvent {
        &self.3
    }
}

/// Tagged by name rather than positional: a new kind of event must be
/// ignorable by an older daemon (PR6), and a person types slowly enough that
/// the tag's bytes are not a cost.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum InputEvent {
    Key(KeyInput),
    /// Committed IME text. Sent once, never together with the physical key
    /// that produced it.
    Text { text: String },
    /// Indivisible: all of it reaches the pty or none of it does. Bracketed
    /// paste is added by the engine when the program asked for it.
    Paste {
        #[serde(with = "serde_bytes")]
        #[schemars(with = "Vec<u8>")]
        data: Vec<u8>,
    },
    Mouse(MouseInput),
    /// Terminal focus reporting. Not the same event as "the person saw this
    /// session" — that one is `Call::MarkSeen` (P36).
    Focus { focused: bool },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum KeyAction {
    #[default]
    Press,
    Repeat,
    Release,
}

/// Modifier bits shared by keys and the mouse.
pub mod mods {
    pub const SHIFT: u8 = 1;
    pub const CTRL: u8 = 2;
    pub const ALT: u8 = 4;
    /// `cmd` on macOS, `super` elsewhere.
    pub const PLATFORM: u8 = 8;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct KeyInput {
    /// The key by GPUI's vocabulary: `a`, `enter`, `f5`, `pageup`.
    pub key: String,
    #[serde(default)]
    pub mods: u8,
    /// What the key would type with the current layout, if anything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default)]
    pub action: KeyAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MouseKind {
    Press,
    Release,
    Motion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    None,
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    WheelLeft,
    WheelRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MouseInput {
    pub kind: MouseKind,
    pub button: MouseButton,
    #[serde(default)]
    pub mods: u8,
    /// Position in pixels inside the grid, plus the cell size the window drew
    /// with: the engine needs both for SGR-pixel reporting.
    pub x: f32,
    pub y: f32,
    pub cell_width: f32,
    pub cell_height: f32,
}
