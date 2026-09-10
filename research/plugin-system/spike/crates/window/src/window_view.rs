//! One window: the widget library's title bar, its dock with our panels in
//! it, and a status bar.
//!
//! The view owns no model. The dock owns the layout — tabs, splits, docks,
//! and the dragging between them — and tells the workspace what it did
//! through the panels' hooks. The workspace owns everything else.

use std::{cell::Cell, rc::Rc};

use gpui::{
    AnyElement, App, Context, DragMoveEvent, Entity, FocusHandle, FontWeight, Keystroke,
    MouseButton, MouseUpEvent, Pixels, Point, SharedString, Subscription, Window, div,
    prelude::*, px,
};
use gpui_component::{
    ActiveTheme as _, IconName, IndexPath, Root, Sizable as _, TitleBar, WindowExt as _,
    button::{Button, ButtonVariants as _},
    command::{Command, CommandItem, CommandState},
    dock::{DockArea, DockEvent, DockLayout, DockPlacement, DockSkin, DragPanel, PanelId, PanelStyle, panel_handle},
    h_flex,
    kbd::Kbd,
    menu::DropdownMenu as _,
    v_flex,
};
use molf_model::{PanelKind, TabId, WindowId};

use crate::{
    actions::*,
    config::{LiveTitle, ThemeChoice},
    panels::{
        git::GitPanel,
        project_dialogs,
        projects::{DragSession, ProjectsPanel},
    },
    panels_registry::BuildingWindow,
    t, themes,
    workspace::{Workspace, short_path},
};

pub struct WindowView {
    pub id: WindowId,
    pub workspace: Entity<Workspace>,
    pub dock: Entity<DockArea>,
    focus: FocusHandle,
    #[allow(dead_code)]
    skin: Rc<DockSkin>,
    notice: Option<String>,
    /// The dock's own tab drag, watched from the window root: the dock knows
    /// nothing outside itself, so a release beyond the window is ours to
    /// turn into a new window (W10), and a release over another of our
    /// windows into a move there (W12).
    drag_panel: Option<(PanelId, Point<Pixels>)>,
    /// The list's own row drag, watched the same way: a session dropped
    /// outside its window gets a window of its own or joins the one it
    /// landed on.
    drag_session: Option<TabId>,
    _subscriptions: Vec<Subscription>,
}

