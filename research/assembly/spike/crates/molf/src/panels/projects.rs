//! The projects panel: what is running, grouped by project, in the widget
//! library's sidebar menu.

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString, Subscription,
    Window, div, prelude::*, px,
};
use gpui_component::{
    ActiveTheme as _, IconName,
    dock::{BasePanel, Panel, PanelEvent},
    sidebar::{Sidebar, SidebarCollapsible, SidebarGroup, SidebarMenu, SidebarMenuItem},
    v_flex,
};
use molf_model::{TabId, WindowId};

use crate::{actions::TogglePin, agent::AgentState, t, workspace::{Tab, Workspace}};

pub const NAME: &str = "Projects";

pub struct ProjectsPanel {
    workspace: Entity<Workspace>,
    window: WindowId,
    focus: FocusHandle,
    _observe: Subscription,
}

impl ProjectsPanel {
    pub fn new(window: WindowId, workspace: Entity<Workspace>, cx: &mut Context<Self>) -> Self {
        let _observe = cx.observe(&workspace, |_, _, cx| cx.notify());
        Self { workspace, window, focus: cx.focus_handle(), _observe }
    }
}

impl EventEmitter<PanelEvent> for ProjectsPanel {}

impl Focusable for ProjectsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BasePanel for ProjectsPanel {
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

impl Panel for ProjectsPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        SharedString::from(t!("panel-projects"))
    }
}

fn second_line(tab: &Tab) -> String {
    match &tab.branch {
        Some(branch) if tab.linked_worktree => format!("⑂ {branch} · {}", tab.worktree.to_string_lossy()),
        Some(branch) => branch.clone(),
        None => t!("session-no-git"),
    }
}

impl Render for ProjectsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ws = self.workspace.read(cx);
        let here = self.window;
        let muted = cx.theme().muted_foreground;
        let warning = cx.theme().warning;
        let success = cx.theme().success;

        if ws.projects.is_empty() {
            return v_flex()
                .size_full()
                .p(px(12.))
                .text_color(muted)
                .child(SharedString::from(t!("projects-none")))
                .into_any_element();
        }

        let mut groups: Vec<SidebarGroup<SidebarMenu>> = Vec::new();
        for pinned in [true, false] {
            let group: Vec<_> = ws.projects.values().filter(|p| p.pinned == pinned).collect();
            if group.is_empty() {
                continue;
            }
            let mut menu = SidebarMenu::new();
            for project in group {
                let color = ws.palette(project.color, cx);
                let root = project.root.to_string_lossy().into_owned();
                let sessions: Vec<(TabId, &Tab)> = ws.tabs.iter().filter(|(_, t)| t.project == project.root).map(|(id, t)| (*id, t)).collect();
                let count = sessions.len();
                let pinned_now = project.pinned;
                let children: Vec<SidebarMenuItem> = sessions
                    .into_iter()
                    .map(|(id, tab)| {
                        let workspace = self.workspace.clone();
                        let elsewhere = (tab.window != here).then(|| t!("session-in-window", n = tab.window.0));
                        let dot = match (&tab.agent_state, tab.agent.is_some()) {
                            (Some(AgentState::Waiting(_)), _) => warning,
                            (Some(AgentState::Done), _) => success,
                            (Some(AgentState::Working), _) | (None, true) => color,
                            (None, false) => muted,
                        };
                        let second = second_line(tab);
                        let hollow = tab.agent.is_none() && tab.agent_state.is_none();
                        SidebarMenuItem::new(SharedString::from(tab.label()))
                            .active(tab.window == here && ws.windows.get(&here).is_some_and(|w| w.active_tab == Some(id)))
                            .icon(gpui_component::Icon::new(IconName::SquareTerminal).text_color(dot))
                            .suffix(move |_, _| {
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .whitespace_nowrap()
                                    .child(SharedString::from(elsewhere.clone().unwrap_or_else(|| second.clone())))
                                    .when(hollow, |el| el.opacity(0.8))
                            })
                            .on_click(move |_, _, cx| {
                                workspace.update(cx, |ws, cx| ws.activate(id, cx));
                            })
                    })
                    .collect();
                menu = menu.child(
                    SidebarMenuItem::new(SharedString::from(project.name.clone()))
                        .icon(gpui_component::Icon::new(if pinned_now { IconName::StarFill } else { IconName::Folder }).text_color(color))
                        .default_open(true)
                        .click_to_toggle(true)
                        .suffix(move |_, _| div().text_xs().text_color(muted).child(SharedString::from(count.to_string())))
                        .context_menu({
                            let root = root.clone();
                            move |menu, _, _| {
                                menu.menu(
                                    if pinned_now { t!("projects-unpin") } else { t!("projects-pin") },
                                    Box::new(TogglePin { root: root.clone() }),
                                )
                            }
                        })
                        .children(children),
                );
            }
            groups.push(
                SidebarGroup::new(SharedString::from(if pinned { t!("projects-pinned") } else { t!("projects-transient") }))
                    .child(menu),
            );
        }
        Sidebar::new("projects")
            .collapsible(SidebarCollapsible::None)
            .w_full()
            .h_full()
            .children(groups)
            .into_any_element()
    }
}
