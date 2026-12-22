//! Input on its way to a pty.
//!
//! The window sends what happened — a key went down, text was committed, a
//! paste — and the engine on the daemon turns it into bytes with the modes of
//! the program that will read them. The window has no encoding table.

use serde::{Deserialize, Serialize};

use crate::session::SessionId;

/// Positional, like the screen rows: `(input_id, session, incarnation, event)`.
///
/// `input_id` grows by one per typist — per connection, for a client that
/// names none (`ClientMessage::Typing`) — and comes back in
/// `Update::InputRejected` and `Update::InputTaken`. The incarnation keeps a keystroke that was already
/// in flight from landing in the shell that replaced the one it was typed at.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Input(pub u64, pub SessionId, pub u32, pub InputEvent);

impl InputEvent {
    /// Whether a person typed this: a key going down, text, a paste. Such
    /// input is the typist's — numbered for the daemon to take
    /// once, kept by the client until it has, sent again after a broken
    /// connection. A key let go, the mouse and the focus are of the
    /// moment they happened in: sent a minute late they mean nothing, or
    /// something else; they go as they come, and the daemon counts none of
    /// them — counted, a focus arriving first on a new connection would
    /// say "taken" past everything typed on the last.
    pub fn typed(&self) -> bool {
        match self {
            InputEvent::Key(key) => key.action != KeyAction::Release,
            InputEvent::Text { .. } | InputEvent::Paste { .. } => true,
            InputEvent::Mouse(_) | InputEvent::Focus { .. } => false,
        }
    }
}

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

/// Tagged by name rather than positional: a kind the other side does not
/// know fails to decode instead of being read as another one, and a
/// person types slowly enough that the tag's bytes are not a cost.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum InputEvent {
    Key(KeyInput),
    /// Committed IME text. Sent once, never together with the physical key
    /// that produced it.
    Text {
        text: String,
    },
    /// Indivisible: all of it reaches the pty or none of it does. Bracketed
    /// paste is added by the engine when the program asked for it.
    Paste {
        #[serde(with = "serde_bytes")]
        data: Vec<u8>,
    },
    Mouse(MouseInput),
    /// Terminal focus reporting. Not the same event as "the person saw this
    /// session" — that one is `Call::MarkSeen`.
    Focus {
        focused: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyInput {
    /// The key by GPUI's vocabulary: `a`, `enter`, `f5`, `pageup`.
    pub key: String,
    pub mods: u8,
    /// What the key would type with the current layout, if anything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    pub action: KeyAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseKind {
    Press,
    Release,
    Motion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MouseInput {
    pub kind: MouseKind,
    pub button: MouseButton,
    pub mods: u8,
    /// Where on the program's own screen, in cells from its top left corner:
    /// the middle of the first cell is 0.5 by 0.5. Not in pixels: every
    /// client draws cells of its own size, and the pixels a program hears of
    /// are the daemon's to count, from the cell it told the program. A place
    /// off the screen — a drag that left it — is the nearest one on it.
    pub col: f32,
    pub row: f32,
}