impl WindowView {
    pub fn new(id: WindowId, workspace: Entity<Workspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (dock, skin) = DockSkin::dock_area(SharedString::from(format!("molf-window-{}", id.0)), Some(1), window, cx);
        skin.set_panel_style(PanelStyle::TabBar, cx);

        // The dock's build callbacks learn the window from this global.
        cx.set_global(BuildingWindow(id));
        let (saved, projects_at, git_at, docks_closed) = {
            let ws = workspace.read(cx);
            let record = ws.windows.get(&id);
            (
                record.and_then(|r| r.dock_state.clone()),
                ws.placement_of(PanelKind::Projects),
                ws.placement_of(PanelKind::Git),
                record.is_some_and(|r| r.docks_closed),
            )
        };
        let loaded = saved.and_then(|state| dock.update(cx, |dock, cx| dock.load(state, window, cx).ok()));
        if loaded.is_none() {
            let projects = cx.new(|cx| ProjectsPanel::new(id, workspace.clone(), cx));
            let git = cx.new(|cx| GitPanel::new(id, workspace.clone(), window, cx));
            let runbook = cx.new(|cx| crate::panels::plugin::PluginPanel::for_plugin("runbook", id, workspace.clone(), window, cx));
            dock.update(cx, |dock, cx| {
                dock.set_center(DockLayout::tabs(), window, cx);
                dock.set_dock(DockPlacement::Bottom, DockLayout::tabs().panel_view(panel_handle(runbook), cx), window, cx);
                dock.set_dock_size(DockPlacement::Bottom, px(410.), window, cx);
                if projects_at == git_at {
                    let layout = DockLayout::tabs().panel_view(panel_handle(projects), cx).panel_view(panel_handle(git), cx);
                    dock.set_dock(projects_at, layout, window, cx);
                } else {
                    dock.set_dock(projects_at, DockLayout::tabs().panel_view(panel_handle(projects), cx), window, cx);
                    dock.set_dock(git_at, DockLayout::tabs().panel_view(panel_handle(git), cx), window, cx);
                }
                dock.set_dock_size(projects_at, px(300.), window, cx);
                dock.set_dock_size(git_at, px(340.), window, cx);
                for placement in [DockPlacement::Left, DockPlacement::Right, DockPlacement::Bottom] {
                    dock.set_dock_collapsible(placement, true, window, cx);
                    if docks_closed && dock.is_dock_open(placement) {
                        dock.toggle_dock(placement, window, cx);
                    }
                }
            });
        }

        // Tabs that were waiting for this dock: the first terminal of a fresh
        // window, a tab carried here from another one, a restored session the
        // saved layout did not mention.
        let pending = workspace.update(cx, |ws, _| ws.take_pending(id, dock.clone()));
        let panels: Vec<_> = {
            let ws = workspace.read(cx);
            pending.into_iter().filter_map(|(tab, _)| ws.tabs.get(&tab).map(|t| t.panel.clone())).collect()
        };
        for panel in &panels {
            panel.update(cx, |p, _| {
                p.window = id;
                p.moving = false;
            });
        }
        dock.update(cx, |dock, cx| {
            for panel in panels {
                dock.add_panel_view(panel_handle(panel), DockPlacement::Center, None, window, cx);
            }
        });

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.observe(&workspace, |_, _, cx| cx.notify()));
        subscriptions.push(cx.subscribe_in(&dock, window, |this, _, event: &DockEvent, _, cx| {
            if matches!(event, DockEvent::LayoutChanged) {
                this.workspace.update(cx, |ws, cx| ws.save(cx));
            }
        }));
        // GPUI's own signal for the desktop's light/dark choice.
        subscriptions.push(window.observe_window_appearance({
            let workspace = workspace.clone();
            move |window, cx| {
                let appearance = window.appearance();
                workspace.update(cx, |ws, cx| ws.apply_appearance(appearance, cx));
            }
        }));

