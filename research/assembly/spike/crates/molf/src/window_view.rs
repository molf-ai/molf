//! One window: three docks, a tree of panes, a status bar.
//!
//! The view owns no model. It reads the workspace, draws its own record, and
//! turns every gesture into a workspace method — including the ones that end
//! up changing another window, because a tab left for it.

use std::{collections::BTreeMap, sync::Arc};

use gpui::{
    AnyElement, Context, DispatchPhase, Entity, FocusHandle, HitboxBehavior, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Size, Subscription,
    Window, canvas, div, prelude::*, px,
};
use molf_model::{
    DockSide, Docks, PaneId, PanelKind, TabId, WindowId,
    layout::{Axis, Direction, Rect, Tree},
};

use crate::{
    actions::*,
    panels,
    t,
    terminal_view::TerminalView,
    theme::Theme,
    workspace::Workspace,
};

pub const STATUS_H: f32 = 24.0;
pub const TAB_H: f32 = 30.0;
pub const HANDLE: f32 = 6.0;
pub const GAP: f32 = 4.0;
pub const HEADER_H: f32 = 28.0;

pub struct WindowView {
    pub id: WindowId,
    pub workspace: Entity<Workspace>,
    focus: FocusHandle,
    drag: Option<Drag>,
    /// A tab being carried by the mouse. Lives here, not in the workspace:
    /// the gesture belongs to the window it started in, wherever it ends.
    tab_drag: Option<TabDrag>,
    notice: Option<String>,
    _observe: Subscription,
}

struct TabDrag {
    tab: TabId,
    start: Point<Pixels>,
    /// A press is not a drag until the pointer has travelled a little.
    moved: bool,
    /// The pane under the pointer, for the highlight.
    over: Option<PaneId>,
}

enum Drag {
    Divider { path: Vec<usize>, index: usize, axis: Axis, extent: f32, last: Point<Pixels> },
    Dock { side: DockSide, last: Point<Pixels> },
}

#[derive(Clone)]
pub struct TabInfo {
    pub label: String,
    pub color: u8,
    pub view: Entity<TerminalView>,
    pub agent: Option<String>,
}

impl WindowView {
    pub fn new(id: WindowId, workspace: Entity<Workspace>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _observe = cx.observe(&workspace, |_, _, cx| cx.notify());
        Self { id, workspace, focus: cx.focus_handle(), drag: None, tab_drag: None, notice: None, _observe }
    }

