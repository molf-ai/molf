//! The input field.
//!
//! **A stub for now, but with real boundaries.** It is already a separate
//! entity, it lives in the panel under the author's id, it survives snapshots
//! and it owns its own buffer — meaning that replacing its insides will be
//! cheap. Grafting an entity in after the fact is expensive, so it appears
//! right away.
//!
//! What is here: letters, backspace, space, submit on Enter, focus. What is
//! not, and what a real field does: composed input (IME), selection by mouse
//! and by keyboard, a caret with glyph hit-testing, the clipboard, undo,
//! word-wise operations, horizontal scrolling. The model this is written
//! against lives in `references/zed/crates/gpui/examples/input.rs` — 778 lines
//! for a single-line field; with undo and scrolling it comes to about a
//! thousand.
//!
//! The boundary with the plugin is drawn by the contract and does not move
//! here: the plugin describes the field and can put text into it with an
//! effect, but **the value never arrives in a snapshot** — otherwise the
//! character typed while the snapshot was in flight would be clobbered.

use gpui::{Context, FocusHandle, Focusable, KeyDownEvent};

pub struct TextField {
    buffer: String,
    placeholder: Option<String>,
    multiline: bool,
    /// The action Enter invokes.
    submit: Option<String>,
    focus: FocusHandle,
}

impl TextField {
    pub fn new(
        id: impl Into<String>,
        placeholder: Option<String>,
        multiline: bool,
        submit: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let _ = id;
        Self {
            buffer: String::new(),
            placeholder,
            multiline,
            submit,
            focus: cx.focus_handle(),
        }
    }

    /// Refresh the description from a new snapshot. The buffer and the caret
    /// are left alone in the process — that is a contract invariant.
    pub fn refresh_from_snapshot(
        &mut self,
        placeholder: Option<String>,
        multiline: bool,
        submit: Option<String>,
    ) {
        self.placeholder = placeholder;
        self.multiline = multiline;
        self.submit = submit;
    }

    pub fn value(&self) -> &str {
        &self.buffer
    }

    pub fn set_value(&mut self, value: String, cx: &mut Context<Self>) {
        self.buffer = value;
        cx.notify();
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// A key was pressed. Returns an action if the field asks for one to be
    /// carried out.
    pub fn key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> Option<String> {
        let key = ev.keystroke.key.as_str();
        match key {
            "backspace" => {
                self.buffer.pop();
            }
            "enter" if !ev.keystroke.modifiers.shift => {
                cx.notify();
                return self.submit.clone();
            }
            "enter" => self.buffer.push('\n'),
            "space" => self.buffer.push(' '),
            _ => {
                if let Some(ch) = ev.keystroke.key_char.as_ref() {
                    self.buffer.push_str(ch);
                }
            }
        }
        cx.notify();
        None
    }
}

impl Focusable for TextField {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The field is drawn by the panel rather than by itself: it is part of the
/// panel's tree, and a separate draw pass buys nothing while the field is a
/// stub. Once a real one arrives, it will get its own `Render` and its own
/// element with text shaping.
impl TextField {
    pub fn display_text(&self, focused: bool) -> (String, bool) {
        if self.buffer.is_empty() {
            (self.placeholder.clone().unwrap_or_default(), true)
        } else if focused {
            (format!("{}▏", self.buffer), false)
        } else {
            (self.buffer.clone(), false)
        }
    }
}
