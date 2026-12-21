//! One name per interactive element.
//!
//! The label is the element's identity everywhere it can be looked for: the id
//! inside GPUI, by which a test without a display finds it, and the accessible
//! name that a live test and a screen reader see. Renaming it fixes both at
//! once; an element built with a bare `div()` instead is invisible
//! to the live layer, and that is a regression.
//!
//! `.role()` and `.aria_label()` make an element *visible* from outside. What
//! makes it *pressable* is its own `on_click` — nothing is added for
//! tests but `test_support`, which outside them is not there.

use gpui_kit::{ElementId, Role, SharedString, TestSupportExt as _, div, prelude::*};

/// What [`control`] gives back: a div to style, fill and listen on. Named by
/// what it can do, as its type differs under test, where it is observed.
pub trait Control: StatefulInteractiveElement + ParentElement + Styled + IntoElement {}

impl<E: StatefulInteractiveElement + ParentElement + Styled + IntoElement> Control for E {}

pub fn control(role: Role, label: impl Into<SharedString>) -> impl Control {
    let label = label.into();
    control_with_id(ElementId::Name(label.clone()), role, label)
}

/// The same, for elements that repeat under one label — tabs, their close
/// buttons: the label stays the accessible name, and `id` tells GPUI the
/// elements apart. Two elements with one id share their mouse state, and a
/// drag started on one tab carries another.
pub fn control_with_id(id: impl Into<ElementId>, role: Role, label: impl Into<SharedString>) -> impl Control {
    div().id(id).role(role).aria_label(label).test_support()
}
