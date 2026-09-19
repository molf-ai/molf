//! The panels that live in a window's docks: Projects, Files, Source Control.
//! Each can be hidden, moved to another dock and brought back by a command
//! (W23, D63).

pub mod files;
pub mod git;
pub mod projects;

use std::sync::Arc;

use gpui::{App, AppContext as _, Entity, Global};
use gpui_component::dock::{BasePanelView, panel_handle, register_panel};

use super::{state::WindowId, workspace::Workspace};

/// The window whose dock is being built or loaded right now. The dock's build
/// callbacks carry only the dock, and reading the dock while it loads would
/// panic, so the window says who it is before it asks the dock to load.
pub struct BuildingWindow(pub WindowId);

impl Global for BuildingWindow {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelKind {
    Projects,
    Files,
    Git,
}

impl PanelKind {
    /// The name the dock persists the panel under. Never changes.
    pub fn name(self) -> &'static str {
        match self {
            PanelKind::Projects => projects::NAME,
            PanelKind::Files => files::NAME,
            PanelKind::Git => git::NAME,
        }
    }
}

/// Teaches the dock to rebuild our panels from a saved layout.
pub fn register(workspace: Entity<Workspace>, cx: &mut App) {
    let building = |cx: &App| cx.try_global::<BuildingWindow>().map(|w| w.0).unwrap_or(WindowId(0));

    let ws = workspace.clone();
    register_panel(cx, projects::NAME, move |_, window, cx| -> Arc<dyn BasePanelView> {
        let id = building(cx);
        panel_handle(cx.new(|cx| projects::ProjectsPanel::new(id, ws.clone(), window, cx)))
    });
    let ws = workspace.clone();
    register_panel(cx, files::NAME, move |_, window, cx| -> Arc<dyn BasePanelView> {
        let id = building(cx);
        panel_handle(cx.new(|cx| files::FilesPanel::new(id, ws.clone(), window, cx)))
    });
    let ws = workspace.clone();
    register_panel(cx, git::NAME, move |_, window, cx| -> Arc<dyn BasePanelView> {
        let id = building(cx);
        panel_handle(cx.new(|cx| git::GitPanel::new(id, ws.clone(), window, cx)))
    });
    // A tab of a saved layout: the workspace made its panel before the dock
    // was asked to load, and this hands it over by id. A tab the workspace
    // does not have — its session is gone — becomes a panel that shows
    // nothing and takes itself out.
    let ws = workspace;
    register_panel(cx, super::tabs::TAB_PANEL, move |context, _, cx| -> Arc<dyn BasePanelView> {
        let tab = match context.info() {
            gpui_component::dock::PanelInfo::Panel(value) => value.get("tab").and_then(|v| v.as_u64()),
            _ => None,
        };
        let found = tab.and_then(|id| ws.read(cx).tabs.get(&super::state::TabId(id)).map(|t| t.panel.clone()));
        match found {
            Some(panel) => panel_handle(panel),
            None => {
                let gone = cx.new(|cx| super::tabs::GonePanel::new(cx));
                cx.default_global::<super::tabs::GonePanels>().0.push(gone.clone());
                panel_handle(gone)
            }
        }
    });
}
