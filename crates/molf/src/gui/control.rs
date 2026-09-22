//! One name per interactive element (TS5).
//!
//! The label is the element's identity everywhere it can be looked for: the id
//! inside GPUI, the debug selector that tests without a window use, and the
//! accessible name that a live test and a screen reader see. Renaming it fixes
//! all three at once; an element built with a bare `div()` instead is invisible
//! to the live layer, and that is a regression.
//!
//! `.role()` and `.aria_label()` make an element *visible* from outside. What
//! makes it *pressable* is its own `on_click` — nothing is added for tests.

use gpui::{Div, ElementId, Role, SharedString, Stateful, div, prelude::*};

pub fn control(role: Role, label: impl Into<SharedString>) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(ElementId::Name(label.clone()))
        .role(role)
        .aria_label(label.clone())
        .debug_selector(move || label.to_string())
}
