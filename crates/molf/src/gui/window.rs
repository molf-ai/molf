//! One window: a title bar, the dock with molf's panels and tabs in it, and a
//! status bar (W23).
//!
//! The view owns no model. The dock owns the layout — tabs, splits, docks and
//! the dragging between them — and says what it did through the panels' hooks.
//! The workspace owns everything else. Any window is a full one: a torn-off
//! window has the same three docks and answers the same commands.

use gpui::{
    AnyElement, App, Context, DragMoveEvent, Entity, FocusHandle, Focusable as _, FontWeight, MouseButton, MouseUpEvent, Pixels, Point,
    SharedString, Subscription, Window, div, prelude::*, px,
};
use gpui_component::{
    ActiveTheme as _, IconName, Root, Sizable as _, TitleBar,
    button::{Button, ButtonVariants as _},
    dock::{DockArea, DockEvent, DockLayout, DockPlacement, DragPanel, InsertTarget, PanelId, panel_handle},
    h_flex,
    menu::DropdownMenu as _,
    v_flex,
};
use molf_keymap::registry::{
    AppearanceMode,
    actions::{appearance::*, workspace::*},
};
use molf_proto::AgentState;
use molf_settings::gui::{DockSide, Mode};

use super::{
    dock_ops,
    dock_skin::MolfSkin,
    panels::{
        BuildingWindow, PanelKind,
        files::FilesPanel,
        git::GitPanel,
        projects::{DragSession, ProjectsPanel},
    },
    state::{TabId, WindowId},
    workspace::{LinkState, Notice, Source, SplitFrom, Tab, Workspace, short_path},
};
use crate::{t, themes};

pub struct WindowView {
    pub id: WindowId,
    pub workspace: Entity<Workspace>,
    pub dock: Entity<DockArea>,
    focus: FocusHandle,
    /// The last thing worth saying in the status bar.
    notice: Option<String>,
    /// The dock's own tab drag, watched from the window root: the dock knows
    /// nothing outside itself, so a release beyond the window is ours to turn
    /// into a new window (W10), or into a move to another of our windows (W12).
    drag_panel: Option<PanelId>,
    drag_focus: Option<FocusHandle>,
    /// A row of the projects list dragged the same way (P28).
    drag_session: Option<molf_proto::SessionId>,
    _subscriptions: Vec<Subscription>,
}

fn placement_of(side: DockSide) -> DockPlacement {
    match side {
        DockSide::Left => DockPlacement::Left,
        DockSide::Right => DockPlacement::Right,
        DockSide::Bottom => DockPlacement::Bottom,
    }
}