    fn with_ws<R>(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut Workspace, &mut Context<Workspace>) -> R) -> R {
        self.workspace.update(cx, f)
    }

    /// The area the pane tree fills, from the window size and the docks.
    fn center(viewport: Size<Pixels>, docks: &Docks) -> Rect {
        center_rect(f32::from(viewport.width), f32::from(viewport.height), docks)
    }

    // ------------------------------------------------------------ tab drag

    fn drag_moved(&mut self, position: Point<Pixels>, viewport: Size<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.tab_drag else { return };
        if !drag.moved {
            let dx = f32::from(position.x - drag.start.x);
            let dy = f32::from(position.y - drag.start.y);
            if dx * dx + dy * dy < 16.0 {
                return;
            }
            drag.moved = true;
        }
        let id = self.id;
        let over = {
            let ws = self.workspace.read(cx);
            ws.pane_at(id, (f32::from(viewport.width), f32::from(viewport.height)), (f32::from(position.x), f32::from(position.y)))
        };
        if let Some(drag) = &mut self.tab_drag
            && drag.over != over
        {
            drag.over = over;
            cx.notify();
        }
    }

    /// The pointer came up. Over one of our windows: the tab goes into the
    /// pane there. Over none of them: the tab becomes a window where the
    /// pointer is (W10). All arithmetic — windows live in one process and
    /// their bounds are known (research/window-drag).
    fn drag_dropped(&mut self, global: (f32, f32), cx: &mut Context<Self>) {
        let Some(drag) = self.tab_drag.take() else { return };
        cx.notify();
        if !drag.moved {
            return;
        }
        let id = self.id;
        self.with_ws(cx, |ws, cx| match ws.window_at(global) {
            Some((window, local)) => {
                if let Some(pane) = ws.pane_at_bounds(window, local) {
                    ws.attach(drag.tab, window, pane, None, cx);
                }
            }
            None => ws.detach(id, drag.tab, Some(global), cx),
        });
    }

    /// While a tab is carried: a hitbox over the whole window, the pointer
    /// captured on it **every frame** (ids are fresh per frame), and the
    /// move/up listeners at window level so events outside the window still
    /// arrive — the two findings of research/window-drag, verbatim.
    fn render_drag_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.tab_drag.as_ref()?;
        let entity = cx.entity().downgrade();
        Some(
            canvas(
                |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                move |_, hitbox, window, _| {
                    window.capture_pointer(hitbox.id);
                    let viewport = window.viewport_size();
                    let origin = window.bounds().origin;

                    let on_move = entity.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase != DispatchPhase::Bubble {
                            return;
                        }
                        let position = event.position;
                        let _ = on_move.update(cx, |this, cx| this.drag_moved(position, viewport, cx));
                    });

                    let on_up = entity.clone();
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                        if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                            return;
                        }
                        let global = (f32::from(origin.x + event.position.x), f32::from(origin.y + event.position.y));
                        let on_up = on_up.clone();
                        // Deferred: the handler runs inside this window's
                        // update, and the drop may touch another window.
                        cx.defer(move |cx| {
                            let _ = on_up.update(cx, |this, cx| this.drag_dropped(global, cx));
                        });
                    });
                },
            )
            .absolute()
            .size_full()
            .into_any_element(),
        )
    }

    fn active(&self, cx: &Context<Self>) -> Option<(PaneId, Option<TabId>, std::path::PathBuf)> {
        let ws = self.workspace.read(cx);
        let record = ws.windows.get(&self.id)?;
        let tab = record.active_tab();
        let cwd = tab.and_then(|t| ws.tabs.get(&t)).map(|t| t.cwd.clone()).unwrap_or_else(crate::workspace::home);
        Some((record.active_pane, tab, cwd))
    }

    // --------------------------------------------------------------- actions

    fn on_new_terminal(&mut self, _: &NewTerminal, _: &mut Window, cx: &mut Context<Self>) {
        let Some((pane, _, cwd)) = self.active(cx) else { return };
        let id = self.id;
        self.with_ws(cx, |ws, cx| {
            ws.new_terminal(id, pane, cwd, None, cx);
        });
    }

    fn on_close_tab(&mut self, _: &CloseTab, _: &mut Window, cx: &mut Context<Self>) {
        let Some((_, Some(tab), _)) = self.active(cx) else { return };
        self.with_ws(cx, |ws, cx| ws.close_tab(tab, cx));
    }

    fn on_next_tab(&mut self, _: &NextTab, _: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        self.with_ws(cx, |ws, cx| ws.cycle_tab(id, true, cx));
    }

    fn on_prev_tab(&mut self, _: &PrevTab, _: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        self.with_ws(cx, |ws, cx| ws.cycle_tab(id, false, cx));
    }

    fn on_split_right(&mut self, _: &SplitRight, _: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        self.with_ws(cx, |ws, cx| ws.split(id, Direction::Right, cx));
    }

    fn on_split_down(&mut self, _: &SplitDown, _: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        self.with_ws(cx, |ws, cx| ws.split(id, Direction::Down, cx));
    }

    fn focus_direction(&mut self, direction: Direction, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        let viewport = window.viewport_size();
        self.with_ws(cx, |ws, cx| {
            let Some(record) = ws.windows.get(&id) else { return };
            let center = Self::center(viewport, &record.docks);
            let area = Rect { x: 0.0, y: 0.0, w: center.w, h: center.h };
            ws.focus_direction(id, direction, area, cx);
        });
    }

    fn on_focus_left(&mut self, _: &FocusLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_direction(Direction::Left, window, cx);
    }

    fn on_focus_right(&mut self, _: &FocusRight, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_direction(Direction::Right, window, cx);
    }

    fn on_focus_up(&mut self, _: &FocusUp, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_direction(Direction::Up, window, cx);
    }

    fn on_focus_down(&mut self, _: &FocusDown, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_direction(Direction::Down, window, cx);
    }

    fn on_move_tab_left(&mut self, _: &MoveTabLeft, _: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        self.with_ws(cx, |ws, cx| ws.move_tab_in_strip(id, -1, cx));
    }

    fn on_move_tab_right(&mut self, _: &MoveTabRight, _: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        self.with_ws(cx, |ws, cx| ws.move_tab_in_strip(id, 1, cx));
    }

    fn on_detach(&mut self, _: &DetachTab, _: &mut Window, cx: &mut Context<Self>) {
        let Some((_, Some(tab), _)) = self.active(cx) else { return };
        let id = self.id;
        self.with_ws(cx, |ws, cx| ws.detach(id, tab, None, cx));
    }

    fn on_toggle_projects(&mut self, _: &ToggleProjects, _: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        self.with_ws(cx, |ws, cx| ws.toggle_panel(id, PanelKind::Projects, cx));
    }

    fn on_toggle_git(&mut self, _: &ToggleGit, _: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        self.with_ws(cx, |ws, cx| ws.toggle_panel(id, PanelKind::Git, cx));
    }

    fn on_toggle_left(&mut self, _: &ToggleLeftDock, _: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        self.with_ws(cx, |ws, cx| ws.toggle_dock(id, DockSide::Left, cx));
    }

    fn on_toggle_right(&mut self, _: &ToggleRightDock, _: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        self.with_ws(cx, |ws, cx| ws.toggle_dock(id, DockSide::Right, cx));
    }

    fn on_toggle_bottom(&mut self, _: &ToggleBottomDock, _: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        self.with_ws(cx, |ws, cx| ws.toggle_dock(id, DockSide::Bottom, cx));
    }

    fn on_move_panel(&mut self, action: &MovePanel, _: &mut Window, cx: &mut Context<Self>) {
        let (panel, side) = (action.panel, action.side);
        self.with_ws(cx, |ws, cx| ws.move_panel(panel, side, cx));
    }

    fn on_palette(&mut self, _: &CommandPalette, _: &mut Window, cx: &mut Context<Self>) {
        self.notice = Some(t!("palette-unavailable"));
        cx.notify();
    }

    fn on_quit(&mut self, _: &Quit, _: &mut Window, cx: &mut Context<Self>) {
        self.with_ws(cx, |ws, cx| ws.quit(cx));
    }

    // ----------------------------------------------------------------- mouse

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        let position = event.position;
        match &mut self.drag {
            Some(Drag::Divider { path, index, axis, extent, last }) => {
                let delta_px = match axis {
                    Axis::Horizontal => f32::from(position.x - last.x),
                    Axis::Vertical => f32::from(position.y - last.y),
                };
                if delta_px.abs() < 0.5 {
                    return;
                }
                let delta = delta_px / extent.max(1.0);
                let (path, index) = (path.clone(), *index);
                *last = position;
                self.with_ws(cx, |ws, cx| ws.resize_divider(id, &path, index, delta, cx));
            }
            Some(Drag::Dock { side, last }) => {
                let delta = match side {
                    DockSide::Left => f32::from(position.x - last.x),
                    DockSide::Right => f32::from(last.x - position.x),
                    DockSide::Bottom => f32::from(last.y - position.y),
                };
                if delta.abs() < 0.5 {
                    return;
                }
                let side = *side;
                *last = position;
                self.with_ws(cx, |ws, cx| ws.resize_dock(id, side, delta, cx));
            }
            None => {}
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            cx.notify();
        }
    }

    // ---------------------------------------------------------------- pieces

    fn chip(theme: &Theme, color: u8) -> AnyElement {
        div().w(px(7.)).h(px(7.)).rounded(px(2.)).bg(theme.project(color)).flex_none().into_any_element()
    }

    fn render_pane(
        &self,
        pane: PaneId,
        rect: Rect,
        tree: &Tree,
        tabs: &BTreeMap<TabId, TabInfo>,
        active: bool,
        single: bool,
        theme: &Arc<Theme>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(p) = tree.pane(pane) else { return div().into_any_element() };
        let id = self.id;
        let t = theme.clone();

        let strip = (!single).then(|| {
            let mut strip = div()
                .flex()
                .flex_row()
                .items_center()
                .h(px(TAB_H))
                .flex_none()
                .bg(t.surface)
                .border_b_1()
                .border_color(t.border)
                .overflow_hidden();
            for (i, tab) in p.tabs.iter().enumerate() {
                let tab = *tab;
                let is_active = i == p.active;
                let info = tabs.get(&tab);
                let label = info.map(|i| i.label.clone()).unwrap_or_default();
                let color = info.map(|i| i.color).unwrap_or(0);
                let agent = info.and_then(|i| i.agent.clone());
                strip = strip.child(
                    div()
                        .id(("tab", tab.0 as usize))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.))
                        .px(px(12.))
                        .h_full()
                        .border_r_1()
                        .border_color(t.border)
                        .text_size(px(12.5))
                        .text_color(if is_active { t.foreground } else { t.muted })
                        .when(is_active, |el| el.bg(t.surface_raised))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                this.tab_drag = Some(TabDrag { tab, start: event.position, moved: false, over: None });
                                this.with_ws(cx, |ws, cx| ws.activate(tab, cx));
                            }),
                        )
                        .child(Self::chip(&t, color))
                        .child(SharedString::from(label))
                        .when(agent.is_some(), |el| {
                            el.child(div().w(px(6.)).h(px(6.)).rounded(px(3.)).bg(t.project(color)).flex_none())
                        })
                        .child(
                            div()
                                .id(("close", tab.0 as usize))
                                .ml(px(4.))
                                .text_color(t.muted)
                                .hover(|s| s.text_color(t.foreground))
                                .child("✕")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.with_ws(cx, |ws, cx| ws.close_tab(tab, cx));
                                    }),
                                ),
                        ),
                );
            }
            let cwd_source = p.active_tab();
            strip.child(
                div()
                    .id(("plus", pane.0 as usize))
                    .px(px(10.))
                    .h_full()
                    .flex()
                    .items_center()
                    .text_color(t.muted)
                    .hover(|s| s.text_color(t.foreground))
                    .cursor_pointer()
                    .child("+")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.with_ws(cx, |ws, cx| {
                                let cwd = cwd_source
                                    .and_then(|tab| ws.tabs.get(&tab))
                                    .map(|tab| tab.cwd.clone())
                                    .unwrap_or_else(crate::workspace::home);
                                ws.new_terminal(id, pane, cwd, None, cx);
                            });
                        }),
                    ),
            )
        });

        let content = p.active_tab().and_then(|tab| tabs.get(&tab)).map(|info| info.view.clone());
        let drop_target = self.tab_drag.as_ref().is_some_and(|d| d.moved && d.over == Some(pane));
        div()
            .absolute()
            .left(px(rect.x))
            .top(px(rect.y))
            .w(px(rect.w))
            .h(px(rect.h))
            .flex()
            .flex_col()
            .overflow_hidden()
            .key_context("Pane")
            .border_1()
            .border_color(if drop_target { t.accent } else if active { t.accent.opacity(0.5) } else { t.border })
            .when(drop_target, |el| el.bg(t.accent.opacity(0.06)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.with_ws(cx, |ws, cx| ws.activate_pane(id, pane, cx));
                }),
            )
            .children(strip)
            .child(div().flex_1().min_h_0().w_full().children(content))
            .into_any_element()
    }

    fn render_divider(&self, path: Vec<usize>, index: usize, axis: Axis, rect: Rect, extent: f32, cx: &mut Context<Self>) -> AnyElement {
        let mut el = div()
            .id(("divider", path.len() * 1000 + index))
            .absolute()
            .left(px(rect.x))
            .top(px(rect.y))
            .w(px(rect.w.max(GAP)))
            .h(px(rect.h.max(GAP)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.drag = Some(Drag::Divider {
                        path: path.clone(),
                        index,
                        axis,
                        extent,
                        last: event.position,
                    });
                }),
            );
        el = match axis {
            Axis::Horizontal => el.cursor_col_resize(),
            Axis::Vertical => el.cursor_row_resize(),
        };
        el.into_any_element()
    }

    fn render_dock(&self, side: DockSide, docks: &Docks, theme: &Arc<Theme>, cx: &mut Context<Self>) -> AnyElement {
        let dock = docks.get(side);
        let t = theme.clone();
        let panels: Vec<AnyElement> = dock
            .panels
            .iter()
            .map(|kind| self.render_panel(*kind, side, theme, cx))
            .collect();
        let handle = div()
            .id(("dock-handle", side as usize))
            .absolute()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.drag = Some(Drag::Dock { side, last: event.position });
                }),
            );
        match side {
            DockSide::Left | DockSide::Right => {
                let handle = handle
                    .top_0()
                    .bottom_0()
                    .w(px(HANDLE))
                    .cursor_col_resize()
                    .when(side == DockSide::Left, |h| h.right(px(-HANDLE / 2.0)))
                    .when(side == DockSide::Right, |h| h.left(px(-HANDLE / 2.0)));
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(px(dock.size))
                    .h_full()
                    .bg(t.surface)
                    .when(side == DockSide::Left, |d| d.border_r_1())
                    .when(side == DockSide::Right, |d| d.border_l_1())
                    .border_color(t.border)
                    .children(panels)
                    .child(handle)
                    .into_any_element()
            }
            DockSide::Bottom => {
                let handle = handle.left_0().right_0().h(px(HANDLE)).top(px(-HANDLE / 2.0)).cursor_row_resize();
                div()
                    .relative()
                    .flex()
                    .flex_row()
                    .flex_none()
                    .h(px(dock.size))
                    .w_full()
                    .bg(t.surface)
                    .border_t_1()
                    .border_color(t.border)
                    .children(panels)
                    .child(handle)
                    .into_any_element()
            }
        }
    }

    fn render_panel(&self, kind: PanelKind, side: DockSide, theme: &Arc<Theme>, cx: &mut Context<Self>) -> AnyElement {
        let t = theme.clone();
        let id = self.id;
        let title = match kind {
            PanelKind::Projects => t!("panel-projects"),
            PanelKind::Git => t!("panel-git"),
        };
        let mut header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .h(px(HEADER_H))
            .flex_none()
            .border_b_1()
            .border_color(t.border)
            .text_size(px(11.))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(t.muted)
            .child(SharedString::from(title))
            .child(div().flex_1());
        for (target, glyph, label) in [
            (DockSide::Left, "◧", t!("dock-move-left")),
            (DockSide::Bottom, "⬓", t!("dock-move-bottom")),
            (DockSide::Right, "◨", t!("dock-move-right")),
        ] {
            if target == side {
                continue;
            }
            header = header.child(
                div()
                    .id(("move", kind as usize * 10 + target as usize))
                    .px(px(3.))
                    .cursor_pointer()
                    .hover(|s| s.text_color(t.foreground))
                    .child(glyph)
                    .child(div().size_0().overflow_hidden().child(SharedString::from(label)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.with_ws(cx, |ws, cx| ws.move_panel(kind, target, cx));
                        }),
                    ),
            );
        }
        header = header.child(
            div()
                .id(("hide", kind as usize))
                .px(px(3.))
                .cursor_pointer()
                .hover(|s| s.text_color(t.foreground))
                .child("✕")
                .child(div().size_0().overflow_hidden().child(SharedString::from(t!("dock-hide"))))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.with_ws(cx, |ws, cx| ws.toggle_dock(id, side, cx));
                    }),
                ),
        );

        let body = {
            let ws = self.workspace.read(cx);
            match kind {
                PanelKind::Projects => panels::projects(id, ws, theme, cx),
                PanelKind::Git => panels::git(id, ws, theme, cx),
            }
        };

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .border_b_1()
            .border_color(t.border)
            .child(header)
            .child(div().flex_1().min_h_0().overflow_hidden().child(body))
            .into_any_element()
    }

    fn render_status(&self, theme: &Arc<Theme>, cx: &Context<Self>) -> AnyElement {
        let ws = self.workspace.read(cx);
        let record = ws.windows.get(&self.id);
        let active = record.and_then(|r| r.active_tab()).and_then(|t| ws.tabs.get(&t));
        let project = active.and_then(|t| ws.projects.get(&t.project));
        let mut middle = String::new();
        if let Some(tab) = active {
            if let Some(project) = project {
                middle.push_str(&project.name);
            }
            if let Some(branch) = &tab.branch {
                middle.push_str(" · ");
                middle.push_str(branch);
            }
            middle.push_str(" · ");
            middle.push_str(&tab.cwd.to_string_lossy());
            if let Some(agent) = &tab.agent {
                middle.push_str(" · ");
                middle.push_str(&t!("agent-present", name = agent.as_str()));
            }
            if let Some(state) = &tab.agent_state {
                middle.push_str(" · ");
                middle.push_str(&match state {
                    crate::agent::AgentState::Working => t!("agent-working"),
                    crate::agent::AgentState::Waiting(what) => t!("agent-waiting", what = what.as_str()),
                    crate::agent::AgentState::Done => t!("agent-done"),
                });
            }
        }
        let summary = t!("status-summary", projects = ws.projects.len(), sessions = ws.tabs.len());
        let windows = t!("status-windows", count = ws.windows.len());
        let problems = (!ws.problems.is_empty()).then(|| t!("status-problems", count = ws.problems.len()));
        let notice = self.notice.clone();
        let color = project.map(|p| p.color).unwrap_or(0);
        let t = theme.clone();
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(16.))
            .px(px(12.))
            .h(px(STATUS_H))
            .flex_none()
            .bg(t.surface_sunken)
            .border_t_1()
            .border_color(t.border)
            .font_family(t.mono_font.clone())
            .text_size(px(11.))
            .text_color(t.muted)
            .overflow_hidden()
            .child(SharedString::from(summary))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .text_color(t.project(color))
                    .when(active.is_some(), |el| el.child(Self::chip(&t, color)))
                    .child(SharedString::from(middle)),
            )
            .child(div().flex_1())
            .when_some(notice, |el, text| el.child(div().text_color(t.warning).child(SharedString::from(text))))
            .when_some(problems, |el, text| el.child(div().text_color(t.warning).child(SharedString::from(text))))
            .child(SharedString::from(windows))
            .into_any_element()
    }
}

