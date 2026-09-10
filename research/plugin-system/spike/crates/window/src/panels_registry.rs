//! What the dock builds when it loads a saved layout: a terminal panel is the
//! one that already exists for that tab (sessions are restored before windows
//! open), the two side panels are made for the window being built.

use gpui::{App, AppContext as _, Entity, Global};
use gpui_component::dock::{PanelInfo, panel_handle, register_panel};
use molf_model::{TabId, WindowId};

use crate::{
    panels::{git::GitPanel, projects::ProjectsPanel, terminal},
    workspace::Workspace,
};

/// The window whose dock is being loaded right now. The dock's build
/// callbacks carry only the dock, and reading the dock while it loads would
/// panic, so the window says who it is before it asks the dock to load.
pub struct BuildingWindow(pub WindowId);
impl Global for BuildingWindow {}

pub fn register(workspace: Entity<Workspace>, cx: &mut App) {
    register_panel(cx, terminal::NAME, {
        let workspace = workspace.clone();
        move |context, _window, cx| {
            let tab = match context.info() {
                PanelInfo::Panel(value) => value.get("tab").and_then(|v| v.as_u64()).map(TabId),
                _ => None,
            };
            let window = cx.global::<BuildingWindow>().0;
            let existing = tab.and_then(|tab| workspace.read(cx).tabs.get(&tab).map(|t| t.panel.clone()));
            match existing {
                Some(panel) => {
                    panel.update(cx, |p, _| p.window = window);
                    panel_handle(panel)
                }
                // A session that did not come back: an empty panel that closes
                // itself the moment the layout is on screen would be kinder;
                // for now the placeholder keeps the slot.
                None => {
                    let ws = workspace.clone();
                    panel_handle(cx.new(|cx| ProjectsPanel::new(window, ws, cx)))
                }
            }
        }
    });
    register_panel(cx, crate::panels::projects::NAME, {
        let workspace = workspace.clone();
        move |_, _window, cx| {
            let window = cx.global::<BuildingWindow>().0;
            let ws = workspace.clone();
            panel_handle(cx.new(|cx| ProjectsPanel::new(window, ws, cx)))
        }
    });
    register_panel(cx, crate::panels::git::NAME, {
        let workspace = workspace.clone();
        move |_, window, cx| {
            let id = cx.global::<BuildingWindow>().0;
            let ws = workspace.clone();
            panel_handle(cx.new(|cx| GitPanel::new(id, ws, window, cx)))
        }
    });
    register_panel(cx, "Runbook", {
        let workspace = workspace.clone();
        move |_, window, cx| {
            let id = cx.global::<BuildingWindow>().0;
            panel_handle(cx.new(|cx| crate::panels::plugin::PluginPanel::for_plugin("runbook", id, workspace.clone(), window, cx)))
        }
    });
}