impl WindowView {
    pub fn new(id: WindowId, workspace: Entity<Workspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (dock, groups) = MolfSkin::dock_area(SharedString::from(format!("molf-window-{}", id.0)), window, cx);

        workspace.update(cx, |ws, cx| ws.build_deferred_documents(id, window, cx));

        // The dock's build callbacks carry only the dock, and reading the dock
        // while it loads would panic — so the window says who it is first.
        cx.set_global(BuildingWindow(id));
        let (saved, sides, docks_closed) = {
            let ws = workspace.read(cx);
            let record = ws.windows.get(&id);
            let docks = ws.settings.settings().docks.clone();
            (
                record.and_then(|r| r.dock_state.clone()).and_then(|v| serde_json::from_value(v).ok()),
                docks,
                record.is_some_and(|r| r.docks_closed),
            )
        };
        let loaded = saved.and_then(|state| dock.update(cx, |dock, cx| dock.load(state, window, cx).ok()));
        // Tabs of the saved layout whose sessions are gone (W27).
        let gone = std::mem::take(&mut cx.default_global::<super::tabs::GonePanels>().0);
        dock.update(cx, |dock, cx| {
            for panel in gone {
                dock.remove_panel(panel, window, cx);
            }
        });
        if loaded.is_none() {
            let projects = cx.new(|cx| ProjectsPanel::new(id, workspace.clone(), window, cx));
            let files = cx.new(|cx| FilesPanel::new(id, workspace.clone(), window, cx));
            let git = cx.new(|cx| GitPanel::new(id, workspace.clone(), window, cx));
            dock.update(cx, |dock, cx| {
                dock.set_center(DockLayout::tabs(), window, cx);
                // Panels that share a side share its dock as tabs; Files is
                // the one in front on the left (UX2).
                let mut layouts: Vec<(DockPlacement, DockLayout)> = Vec::new();
                let mut place = |side: DockSide, panel: std::sync::Arc<dyn gpui_component::dock::BasePanelView>, cx: &App| {
                    let placement = placement_of(side);
                    match layouts.iter().position(|(p, _)| *p == placement) {
                        Some(ix) => {
                            let (_, layout) = layouts.remove(ix);
                            layouts.insert(ix, (placement, layout.panel_view(panel, cx)));
                        }
                        None => layouts.push((placement, DockLayout::tabs().panel_view(panel, cx))),
                    }
                };
                place(sides.files, panel_handle(files), cx);
                place(sides.projects, panel_handle(projects), cx);
                place(sides.git, panel_handle(git), cx);
                for (placement, layout) in layouts {
                    dock.set_dock(placement, layout, window, cx);
                    dock.set_dock_size(placement, if placement == DockPlacement::Right { px(340.) } else { px(280.) }, window, cx);
                }
                for placement in [DockPlacement::Left, DockPlacement::Right, DockPlacement::Bottom] {
                    dock.set_dock_collapsible(placement, true, window, cx);
                    // Git starts hidden (UX2); a torn-off window starts with
                    // every dock folded (W23).
                    let fold = docks_closed || placement == placement_of(sides.git) && placement != placement_of(sides.files);
                    if fold && dock.is_dock_open(placement) {
                        dock.toggle_dock(placement, window, cx);
                    }
                }
            });
        }

        // Tabs that were waiting for this dock: the first terminal of a fresh
        // window, a tab carried here from another one, a restored session the
        // saved layout did not mention.
        let this = cx.weak_entity();
        let pending = workspace.update(cx, |ws, _| ws.window_registered(id, this, dock.clone(), groups));
        let panels: Vec<_> = {
            let ws = workspace.read(cx);
            pending.iter().filter_map(|(tab, split)| ws.tabs.get(tab).map(|t| (t.panel.clone(), *split))).collect()
        };
        let in_dock: Vec<PanelId> = dock.read(cx).layout(DockPlacement::Center).map(|t| t.panels().collect()).unwrap_or_default();
        dock.update(cx, |dock, cx| {
            for (panel, _) in panels {
                let handle = panel_handle(panel);
                if !in_dock.contains(&handle.panel_id(cx)) {
                    dock.add_panel_view(handle, DockPlacement::Center, None, window, cx);
                }
            }
        });

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.observe(&workspace, |_, _, cx| cx.notify()));
        subscriptions.push(cx.subscribe(&workspace, |this, _, notice: &Notice, cx| {
            this.notice = Some(notice.0.clone());
            cx.notify();
        }));
        subscriptions.push(cx.subscribe_in(&dock, window, |this, _, event: &DockEvent, _, cx| {
            // Fires on every edit, including each move of a drag: the writer
            // behind `save` debounces (W17).
            if matches!(event, DockEvent::LayoutChanged) {
                this.workspace.update(cx, |ws, cx| ws.save(cx));
            }
        }));
        // GPUI's own signal for the desktop's light/dark choice (T12).
        subscriptions.push(window.observe_window_appearance({
            let workspace = workspace.clone();
            move |window, cx| {
                let appearance = window.appearance();
                let settings = workspace.read(cx).settings.settings().appearance.clone();
                themes::apply(&settings, appearance, cx);
                workspace.update(cx, |ws, cx| ws.settings_changed(cx));
            }
        }));
        subscriptions.push(cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                let id = this.id;
                this.workspace.update(cx, |ws, cx| ws.window_focused(id, cx));
            }
            cx.notify();
        }));
        window.on_window_should_close(cx, {
            let workspace = workspace.clone();
            move |_, cx| {
                workspace.update(cx, |ws, cx| ws.window_closed(id, cx));
                true
            }
        });

        // A window nobody has clicked in yet still answers its keys: without a
        // focused node GPUI dispatches to the root alone, and every command of
        // the window would be dead until the first click.
        let this = cx.weak_entity();
        window.defer(cx, move |window, cx| {
            let _ = this.update(cx, |view, cx| view.focus_active_tab(window, cx));
        });

        Self {
            id,
            workspace,
            dock,
            focus: cx.focus_handle(),
            notice: None,
            drag_panel: None,
            drag_focus: None,
            drag_session: None,
            _subscriptions: subscriptions,
        }
    }

    /// The panels register themselves with the window's record when the dock
    /// builds them — from a saved layout or fresh — so they are found there.
    fn projects_panel(&self, cx: &App) -> Option<Entity<ProjectsPanel>> {
        self.workspace.read(cx).windows.get(&self.id)?.projects_panel.clone()?.upgrade()
    }

    fn files_panel(&self, cx: &App) -> Option<Entity<FilesPanel>> {
        self.workspace.read(cx).windows.get(&self.id)?.files_panel.clone()?.upgrade()
    }

    fn with_ws<R>(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut Workspace, &mut Context<Workspace>) -> R) -> R {
        self.workspace.update(cx, f)
    }

    fn active_tab(&self, cx: &App) -> Option<TabId> {
        self.workspace.read(cx).windows.get(&self.id).and_then(|r| r.active_tab)
    }

    fn active_panel(&self, cx: &App) -> Option<PanelId> {
        let ws = self.workspace.read(cx);
        let tab = self.active_tab(cx).and_then(|t| ws.tabs.get(&t))?;
        Some(panel_handle(tab.panel.clone()).panel_id(cx))
    }

    /// Nothing is shown in this window any more: the list, if it is open, is
    /// where the sessions are; else the window root, so that every key still
    /// reaches its handler (D23).
    pub fn focus_after_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.projects_panel(cx) {
            Some(panel) if self.panel_is_open(PanelKind::Projects, cx) => {
                // An open dock can have Files or Git selected. Focusing its
                // hidden Projects tab would leave no rendered keyboard target.
                self.reveal(PanelKind::Projects, window, cx);
                panel.update(cx, |panel, cx| panel.focus_list(window, cx));
            }
            _ => window.focus(&self.focus, cx),
        }
    }

    // ------------------------------------------------------------ dock panels

    /// Where a panel of this kind sits in this window's dock, or where the
    /// settings put it when it is nowhere yet.
    fn placement_of_panel(&self, kind: PanelKind, cx: &App) -> DockPlacement {
        let dock = self.dock.read(cx);
        for placement in [DockPlacement::Left, DockPlacement::Right, DockPlacement::Bottom] {
            let found = dock
                .layout(placement)
                .map(|tree| tree.panels().any(|id| dock.panel(id).is_some_and(|p| p.panel_name(cx) == kind.name())))
                .unwrap_or(false);
            if found {
                return placement;
            }
        }
        let docks = &self.workspace.read(cx).settings.settings().docks;
        placement_of(match kind {
            PanelKind::Projects => docks.projects,
            PanelKind::Files => docks.files,
            PanelKind::Git => docks.git,
        })
    }

    fn panel_is_open(&self, kind: PanelKind, cx: &App) -> bool {
        self.dock.read(cx).is_dock_open(self.placement_of_panel(kind, cx))
    }

    fn toggle(&mut self, placement: DockPlacement, window: &mut Window, cx: &mut Context<Self>) {
        self.dock.update(cx, |dock, cx| dock.toggle_dock(placement, window, cx));
    }

    /// Brings a dock panel to the front of its dock, opening the dock.
    fn reveal(&mut self, kind: PanelKind, window: &mut Window, cx: &mut Context<Self>) {
        let placement = self.placement_of_panel(kind, cx);
        self.dock.update(cx, |dock, cx| {
            if !dock.is_dock_open(placement) {
                dock.toggle_dock(placement, window, cx);
            }
            let panel = dock
                .layout(placement)
                .and_then(|tree| tree.panels().find(|id| dock.panel(*id).is_some_and(|p| p.panel_name(cx) == kind.name())));
            if let Some(panel) = panel
                && let Some(node) = dock.layout(placement).and_then(|tree| tree.find_panel_node(panel))
            {
                let ix = match dock.layout(placement).and_then(|t| t.find_node(node)).map(|n| n.kind()) {
                    Some(gpui_component::dock::PaneRef::Tabs { panels, .. }) => panels.iter().position(|p| *p == panel),
                    _ => None,
                };
                dock.move_panel(panel, InsertTarget::Tabs { node, ix, activate: true }, window, cx);
            }
        });
    }

    // ------------------------------------------------------------ dragging out

    fn on_drag_move(&mut self, event: &DragMoveEvent<DragPanel>, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_drag(window, cx);
        self.drag_panel = Some(event.drag(cx).panel());
    }

    fn on_session_drag_move(&mut self, event: &DragMoveEvent<DragSession>, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_drag(window, cx);
        self.drag_session = Some(event.drag(cx).session);
    }

    fn begin_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.drag_focus.is_none() {
            self.drag_focus = window.focused(cx);
            // A focused input or terminal must not consume the drag's Escape.
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    fn on_cancel_drag(&mut self, _: &CancelDrag, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_active_drag(window);
        self.drag_panel = None;
        self.drag_session = None;
        if let Some(focus) = self.drag_focus.take() { window.focus(&focus, cx); }
        cx.notify();
    }

    fn on_drop_inside(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.button != MouseButton::Left { return; }
        let previous_focus = self.drag_focus.take();
        cx.notify();
        let panel = self.drag_panel.take();
        let session = self.drag_session.take();
        if let Some(panel) = panel {
            let dock = self.dock.downgrade();
            // Capture runs even when a tab strip or edge target consumes the
            // drop. Focus only after that target has finished moving the panel.
            window.defer(cx, move |window, cx| {
                if let Some(dock) = dock.upgrade() {
                    if let Some(panel) = dock.read(cx).panel(panel) {
                        window.focus(&panel.focus_handle(cx), cx);
                    }
                }
            });
        } else if session.is_some() {
            // Filing a session changes its home, not the keyboard destination.
            window.defer(cx, move |window, cx| {
                if let Some(focus) = previous_focus { window.focus(&focus, cx); }
            });
        }
    }

    /// Released outside the window root, which is the window itself (W22).
    fn on_drop_outside(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.drag_focus = None;
        let panel = self.drag_panel.take();
        let session = self.drag_session.take();
        if panel.is_none() && session.is_none() {
            return;
        }
        let area = window.viewport_size();
        let p: Point<Pixels> = event.position;
        if p.x >= px(0.) && p.y >= px(0.) && p.x <= area.width && p.y <= area.height {
            return;
        }
        // Global from the window's origin plus the local point. Exact on X11;
        // on Wayland the compositor places the window anyway.
        let origin = window.bounds().origin;
        let global = (f32::from(origin.x + p.x), f32::from(origin.y + p.y));
        let here = self.id;
        self.with_ws(cx, |ws, cx| {
            let tab = match (panel, session) {
                (Some(panel), _) => ws.tabs.values().find(|t| panel_handle(t.panel.clone()).panel_id(cx) == panel).map(|t| t.id),
                (None, Some(session)) => {
                    if ws.tab_of(session).and_then(|t| t.window).is_none() {
                        ws.show_session(session, here, None, cx);
                    }
                    ws.tab_of(session).map(|t| t.id)
                }
                _ => None,
            };
            let Some(tab) = tab else { return };
            // Over another of our windows: it moves there. Anywhere else: a
            // window of its own at that spot.
            let over = ws.windows.iter().find(|(id, record)| {
                let [x, y, w, h] = record.bounds;
                **id != here && global.0 >= x && global.0 <= x + w && global.1 >= y && global.1 <= y + h
            });
            match over.map(|(id, _)| *id) {
                Some(target) => ws.move_tab(tab, target, cx),
                None => ws.detach(tab, Some(global), cx),
            }
        });
    }

    // ------------------------------------------------------------ actions: tabs

    fn source(&self, cx: &App) -> Source {
        let ws = self.workspace.read(cx);
        ws.source_of(self.active_tab(cx)).unwrap_or_else(|| {
            // An empty window: the Files root if there is one, else where molf
            // was started (P31).
            let root = ws.windows.get(&self.id).and_then(|r| r.files.root.clone());
            Source { cwd: root.unwrap_or_else(super::workspace::home_dir), home: None }
        })
    }

    fn on_new_terminal(&mut self, _: &NewTerminal, _: &mut Window, cx: &mut Context<Self>) {
        let (id, source) = (self.id, self.source(cx));
        self.with_ws(cx, |ws, cx| ws.new_terminal(id, source, None, cx));
    }

    fn split(&mut self, placement: gpui_component::Placement, cx: &mut Context<Self>) {
        let (id, source) = (self.id, self.source(cx));
        let split = self.active_tab(cx).map(|beside| SplitFrom { beside, placement });
        self.with_ws(cx, |ws, cx| ws.new_terminal(id, source, split, cx));
    }

    fn on_split_right(&mut self, _: &SplitRight, _: &mut Window, cx: &mut Context<Self>) {
        self.split(gpui_component::Placement::Right, cx);
    }

    fn on_split_down(&mut self, _: &SplitDown, _: &mut Window, cx: &mut Context<Self>) {
        self.split(gpui_component::Placement::Bottom, cx);
    }

    /// "Close tab": a terminal's session runs on in the list (D23).
    fn on_close_tab(&mut self, _: &CloseTab, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_tab(cx) {
            self.with_ws(cx, |ws, cx| ws.close_tab(tab, cx));
        }
    }

    /// Tear off, or — from a window holding one tab — put it back (W22).
    fn on_detach(&mut self, _: &DetachTab, _: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab(cx) else { return };
        let id = self.id;
        self.with_ws(cx, |ws, cx| match ws.reattach_target(id) {
            Some(target) => ws.move_tab(tab, target, cx),
            None => ws.detach(tab, None, cx),
        });
    }

    fn on_move_tab_to_window(&mut self, action: &MoveTabToWindow, _: &mut Window, cx: &mut Context<Self>) {
        let (tab, target) = (TabId(action.tab), WindowId(action.window));
        self.with_ws(cx, |ws, cx| ws.move_tab(tab, target, cx));
    }

    fn step_tab(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.active_panel(cx) else { return };
        self.dock.update(cx, |dock, cx| {
            let Some(group) = dock_ops::group_of(dock, panel) else { return };
            let count = group.panels.len() as isize;
            // Round the strip: past the last tab is the first (W24).
            let next = (group.active as isize + delta).rem_euclid(count) as usize;
            dock_ops::activate(dock, group.panels[next], window, cx);
        });
    }

    fn on_next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        self.step_tab(1, window, cx);
    }

    fn on_previous_tab(&mut self, _: &PreviousTab, window: &mut Window, cx: &mut Context<Self>) {
        self.step_tab(-1, window, cx);
    }

    fn on_activate_tab(&mut self, action: &ActivateTab, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.active_panel(cx) else { return };
        let n = action.0 as usize;
        self.dock.update(cx, |dock, cx| {
            let Some(group) = dock_ops::group_of(dock, panel) else { return };
            // Nine is "the last one", whatever its number (K8).
            let ix = if n >= 9 { group.panels.len().saturating_sub(1) } else { n.saturating_sub(1) };
            if let Some(target) = group.panels.get(ix) {
                dock_ops::activate(dock, *target, window, cx);
            }
        });
    }

    fn move_tab_by(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.active_panel(cx) else { return };
        self.dock.update(cx, |dock, cx| {
            let Some(group) = dock_ops::group_of(dock, panel) else { return };
            let Some(ix) = group.panels.iter().position(|p| *p == panel) else { return };
            let to = ix as isize + delta;
            if to >= 0 && (to as usize) < group.panels.len() {
                dock_ops::reorder(dock, panel, to as usize, window, cx);
            }
        });
    }

    fn on_move_tab_left(&mut self, _: &MoveTabLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.move_tab_by(-1, window, cx);
    }

    fn on_move_tab_right(&mut self, _: &MoveTabRight, window: &mut Window, cx: &mut Context<Self>) {
        self.move_tab_by(1, window, cx);
    }

    /// The group lying in a direction from the active one, by geometry (W24).
    fn neighbour(&self, direction: molf_keymap::registry::Direction, cx: &App) -> Option<(PanelId, gpui_component::dock::NodeId, Option<gpui_component::dock::NodeId>)> {
        let panel = self.active_panel(cx)?;
        let dock = self.dock.read(cx);
        let here = dock_ops::group_of(dock, panel)?.node;
        let live = dock_ops::center_groups(dock);
        let ws = self.workspace.read(cx);
        let bounds = ws.windows.get(&self.id)?.groups.borrow();
        Some((panel, here, dock_ops::neighbour(&bounds, &live, here, direction)))
    }

    fn on_focus_pane(&mut self, action: &FocusPane, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, _, Some(target))) = self.neighbour(action.dir, cx) else { return };
        if let Some(handle) = dock_ops::group_focus(self.dock.read(cx), target, cx) {
            window.focus(&handle, cx);
        }
    }

    /// Into the neighbouring group; with no neighbour there, a split on that
    /// side — dropping on an edge, from the keyboard (W7).
    fn on_move_tab_to_pane(&mut self, action: &MoveTabToPane, window: &mut Window, cx: &mut Context<Self>) {
        let Some((panel, here, target)) = self.neighbour(action.dir, cx) else { return };
        let placement = dock_ops::placement(action.dir);
        self.dock.update(cx, |dock, cx| match target {
            Some(node) => dock.move_panel(panel, InsertTarget::Tabs { node, ix: None, activate: true }, window, cx),
            None => {
                // Splitting off the only tab of a group would move it nowhere.
                if dock_ops::group_at(dock, here).is_some_and(|g| g.panels.len() > 1) {
                    dock.move_panel(panel, InsertTarget::Split { node: here, placement, size: None }, window, cx);
                }
            }
        });
    }

    // ------------------------------------------------------------ actions: panels

    fn on_toggle_projects(&mut self, _: &ToggleProjects, window: &mut Window, cx: &mut Context<Self>) {
        let placement = self.placement_of_panel(PanelKind::Projects, cx);
        self.toggle(placement, window, cx);
    }

    /// The keyboard's way into the list: open it if hidden and put the cursor
    /// there; from inside the list, hide it and go back to the terminal (P18).
    fn on_focus_projects(&mut self, _: &FocusProjects, window: &mut Window, cx: &mut Context<Self>) {
        let in_list = self.projects_panel(cx).is_some_and(|p| p.read(cx).has_focus(window, cx));
        if in_list {
            let placement = self.placement_of_panel(PanelKind::Projects, cx);
            if self.dock.read(cx).is_dock_open(placement) {
                self.toggle(placement, window, cx);
            }
            self.focus_active_tab(window, cx);
            return;
        }
        self.reveal(PanelKind::Projects, window, cx);
        if let Some(panel) = self.projects_panel(cx) {
            panel.update(cx, |panel, cx| panel.focus_list(window, cx));
        }
    }

    pub fn focus_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.active_tab(cx).and_then(|t| self.workspace.read(cx).tabs.get(&t).map(|t| t.panel.clone()));
        let focus = panel.map(|panel| panel.focus_handle(cx)).or_else(|| {
            // Dock activation is reported after layout changes. Closing a
            // document can reach here before Workspace knows its successor.
            let dock = self.dock.read(cx);
            dock_ops::center_groups(dock).into_iter().find_map(|group| dock_ops::group_focus(dock, group, cx))
        });
        window.focus(focus.as_ref().unwrap_or(&self.focus), cx);
    }

    fn on_toggle_files(&mut self, _: &ToggleFiles, window: &mut Window, cx: &mut Context<Self>) {
        let placement = self.placement_of_panel(PanelKind::Files, cx);
        self.toggle(placement, window, cx);
    }

    fn on_focus_files(&mut self, _: &FocusFiles, window: &mut Window, cx: &mut Context<Self>) {
        self.reveal(PanelKind::Files, window, cx);
        if let Some(panel) = self.files_panel(cx) {
            panel.update(cx, |panel, cx| panel.focus_tree(window, cx));
        }
    }

    fn on_toggle_git(&mut self, _: &ToggleGit, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel_is_open(PanelKind::Git, cx) {
            let placement = self.placement_of_panel(PanelKind::Git, cx);
            self.toggle(placement, window, cx);
        } else {
            self.reveal(PanelKind::Git, window, cx);
            let panel = self.workspace.read(cx).windows.get(&self.id).and_then(|record| record.git_panel.as_ref()).and_then(|panel| panel.upgrade());
            if let Some(panel) = panel { window.focus(&panel.focus_handle(cx), cx); }
        }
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

    // ------------------------------------------------------------ actions: the rest

    fn on_move_session(&mut self, _: &molf_keymap::actions::projects::MoveSession, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.active_tab(cx).and_then(|id| self.workspace.read(cx).tabs.get(&id).and_then(|tab| tab.session()));
        if let Some(session) = session {
            super::dialogs::move_picker(self.workspace.clone(), self.id, session, window, cx);
        }
    }

    fn on_new_project(&mut self, _: &NewProject, window: &mut Window, cx: &mut Context<Self>) {
        super::dialogs::new_project(self.workspace.clone(), self.id, None, window, cx);
    }

    fn on_palette(&mut self, _: &CommandPalette, window: &mut Window, cx: &mut Context<Self>) {
        super::palette::open(self.workspace.clone(), self.id, self.focus.clone(), window, cx);
    }

    fn on_switch_session(&mut self, _: &SwitchSession, window: &mut Window, cx: &mut Context<Self>) {
        super::switcher::open(self.workspace.clone(), self.id, window, cx);
    }

    fn on_open_window(&mut self, _: &OpenWindow, _: &mut Window, cx: &mut Context<Self>) {
        let source = self.source(cx);
        self.with_ws(cx, |ws, cx| {
            let id = ws.add_window([160., 120., 1280., 800.], cx);
            ws.new_terminal(id, Source { cwd: source.cwd, home: None }, None, cx);
        });
    }

    fn on_close_window(&mut self, _: &CloseWindow, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        self.with_ws(cx, |ws, cx| ws.window_closed(id, cx));
        window.remove_window();
    }

    fn on_quit(&mut self, _: &Quit, _: &mut Window, cx: &mut Context<Self>) {
        self.with_ws(cx, |ws, cx| ws.quit(cx));
    }

    fn on_quit_and_stop(&mut self, _: &QuitAndStopSessions, window: &mut Window, cx: &mut Context<Self>) {
        super::dialogs::confirm_stop_everything(self.workspace.clone(), window, cx);
    }

    fn on_open_settings(&mut self, _: &molf_keymap::registry::actions::settings::Open, _: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        self.with_ws(cx, |ws, cx| ws.open_document(id, super::state::TabAddress::Settings, false, cx));
    }

    fn on_open_keymap(&mut self, _: &molf_keymap::registry::actions::keymap::Open, _: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        self.with_ws(cx, |ws, cx| ws.open_document(id, super::state::TabAddress::Keymap, false, cx));
    }

    /// "Open settings.json": the file in whatever the desktop opens it with,
    /// on this machine — no text editor of our own for the sake of it (S14).
    fn on_open_settings_file(&mut self, _: &molf_keymap::registry::actions::settings::OpenFile, _: &mut Window, cx: &mut Context<Self>) {
        let path = self.workspace.read(cx).dirs.settings_file();
        open_config_file(&path, NEW_SETTINGS_FILE, cx);
    }

    fn on_open_keymap_file(&mut self, _: &molf_keymap::registry::actions::keymap::OpenFile, _: &mut Window, cx: &mut Context<Self>) {
        let path = self.workspace.read(cx).dirs.keymap_file();
        open_config_file(&path, molf_keymap::edit::NEW_FILE, cx);
    }

    fn on_select_theme(&mut self, action: &SelectTheme, window: &mut Window, cx: &mut Context<Self>) {
        super::appearance::select_theme(&self.workspace, &action.name, window, cx);
    }

    fn on_select_mode(&mut self, action: &SelectMode, window: &mut Window, cx: &mut Context<Self>) {
        super::appearance::select_mode(&self.workspace, action.mode, window, cx);
    }

    // ------------------------------------------------------------ pieces

    fn render_title_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let (title, subtitle, window_label, mode, can_reattach) = {
            let ws = self.workspace.read(cx);
            let session = self.active_tab(cx).and_then(|t| ws.tabs.get(&t)).and_then(Tab::session).and_then(|s| ws.session(s));
            let project = session.and_then(|s| s.home.as_ref()).and_then(|h| ws.project(h.as_path()));
            // A project session is titled by its project, a free one by its
            // own name.
            let title = project.map(|p| p.name.clone()).or_else(|| session.map(|s| s.name.clone())).unwrap_or_else(|| t!("window-title"));
            let subtitle = session
                .map(|s| match &s.branch {
                    Some(branch) => t!("session-folder-branch", folder = short_path(s.cwd.as_path()), branch = branch.as_str()),
                    None => short_path(s.cwd.as_path()),
                })
                .unwrap_or_default();
            // The number the list calls this window by (P15).
            let window_label = (ws.windows.len() > 1).then(|| t!("session-in-window", n = self.id.0));
            let appearance = &ws.settings.settings().appearance;
            (title, subtitle, window_label, appearance.mode, ws.reattach_target(self.id).is_some())
        };
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let all_themes = themes::available(cx);
        let active_theme = if cx.theme().mode.is_dark() { cx.theme().dark_theme.name.clone() } else { cx.theme().light_theme.name.clone() };

        TitleBar::new()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(6.))
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(SharedString::from(title)))
                    .when_some(window_label, |el, label| {
                        el.child(div().text_xs().text_color(muted).px(px(6.)).rounded(px(4.)).border_1().border_color(border).child(SharedString::from(label)))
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
                                .on_click(cx.listener(|this, _, window, cx| this.on_detach(&DetachTab, window, cx))),
                        )
                    })
                    .child(
                        Button::new("switch-session")
                            .icon(IconName::Search)
                            .small()
                            .ghost()
                            .tooltip_with_action(t!("cmd-workspace-switch-session"), &SwitchSession, None)
                            .on_click(cx.listener(|this, _, window, cx| this.on_switch_session(&SwitchSession, window, cx))),
                    )
                    .child(
                        Button::new("theme").icon(IconName::Palette).small().ghost().tooltip(t!("theme-menu")).dropdown_menu(move |menu, window, cx| {
                            let mut menu = menu.submenu(t!("theme-mode-menu"), window, cx, move |menu, _, _| {
                                menu.menu_with_check(t!("theme-mode-system"), mode == Mode::System, Box::new(SelectMode { mode: AppearanceMode::System }))
                                    .menu_with_check(t!("theme-mode-light"), mode == Mode::Light, Box::new(SelectMode { mode: AppearanceMode::Light }))
                                    .menu_with_check(t!("theme-mode-dark"), mode == Mode::Dark, Box::new(SelectMode { mode: AppearanceMode::Dark }))
                            }).separator();
                            for (name, _) in &all_themes {
                                let current = *name == active_theme;
                                menu = menu.menu_with_check(name.clone(), current, Box::new(SelectTheme { name: name.to_string() }));
                            }
                            menu.scrollable(true).max_h(px(520.))
                        }),
                    )
                    .child(
                        Button::new("toggle-left")
                            .icon(IconName::PanelLeft)
                            .small()
                            .ghost()
                            .tooltip_with_action(t!("cmd-workspace-toggle-left-dock"), &ToggleLeftDock, None)
                            .on_click(cx.listener(|this, _, window, cx| this.on_toggle_left(&ToggleLeftDock, window, cx))),
                    )
                    .child(
                        Button::new("toggle-git")
                            .icon(IconName::PanelRight)
                            .small()
                            .ghost()
                            .tooltip_with_action(t!("cmd-workspace-toggle-git"), &ToggleGit, None)
                            .on_click(cx.listener(|this, _, window, cx| this.on_toggle_git(&ToggleGit, window, cx))),
                    )
                    .child(
                        Button::new("settings")
                            .icon(IconName::Settings)
                            .small()
                            .ghost()
                            .tooltip_with_action(t!("cmd-settings-open"), &molf_keymap::registry::actions::settings::Open, None)
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(molf_keymap::registry::actions::settings::Open), cx)),
                    ),
            )
            .into_any_element()
    }

    /// Project and folder of the active terminal and what is known of its
    /// agent; never an active session invented for an empty window (W29).
    fn render_status(&self, cx: &Context<Self>) -> AnyElement {
        let ws = self.workspace.read(cx);
        let session = self.active_tab(cx).and_then(|t| ws.tabs.get(&t)).and_then(Tab::session).and_then(|s| ws.session(s));
        let project = session.and_then(|s| s.home.as_ref()).and_then(|h| ws.project(h.as_path()));
        // Each part is a whole string of its own; the separator between them
        // is layout, not language (L4).
        let mut parts: Vec<String> = Vec::new();
        if let Some(session) = session {
            if let Some(project) = project {
                parts.push(project.name.clone());
            }
            if let Some(branch) = &session.branch {
                parts.push(branch.clone());
            }
            if let Some(agent) = &session.agent {
                parts.push(t!("agent-present", name = agent.name.as_str()));
                parts.push(match agent.state {
                    AgentState::Working => t!("agent-working"),
                    AgentState::Waiting => t!("agent-waiting"),
                    AgentState::Done => t!("agent-done"),
                    AgentState::Present => t!("agent-idle"),
                    AgentState::Unknown => t!("agent-unknown"),
                });
            }
        }
        let link = match &ws.link_state {
            LinkState::Connected => None,
            LinkState::Connecting => Some((t!("daemon-connecting"), false)),
            LinkState::Reconnecting => Some((t!("daemon-lost"), false)),
            LinkState::Stopped => Some((t!("daemon-stopped"), true)),
            LinkState::Failed(_) => Some((t!("daemon-not-found", path = ws.dirs.socket().display().to_string(), log = ws.dirs.daemon_log().display().to_string()), true)),
        };
        let summary = t!("status-summary", projects = ws.map.projects.len(), sessions = ws.sessions.len());
        let windows = t!("status-windows", count = ws.windows.len());
        let problem_count = ws.problems.len() + ws.config_problems.len();
        let problems = (problem_count > 0).then(|| t!("status-problems", count = problem_count));
        let color = project.map(|p| ws.project_color(p.color, cx));
        let theme = cx.theme();
        let warning = theme.warning;
        let workspace = self.workspace.clone();
        h_flex()
            .items_center()
            .gap(px(16.))
            .px(px(12.))
            .h(px(26.))
            .flex_none()
            .bg(theme.status_bar)
            .border_t_1()
            .border_color(theme.status_bar_border)
            .text_xs()
            .text_color(theme.muted_foreground)
            .overflow_hidden()
            .child(SharedString::from(summary))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .when_some(color, |el, color| el.child(div().w(px(7.)).h(px(7.)).rounded(px(2.)).bg(color).flex_none()))
                    .children(parts.into_iter().map(SharedString::from)),
            )
            .child(div().flex_1())
            .when_some(link, |el, (text, can_start)| {
                el.child(div().text_color(warning).child(SharedString::from(text))).when(can_start, |el| {
                    el.child(
                        Button::new("start-daemon")
                            .label(t!("daemon-start"))
                            .xsmall()
                            .on_click(move |_, _, cx| workspace.update(cx, |ws, cx| ws.start_daemon(cx))),
                    )
                })
            })
            .when_some(self.notice.clone(), |el, text| el.child(div().text_color(warning).child(SharedString::from(text))))
            .when_some(problems, |el, text| el.child(div().text_color(warning).child(SharedString::from(text))))
            .child(SharedString::from(windows))
            .into_any_element()
    }
}