impl Render for WindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let bounds = window.bounds();
        let current = [
            f32::from(bounds.origin.x),
            f32::from(bounds.origin.y),
            f32::from(bounds.size.width),
            f32::from(bounds.size.height),
        ];

        let (tree, docks, active_pane, tabs, theme, recorded) = {
            let ws = self.workspace.read(cx);
            let Some(record) = ws.windows.get(&self.id) else {
                return div().size_full().bg(ws.theme.background).into_any_element();
            };
            let tabs: BTreeMap<TabId, TabInfo> = record
                .tree
                .tabs()
                .into_iter()
                .filter_map(|id| {
                    ws.tabs.get(&id).map(|tab| {
                        (
                            id,
                            TabInfo {
                                label: tab.label(),
                                color: ws.projects.get(&tab.project).map(|p| p.color).unwrap_or(0),
                                view: tab.view.clone(),
                                agent: tab.agent.clone(),
                            },
                        )
                    })
                })
                .collect();
            (record.tree.clone(), record.docks.clone(), record.active_pane, tabs, ws.theme.clone(), record.bounds)
        };

        if recorded != current {
            let workspace = self.workspace.clone();
            let id = self.id;
            window.defer(cx, move |_, cx| {
                workspace.update(cx, |ws, _| ws.window_bounds_changed(id, current));
            });
        }

        let center = Self::center(viewport, &docks);
        // The strip stays even for a lone tab: without client-side
        // decorations there is nothing else to grab a tab by (log.md, п. 9).
        let single = false;
        let (rects, dividers) = tree.layout(Rect { x: 0.0, y: 0.0, w: center.w, h: center.h }, GAP);

        let mut panes: Vec<AnyElement> = Vec::new();
        for (pane, rect) in &rects {
            panes.push(self.render_pane(*pane, *rect, &tree, &tabs, *pane == active_pane, single, &theme, cx));
        }
        for divider in dividers {
            let extent = match divider.axis {
                Axis::Horizontal => center.w,
                Axis::Vertical => center.h,
            };
            panes.push(self.render_divider(divider.path, divider.index, divider.axis, divider.rect, extent, cx));
        }

        let center_el = div().relative().flex_1().min_w_0().h_full().overflow_hidden().children(panes);
        let left = docks.left.open.then(|| self.render_dock(DockSide::Left, &docks, &theme, cx));
        let right = docks.right.open.then(|| self.render_dock(DockSide::Right, &docks, &theme, cx));
        let bottom = docks.bottom.open.then(|| self.render_dock(DockSide::Bottom, &docks, &theme, cx));
        let status = self.render_status(&theme, cx);
        let drag_layer = self.render_drag_layer(cx);

        div()
            .id("window")
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.ui_font.clone())
            .text_size(px(13.))
            .key_context("Workspace")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_new_terminal))
            .on_action(cx.listener(Self::on_close_tab))
            .on_action(cx.listener(Self::on_next_tab))
            .on_action(cx.listener(Self::on_prev_tab))
            .on_action(cx.listener(Self::on_split_right))
            .on_action(cx.listener(Self::on_split_down))
            .on_action(cx.listener(Self::on_focus_left))
            .on_action(cx.listener(Self::on_focus_right))
            .on_action(cx.listener(Self::on_focus_up))
            .on_action(cx.listener(Self::on_focus_down))
            .on_action(cx.listener(Self::on_move_tab_left))
            .on_action(cx.listener(Self::on_move_tab_right))
            .on_action(cx.listener(Self::on_detach))
            .on_action(cx.listener(Self::on_toggle_projects))
            .on_action(cx.listener(Self::on_toggle_git))
            .on_action(cx.listener(Self::on_toggle_left))
            .on_action(cx.listener(Self::on_toggle_right))
            .on_action(cx.listener(Self::on_toggle_bottom))
            .on_action(cx.listener(Self::on_move_panel))
            .on_action(cx.listener(Self::on_palette))
            .on_action(cx.listener(Self::on_quit))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .children(left)
                    .child(center_el)
                    .children(right),
            )
            .children(bottom)
            .child(status)
            .children(drag_layer)
            .into_any_element()
    }
}

/// The area the pane tree fills, from a window's size and its docks.
pub fn center_rect(width: f32, height: f32, docks: &Docks) -> Rect {
    let left = if docks.left.open { docks.left.size } else { 0.0 };
    let right = if docks.right.open { docks.right.size } else { 0.0 };
    let bottom = if docks.bottom.open { docks.bottom.size } else { 0.0 };
    Rect { x: left, y: 0.0, w: (width - left - right).max(1.0), h: (height - STATUS_H - bottom).max(1.0) }
}