        Self { id, workspace, dock, focus: cx.focus_handle(), skin, notice: None, drag_panel: None, drag_session: None, _subscriptions: subscriptions }
    }

    fn with_ws<R>(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut Workspace, &mut Context<Workspace>) -> R) -> R {
        self.workspace.update(cx, f)
    }

    fn active_tab(&self, cx: &Context<Self>) -> Option<(TabId, std::path::PathBuf)> {
        let ws = self.workspace.read(cx);
        let tab = ws.windows.get(&self.id)?.active_tab?;
        Some((tab, ws.tabs.get(&tab).map(|t| t.cwd.clone()).unwrap_or_else(crate::workspace::home_dir)))
    }

    /// The source rule (П4): a new terminal takes the active session's
    /// folder and its project, or is free when there is no active session.
    fn active_source(&self, cx: &Context<Self>) -> (std::path::PathBuf, Option<std::path::PathBuf>) {
        let ws = self.workspace.read(cx);
        ws.windows
            .get(&self.id)
            .and_then(|r| r.active_tab)
            .and_then(|t| ws.tabs.get(&t))
            .map(|t| (t.cwd.clone(), t.home.clone()))
            .unwrap_or_else(|| (crate::workspace::home_dir(), None))
    }

    /// Where a panel of this kind is in this window's dock, or where the
    /// settings say it goes when it is nowhere yet.
    fn placement_of(&self, kind: PanelKind, cx: &Context<Self>) -> DockPlacement {
        let name = match kind {
            PanelKind::Projects => crate::panels::projects::NAME,
            PanelKind::Git => crate::panels::git::NAME,
        };
        let dock = self.dock.read(cx);
        for placement in [DockPlacement::Left, DockPlacement::Right, DockPlacement::Bottom] {
            let found = dock
                .layout(placement)
                .map(|tree| tree.panels().any(|id| dock.panel(id).is_some_and(|p| p.panel_name(cx) == name)))
                .unwrap_or(false);
            if found {
                return placement;
            }
        }
        self.workspace.read(cx).placement_of(kind)
    }

    fn toggle(&mut self, placement: DockPlacement, window: &mut Window, cx: &mut Context<Self>) {
        self.dock.update(cx, |dock, cx| dock.toggle_dock(placement, window, cx));
    }

    /// Nothing is shown in this window any more: the list, if it is open,
    /// is where the sessions are; else the window root, so that every key
    /// still reaches its handler.
    pub fn focus_after_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let placement = self.placement_of(PanelKind::Projects, cx);
        let panel = self.workspace.read(cx).windows.get(&self.id).and_then(|r| r.projects_panel.clone()).and_then(|p| p.upgrade());
        if self.dock.read(cx).is_dock_open(placement)
            && let Some(panel) = panel
        {
            panel.update(cx, |panel, cx| panel.focus_list(window, cx));
        } else {
            window.focus(&self.focus, cx);
        }
    }

    // ------------------------------------------------------------ tab drag

    fn on_drag_move(&mut self, event: &DragMoveEvent<DragPanel>, _: &mut Window, cx: &mut Context<Self>) {
        self.drag_panel = Some((event.drag(cx).panel(), event.event.position));
    }

    fn on_session_drag_move(&mut self, event: &DragMoveEvent<DragSession>, _: &mut Window, cx: &mut Context<Self>) {
        self.drag_session = Some(event.drag(cx).tab);
    }

    fn on_drop_inside(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.drag_panel = None;
        self.drag_session = None;
    }

    /// Released outside the window root, which is the window itself.
    fn on_drop_outside(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.drag_panel.take();
        let session = self.drag_session.take();
        if panel.is_none() && session.is_none() {
            return;
        }
        let size = window.viewport_size();
        let p = event.position;
        let inside = p.x >= px(0.) && p.y >= px(0.) && p.x <= size.width && p.y <= size.height;
        if inside {
            return;
        }
        let origin = window.bounds().origin;
        let global = (f32::from(origin.x + p.x), f32::from(origin.y + p.y));
        let id = self.id;
        if let Some((panel, _)) = panel {
            self.with_ws(cx, |ws, cx| ws.drop_panel_outside(id, panel, global, cx));
        } else if let Some(tab) = session {
            self.with_ws(cx, |ws, cx| ws.drop_session_outside(id, tab, global, cx));
        }
    }

    // --------------------------------------------------------------- actions

    fn on_new_terminal(&mut self, _: &NewTerminal, _: &mut Window, cx: &mut Context<Self>) {
        let (cwd, home) = self.active_source(cx);
        let id = self.id;
        self.with_ws(cx, |ws, cx| {
            ws.new_terminal(id, cwd, None, None, home, cx);
        });
    }

    fn on_new_project(&mut self, _: &NewProject, window: &mut Window, cx: &mut Context<Self>) {
        project_dialogs::NewProjectDialog::open(self.workspace.clone(), self.id, None, window, cx);
    }

    fn on_new_project_from_session(&mut self, action: &NewProjectFromSession, window: &mut Window, cx: &mut Context<Self>) {
        project_dialogs::NewProjectDialog::open(self.workspace.clone(), self.id, Some(TabId(action.tab)), window, cx);
    }

    /// "Move to…" for the active session; the list handles its own cursor
    /// first and lets this through when the cursor is not on a session.
    fn on_move_session(&mut self, _: &MoveSession, window: &mut Window, cx: &mut Context<Self>) {
        let Some((tab, _)) = self.active_tab(cx) else { return };
        project_dialogs::open_move_picker(self.workspace.clone(), self.id, tab, window, cx);
    }

    /// "Close tab": the session runs on in the list (D23).
    fn on_close_tab(&mut self, _: &CloseTab, _: &mut Window, cx: &mut Context<Self>) {
        let Some((tab, _)) = self.active_tab(cx) else { return };
        self.with_ws(cx, |ws, cx| ws.hide_session(tab, cx));
    }

    fn on_split_right(&mut self, _: &SplitRight, _: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        self.with_ws(cx, |ws, cx| ws.split(id, gpui_component::Placement::Right, cx));
    }

    fn on_split_down(&mut self, _: &SplitDown, _: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        self.with_ws(cx, |ws, cx| ws.split(id, gpui_component::Placement::Bottom, cx));
    }

    /// Tear off, or — from a window holding one tab — put it back.
    fn on_detach(&mut self, _: &DetachTab, _: &mut Window, cx: &mut Context<Self>) {
        let Some((tab, _)) = self.active_tab(cx) else { return };
        let id = self.id;
        self.with_ws(cx, |ws, cx| {
            let here = ws.tabs.values().filter(|t| t.window == Some(id)).count();
            if here <= 1 && ws.reattach_target(id).is_some() {
                ws.reattach(id, cx);
            } else {
                ws.detach(tab, cx);
            }
        });
    }

    fn on_move_tab_to_window(&mut self, action: &MoveTabToWindow, _: &mut Window, cx: &mut Context<Self>) {
        let (tab, target) = (TabId(action.tab), WindowId(action.window));
        self.with_ws(cx, |ws, cx| ws.move_tab(tab, target, cx));
    }

    fn on_toggle_projects(&mut self, _: &ToggleProjects, window: &mut Window, cx: &mut Context<Self>) {
        let placement = self.placement_of(PanelKind::Projects, cx);
        self.toggle(placement, window, cx);
    }

    /// The keyboard's way into the list: open it if hidden and put the
    /// cursor there; from inside the list, hide it and go back to the
    /// terminal. One key, both directions.
    fn on_focus_projects(&mut self, _: &FocusProjects, window: &mut Window, cx: &mut Context<Self>) {
        let placement = self.placement_of(PanelKind::Projects, cx);
        let panel = self.workspace.read(cx).windows.get(&self.id).and_then(|r| r.projects_panel.clone()).and_then(|p| p.upgrade());
        let open = self.dock.read(cx).is_dock_open(placement);
        let in_list = panel.as_ref().is_some_and(|p| p.read(cx).has_focus(window, cx));
        if in_list {
            if open {
                self.toggle(placement, window, cx);
            }
            let id = self.id;
            self.with_ws(cx, |ws, cx| {
                if let Some(active) = ws.windows.get(&id).and_then(|r| r.active_tab) {
                    ws.focus_tab(active, cx);
                }
            });
            return;
        }
        if !open {
            self.toggle(placement, window, cx);
        }
        if let Some(panel) = panel {
            panel.update(cx, |panel, cx| panel.focus_list(window, cx));
        }
    }

    fn on_toggle_git(&mut self, _: &ToggleGit, window: &mut Window, cx: &mut Context<Self>) {
        let placement = self.placement_of(PanelKind::Git, cx);
        self.toggle(placement, window, cx);
    }

    fn on_toggle_left(&mut self, _: &ToggleLeftDock, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle(DockPlacement::Left, window, cx);
    }

    fn on_toggle_right(&mut self, _: &ToggleRightDock, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle(DockPlacement::Right, window, cx);
    }

    fn on_toggle_bottom(&mut self, _: &ToggleBottomDock, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle(DockPlacement::Bottom, window, cx);
    }

    fn on_select_theme(&mut self, action: &SelectTheme, window: &mut Window, cx: &mut Context<Self>) {
        let (name, appearance) = (action.name.clone(), window.appearance());
        self.with_ws(cx, |ws, cx| ws.select_theme(&name, appearance, cx));
    }

    fn on_select_mode(&mut self, action: &SelectMode, window: &mut Window, cx: &mut Context<Self>) {
        let mode = match action.mode.as_str() {
            "light" => ThemeChoice::Light,
            "dark" => ThemeChoice::Dark,
            _ => ThemeChoice::System,
        };
        let appearance = window.appearance();
        self.with_ws(cx, |ws, cx| ws.select_mode(mode, appearance, cx));
    }

    fn on_palette(&mut self, _: &CommandPalette, _: &mut Window, cx: &mut Context<Self>) {
        self.notice = Some(t!("palette-unavailable"));
        cx.notify();
    }

    /// The session switcher: the list is a stable map, this is the search
    /// over everything live — name, project, branch, folder, the terminal's
    /// title — most recently used first. Enter goes there; the secondary
    /// modifier with Enter brings the session into this window.
    fn on_switch_session(&mut self, _: &SwitchSession, window: &mut Window, cx: &mut Context<Self>) {
        let search = cx.new(|cx| CommandState::new(window, cx));
        let workspace = self.workspace.clone();
        let here = self.id;
        let focus_on_mount = Rc::new(Cell::new(true));
        window.open_dialog(cx, move |dialog, _, _| {
            let (search, workspace, focus_on_mount) = (search.clone(), workspace.clone(), focus_on_mount.clone());
            dialog.close_button(false).overlay_closable(true).p_0().w(px(560.)).content(move |content, window, cx| {
                if focus_on_mount.replace(false) {
                    let search = search.clone();
                    window.defer(cx, move |window, cx| search.update(cx, |state, cx| state.focus(window, cx)));
                }
                let (order, items) = switcher_entries(&workspace, here, cx);
                let go = {
                    let (workspace, order) = (workspace.clone(), order.clone());
                    move |index: IndexPath, window: &mut Window, cx: &mut App| {
                        if let Some(&tab) = order.get(index.row) {
                            workspace.update(cx, |ws, cx| ws.activate(tab, here, cx));
                        }
                        window.close_dialog(cx);
                    }
                };
                let bring = {
                    let (workspace, order, search) = (workspace.clone(), order.clone(), search.clone());
                    move |_: &BringSelected, window: &mut Window, cx: &mut App| {
                        let Some(index) = search.read(cx).selected_index() else { return };
                        if let Some(&tab) = order.get(index.row) {
                            workspace.update(cx, |ws, cx| ws.bring(tab, here, cx));
                        }
                        window.close_dialog(cx);
                    }
                };
                let muted = cx.theme().muted_foreground;
                let hint = |key: &str, text: String| {
                    h_flex()
                        .gap(px(4.))
                        .items_center()
                        .when_some(Keystroke::parse(key).ok(), |el, stroke| el.child(Kbd::new(stroke)))
                        .child(SharedString::from(text))
                };
                content.child(
                    v_flex()
                        .key_context("SessionSwitcher")
                        .on_action(bring)
                        .child(
                            Command::new(&search)
                                .bordered(false)
                                .placeholder(t!("switcher-placeholder"))
                                .items(items)
                                .min_h(px(320.))
                                .max_h(px(320.))
                                .empty(|_, _, cx| {
                                    div().w_full().py(px(24.)).text_sm().text_center().text_color(cx.theme().muted_foreground).child(SharedString::from(t!("switcher-empty")))
                                })
                                .on_confirm(go),
                        )
                        .child(
                            h_flex()
                                .gap(px(16.))
                                .px(px(12.))
                                .py(px(6.))
                                .text_xs()
                                .text_color(muted)
                                .border_t_1()
                                .border_color(cx.theme().border)
                                .child(hint("enter", t!("switcher-open")))
                                .child(hint("secondary-enter", t!("switcher-bring"))),
                        ),
                )
            })
        });
    }

    fn on_quit(&mut self, _: &Quit, _: &mut Window, cx: &mut Context<Self>) {
        self.with_ws(cx, |ws, cx| ws.quit(cx));
    }

    // ---------------------------------------------------------------- pieces

    fn render_title_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let (title, subtitle, window_label, light, dark, mode, can_reattach) = {
            let ws = self.workspace.read(cx);
            let active = ws.windows.get(&self.id).and_then(|r| r.active_tab).and_then(|t| ws.tabs.get(&t));
            let project = active.and_then(|t| t.home.as_ref()).and_then(|h| ws.projects.get(h));
            // A project session is titled by its project, a free one by its
            // own name (П10).
            let title = project.map(|p| p.name.clone()).or_else(|| active.map(|t| t.label())).unwrap_or_else(|| t!("window-title"));
            let subtitle = active
                .map(|t| match &t.branch {
                    Some(branch) => format!("{branch} · {}", t.cwd.to_string_lossy()),
                    None => t.cwd.to_string_lossy().into_owned(),
                })
                .unwrap_or_default();
            // The number the list calls this window by (О3).
            let window_label = (ws.windows.len() > 1).then(|| t!("session-in-window", n = self.id.0));
            let here = ws.tabs.values().filter(|t| t.window == Some(self.id)).count();
            let can_reattach = here <= 1 && ws.reattach_target(self.id).is_some();
            (title, subtitle, window_label, ws.config.appearance.light.clone(), ws.config.appearance.dark.clone(), ws.config.appearance.mode, can_reattach)
        };
        let muted = cx.theme().muted_foreground;
        let all_themes = themes::available(cx);

        TitleBar::new()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(6.))
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(SharedString::from(title)))
                    .when_some(window_label, |el, label| {
                        el.child(div().text_xs().text_color(muted).px(px(6.)).rounded(px(4.)).border_1().border_color(cx.theme().border).child(SharedString::from(label)))
                    })
                    .child(div().text_xs().text_color(muted).whitespace_nowrap().overflow_hidden().child(SharedString::from(subtitle))),
            )
            .child(
                h_flex()
                    .items_center()
                    .justify_end()
                    .px(px(8.))
                    .gap(px(4.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when(can_reattach, |el| {
                        el.child(
                            Button::new("reattach")
                                .icon(IconName::ArrowLeft)
                                .small()
                                .ghost()
                                .tooltip(t!("reattach"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let id = this.id;
                                    this.with_ws(cx, |ws, cx| ws.reattach(id, cx));
                                })),
                        )
                    })
                    .child(
                        Button::new("new-terminal")
                            .icon(IconName::Plus)
                            .small()
                            .ghost()
                            .tooltip(t!("new-terminal"))
                            .on_click(cx.listener(|this, _, window, cx| this.on_new_terminal(&NewTerminal, window, cx))),
                    )
                    .child(
                        Button::new("switch-session")
                            .icon(IconName::Search)
                            .small()
                            .ghost()
                            .tooltip(t!("switcher-title"))
                            .on_click(cx.listener(|this, _, window, cx| this.on_switch_session(&SwitchSession, window, cx))),
                    )
                    .child(
                        Button::new("theme")
                            .icon(IconName::Palette)
                            .small()
                            .ghost()
                            .tooltip(t!("theme-menu"))
                            .dropdown_menu(move |menu, _, _| {
                                let mut menu = menu
                                    .menu_with_check(t!("theme-mode-system"), mode == ThemeChoice::System, Box::new(SelectMode { mode: "system".into() }))
                                    .menu_with_check(t!("theme-mode-light"), mode == ThemeChoice::Light, Box::new(SelectMode { mode: "light".into() }))
                                    .menu_with_check(t!("theme-mode-dark"), mode == ThemeChoice::Dark, Box::new(SelectMode { mode: "dark".into() }))
                                    .separator();
                                for (name, theme_mode) in &all_themes {
                                    let current = if theme_mode.is_dark() { dark == name.as_ref() } else { light == name.as_ref() };
                                    menu = menu.menu_with_check(name.clone(), current, Box::new(SelectTheme { name: name.to_string() }));
                                }
                                menu.scrollable(true).max_h(px(520.))
                            }),
                    )
                    .child(
                        Button::new("toggle-projects")
                            .icon(IconName::PanelLeft)
                            .small()
                            .ghost()
                            .tooltip(t!("panel-projects"))
                            .on_click(cx.listener(|this, _, window, cx| this.on_toggle_projects(&ToggleProjects, window, cx))),
                    )
                    .child(
                        Button::new("toggle-git")
                            .icon(IconName::PanelRight)
                            .small()
                            .ghost()
                            .tooltip(t!("panel-git"))
                            .on_click(cx.listener(|this, _, window, cx| this.on_toggle_git(&ToggleGit, window, cx))),
                    ),
            )
            .into_any_element()
    }

    fn render_status(&self, cx: &Context<Self>) -> AnyElement {
        let ws = self.workspace.read(cx);
        let record = ws.windows.get(&self.id);
        let active = record.and_then(|r| r.active_tab).and_then(|t| ws.tabs.get(&t));
        let project = active.and_then(|t| t.home.as_ref()).and_then(|h| ws.projects.get(h));
        let mut parts: Vec<String> = Vec::new();
        if let Some(tab) = active {
            if let Some(project) = project {
                parts.push(project.name.clone());
            }
            if let Some(branch) = &tab.branch {
                parts.push(branch.clone());
            }
            if let Some(agent) = &tab.agent {
                parts.push(t!("agent-present", name = agent.as_str()));
            }
            if let Some(state) = &tab.agent_state {
                parts.push(match state {
                    crate::agent::AgentState::Working => t!("agent-working"),
                    crate::agent::AgentState::Waiting(what) => t!("agent-waiting", what = what.as_str()),
                    crate::agent::AgentState::Done => t!("agent-done"),
                });
            }
        }
        let middle = parts.join(" · ");
        let summary = t!("status-summary", projects = ws.projects.len(), sessions = ws.tabs.len());
        let windows = t!("status-windows", count = ws.windows.len());
        let problems = (!ws.problems.is_empty()).then(|| t!("status-problems", count = ws.problems.len()));
        let color = project.map(|p| ws.palette(p.color, cx));
        let theme = cx.theme();
        h_flex()
            .items_center()
            .gap(px(16.))
            .px(px(12.))
            .h(px(26.))
            .flex_none()
            .bg(theme.status_bar)
            .border_t_1()
            .border_color(theme.status_bar_border)
            .font_family(theme.mono_font_family.clone())
            .text_xs()
            .text_color(theme.muted_foreground)
            .overflow_hidden()
            .child(SharedString::from(summary))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .when_some(color, |el, color| {
                        el.child(div().w(px(7.)).h(px(7.)).rounded(px(2.)).bg(color).flex_none()).text_color(color)
                    })
                    .child(SharedString::from(middle)),
            )
            .child(div().flex_1())
            .when_some(self.notice.clone(), |el, text| el.child(div().text_color(theme.warning).child(SharedString::from(text))))
            .when_some(problems, |el, text| el.child(div().text_color(theme.warning).child(SharedString::from(text))))
            .child(SharedString::from(windows))
            .into_any_element()
    }
}

