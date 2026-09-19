//! Source Control (G6, G7): data in, actions out. Filled in by the next step;
//! this is the panel's place in the dock.

use gpui::{App, Context, Entity, EventEmitter, FocusHandle, Focusable, Render, SharedString, Window, div, prelude::*};
use gpui_component::dock::{BasePanel, Panel, PanelEvent};

use crate::{
    gui::{state::WindowId, workspace::Workspace},
    t,
};

pub const NAME: &str = "Git";

pub struct GitPanel {
    #[allow(dead_code)]
    workspace: Entity<Workspace>,
    #[allow(dead_code)]
    window: WindowId,
    focus: FocusHandle,
}

impl GitPanel {
    pub fn new(window: WindowId, workspace: Entity<Workspace>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        Self { workspace, window, focus: cx.focus_handle() }
    }
}

impl EventEmitter<PanelEvent> for GitPanel {}

impl Focusable for GitPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for GitPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn closable(&self, _: &App) -> bool {
        false
    }
    fn zoomable(&self, _: &App) -> bool {
        false
    }
}

impl Panel for GitPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        SharedString::from(t!("panel-git"))
    }
}

impl Render for GitPanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().id("git").size_full().key_context("GitPanel").track_focus(&self.focus)
    }
}