impl Render for WindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bounds = window.bounds();
        let current = [f32::from(bounds.origin.x), f32::from(bounds.origin.y), f32::from(bounds.size.width), f32::from(bounds.size.height)];
        if self.workspace.read(cx).windows.get(&self.id).is_some_and(|r| r.bounds != current) {
            let (workspace, id) = (self.workspace.clone(), self.id);
            // Told after this frame: nothing is updated from inside a render.
            window.defer(cx, move |_, cx| workspace.update(cx, |ws, cx| ws.window_bounds_changed(id, current, cx)));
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
            .key_context(if cx.has_active_drag() { "Workspace Dragging" } else { "Workspace" })
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_cancel_drag))
            .on_action(cx.listener(Self::on_new_terminal))
            .on_action(cx.listener(Self::on_close_tab))
            .on_action(cx.listener(Self::on_split_right))
            .on_action(cx.listener(Self::on_split_down))
            .on_action(cx.listener(Self::on_detach))
            .on_action(cx.listener(Self::on_move_tab_to_window))
            .on_action(cx.listener(Self::on_next_tab))
            .on_action(cx.listener(Self::on_previous_tab))
            .on_action(cx.listener(Self::on_activate_tab))
            .on_action(cx.listener(Self::on_move_tab_left))
            .on_action(cx.listener(Self::on_move_tab_right))
            .on_action(cx.listener(Self::on_focus_pane))
            .on_action(cx.listener(Self::on_move_tab_to_pane))
            .on_action(cx.listener(Self::on_toggle_projects))
            .on_action(cx.listener(Self::on_focus_projects))
            .on_action(cx.listener(Self::on_toggle_files))
            .on_action(cx.listener(Self::on_focus_files))
            .on_action(cx.listener(Self::on_toggle_git))
            .on_action(cx.listener(Self::on_toggle_left))
            .on_action(cx.listener(Self::on_toggle_right))
            .on_action(cx.listener(Self::on_toggle_bottom))
            .on_action(cx.listener(Self::on_new_project))
            .on_action(cx.listener(Self::on_move_session))
            .on_action(cx.listener(Self::on_palette))
            .on_action(cx.listener(Self::on_switch_session))
            .on_action(cx.listener(Self::on_open_window))
            .on_action(cx.listener(Self::on_close_window))
            .on_action(cx.listener(Self::on_quit))
            .on_action(cx.listener(Self::on_quit_and_stop))
            .on_action(cx.listener(Self::on_open_settings))
            .on_action(cx.listener(Self::on_open_keymap))
            .on_action(cx.listener(Self::on_open_settings_file))
            .on_action(cx.listener(Self::on_open_keymap_file))
            .on_action(cx.listener(Self::on_select_theme))
            .on_action(cx.listener(Self::on_select_mode))
            .on_drag_move(cx.listener(Self::on_drag_move))
            .on_drag_move(cx.listener(Self::on_session_drag_move))
            .capture_any_mouse_up(cx.listener(Self::on_drop_inside))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_drop_outside))
            .child(title_bar)
            .child(div().relative().flex_1().min_h_0().overflow_hidden().child(self.dock.clone()))
            .child(status)
            .children(sheet_layer)
            .children(dialog_layer)
            .children(notification_layer)
    }
}

/// What `settings.json` starts as: the schema line and nothing else. Copying the
/// defaults in would turn every one of them into the person's own override, and
/// tomorrow's better default would never reach them (S9).
const NEW_SETTINGS_FILE: &str = "{\n  \"$schema\": \"./schemas/settings.json\"\n}\n";

/// A file a person is about to edit has to exist first.
pub(super) fn open_config_file(path: &std::path::Path, initial: &str, cx: &mut App) {
    if !path.exists() {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, initial);
    }
    cx.open_with_system(path);
}
