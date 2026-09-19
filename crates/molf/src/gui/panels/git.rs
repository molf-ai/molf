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
        let this = cx.weak_entity();
        workspace.update(cx, |ws, _| {
            if let Some(record) = ws.windows.get_mut(&window) {
                record.git_panel = Some(this);
            }
        });
        Self { workspace, window, focus: cx.focus_handle() }
    }

    /// The repositories this window may look at (PR18). `id` is the window's.
    pub fn on_context(&mut self, _id: u32, _revision: u64, _roots: &[molf_proto::GitRootInfo], _cx: &mut Context<Self>) {}

    pub fn on_status(&mut self, _status: &molf_proto::GitStatusInfo, _cx: &mut Context<Self>) {}

    pub fn on_operation(&mut self, _operation: &molf_proto::GitOperation, _cx: &mut Context<Self>) {}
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