/// The switcher's rows, most recently shown first, with everything a person
/// might type to find one.
fn switcher_entries(workspace: &Entity<Workspace>, here: WindowId, cx: &App) -> (Vec<TabId>, Vec<CommandItem>) {
    let ws = workspace.read(cx);
    let mut tabs: Vec<(&TabId, &crate::workspace::Tab)> = ws.tabs.iter().collect();
    tabs.sort_by(|(a_id, a), (b_id, b)| b.last_active.cmp(&a.last_active).then(a_id.cmp(b_id)));
    let muted = cx.theme().muted_foreground;
    let mut order = Vec::new();
    let mut items = Vec::new();
    for (id, tab) in tabs {
        // A free session is found by its folder, a project one by its project.
        let project = tab.home.as_ref().and_then(|h| ws.projects.get(h)).map(|p| p.name.clone()).unwrap_or_else(|| short_path(&tab.cwd));
        let branch = tab.branch.clone().unwrap_or_default();
        let cwd = tab.cwd.to_string_lossy().into_owned();
        let title = match ws.config.projects.live_title {
            LiveTitle::Never => String::new(),
            LiveTitle::Tooltip => tab.title.clone(),
        };
        let label = tab.label();
        let mut detail = project.clone();
        if !branch.is_empty() {
            detail.push_str(" · ");
            detail.push_str(&branch);
        }
        match tab.window {
            Some(w) if w != here => {
                detail.push_str(" · ");
                detail.push_str(&t!("session-in-window", n = w.0));
            }
            None => {
                detail.push_str(" · ");
                detail.push_str(&t!("session-not-open"));
            }
            _ => {}
        }
        let color = tab.home.as_ref().and_then(|h| ws.projects.get(h)).map(|p| ws.palette(p.color, cx)).unwrap_or(muted);
        let (label_for_row, detail_for_row) = (SharedString::from(label.clone()), SharedString::from(detail));
        order.push(*id);
        items.push(
            CommandItem::new()
                .label(SharedString::from(label))
                .keywords([project, branch, cwd, title].into_iter().filter(|s| !s.is_empty()))
                .child(move |_, _| {
                    h_flex()
                        .gap(px(8.))
                        .items_center()
                        .w_full()
                        .child(div().w(px(7.)).h(px(7.)).rounded_full().bg(color).flex_none())
                        .child(div().text_sm().whitespace_nowrap().overflow_hidden().child(label_for_row.clone()))
                        .child(div().flex_1().min_w_0().text_xs().text_color(muted).whitespace_nowrap().overflow_hidden().child(detail_for_row.clone()))
                }),
        );
    }
    (order, items)
}

