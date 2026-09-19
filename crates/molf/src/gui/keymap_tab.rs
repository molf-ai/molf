//! Keyboard shortcuts as an ordinary tab (K13).

use gpui::{App, Context, Entity, FocusHandle, Focusable, Render, SharedString, Window, div, prelude::*};

use super::{dock_skin::TabInfo, workspace::Workspace};
use crate::t;

pub struct KeymapTab {
    #[allow(dead_code)]
    workspace: Entity<Workspace>,
    focus: FocusHandle,
}

impl KeymapTab {
    pub fn new(workspace: Entity<Workspace>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        Self { workspace, focus: cx.focus_handle() }
    }

    pub fn describe(&self, _: &App) -> TabInfo {
        TabInfo { label: SharedString::from(t!("keymap-title")), tooltip: None, color: None, agent: None, bell: false, dimmed: false }
    }
}

impl Focusable for KeymapTab {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for KeymapTab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().id("keymap-tab").size_full().key_context("KeymapWindow").track_focus(&self.focus)
    }
}
