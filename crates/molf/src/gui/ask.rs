//! What the window's questions before an action share (D444, D450): the
//! "Don't ask again" box, as a macOS alert has it, and the names tests
//! press a question's parts by.
//!
//! The box is for a question about something done again and again whose
//! answer is nearly always yes — a paste of several lines, the stop of a
//! session something runs in — and each box turns off a setting of its
//! own, which the settings window turns on again. A one-off question whose
//! silence could cost work — a worktree with uncommitted changes, a host,
//! a phone, a token, a restart of the daemon, every session at once —
//! never gets one.

use std::{cell::Cell, rc::Rc};

use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::{AnyElement, SharedString, div, prelude::*};

use crate::t;

/// The box of one open question. The dialog is built anew each frame and
/// reads it each time; the answer that goes ahead reads it once, and a
/// Cancel leaves it unread.
#[derive(Clone, Default)]
pub(crate) struct DontAsk(Rc<Cell<bool>>);

impl DontAsk {
    pub(crate) fn ticked(&self) -> bool {
        self.0.get()
    }

    /// The box under the question's text, known to tests as
    /// `{tag}-dont-ask`.
    pub(crate) fn render(&self, tag: &str) -> AnyElement {
        let ticked = self.0.clone();
        selected(
            tag,
            "dont-ask",
            Checkbox::new(SharedString::from(format!("{tag}-dont-ask")))
                .label(t!("dialog-dont-ask"))
                .checked(self.0.get())
                .on_click(move |checked, window, _| {
                    ticked.set(*checked);
                    window.refresh();
                })
                .into_any_element(),
        )
    }
}

/// A part of a question, known to tests as `{tag}-{part}`.
pub(crate) fn selected(tag: &str, part: &str, element: AnyElement) -> AnyElement {
    let selector = format!("{tag}-{part}");
    div().debug_selector(move || selector.clone()).child(element).into_any_element()
}