impl Render for WindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bounds = window.bounds();
        let current = [
            f32::from(bounds.origin.x),
            f32::from(bounds.origin.y),
            f32::from(bounds.size.width),
            f32::from(bounds.size.height),
        ];
        let recorded = self.workspace.read(cx).windows.get(&self.id).map(|r| r.bounds);
        if recorded.is_some_and(|r| r != current) {
            let workspace = self.workspace.clone();
            let id = self.id;
            window.defer(cx, move |_, cx| {
                workspace.update(cx, |ws, cx| ws.window_bounds_changed(id, current, cx));
            });
        }

        let sheet_layer = Root::render_sheet_layer(window, cx);
        let dialog_layer = Root::render_dialog_layer(window, cx);
        let notification_layer = Root::render_notification_layer(window, cx);
        let title_bar = self.render_title_bar(cx);
        let status = self.render_status(cx);

        v_flex()
            .id("window")
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .key_context("Workspace")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_new_terminal))
            .on_action(cx.listener(Self::on_close_tab))
            .on_action(cx.listener(Self::on_split_right))
            .on_action(cx.listener(Self::on_split_down))
            .on_action(cx.listener(Self::on_detach))
            .on_action(cx.listener(Self::on_move_tab_to_window))
            .on_action(cx.listener(Self::on_toggle_projects))
            .on_action(cx.listener(Self::on_focus_projects))
            .on_action(cx.listener(Self::on_new_project))
            .on_action(cx.listener(Self::on_new_project_from_session))
            .on_action(cx.listener(Self::on_move_session))
            .on_action(cx.listener(Self::on_toggle_git))
            .on_action(cx.listener(Self::on_toggle_left))
            .on_action(cx.listener(Self::on_toggle_right))
            .on_action(cx.listener(Self::on_toggle_bottom))
            .on_action(cx.listener(Self::on_select_theme))
            .on_action(cx.listener(Self::on_select_mode))
            .on_action(cx.listener(Self::on_palette))
            .on_action(cx.listener(Self::on_switch_session))
            .on_action(cx.listener(Self::on_quit))
            .on_drag_move(cx.listener(Self::on_drag_move))
            .on_drag_move(cx.listener(Self::on_session_drag_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_drop_inside))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_drop_outside))
            .child(title_bar)
            .child(div().relative().flex_1().min_h_0().overflow_hidden().child(self.dock.clone()))
            .child(status)
            .children(sheet_layer)
            .children(dialog_layer)
            .children(notification_layer)
    }
}
