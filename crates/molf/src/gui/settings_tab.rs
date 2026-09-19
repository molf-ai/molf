//! Settings as an ordinary tab (S14).

use gpui::{App, Context, Entity, FocusHandle, Focusable, Render, SharedString, Window, div, prelude::*};

use super::{dock_skin::TabInfo, workspace::Workspace};
use crate::t;

pub struct SettingsTab {
    #[allow(dead_code)]
    workspace: Entity<Workspace>,
    focus: FocusHandle,
}

impl SettingsTab {
    pub fn new(workspace: Entity<Workspace>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        Self { workspace, focus: cx.focus_handle() }
    }

    pub fn describe(&self, _: &App) -> TabInfo {
        TabInfo { label: SharedString::from(t!("settings-title")), tooltip: None, color: None, agent: None, bell: false, dimmed: false }
    }
}

impl Focusable for SettingsTab {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SettingsTab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().id("settings-tab").size_full().key_context("SettingsWindow").track_focus(&self.focus)
    }
}
