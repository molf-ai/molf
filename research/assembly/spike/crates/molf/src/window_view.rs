//! One window: three docks, a tree of panes, a status bar.
//!
//! The view owns no model. It reads the workspace, draws its own record, and
//! turns every gesture into a workspace method — including the ones that end
//! up changing another window, because a tab left for it.
//!
//! Everything movable moves by being carried: a tab by its label, a panel by
//! its header. While something is carried, a hitbox over the whole window
//! captures the pointer every frame and the move/up listeners sit at window
//! level, so the gesture survives leaving the window (research/window-drag).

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
    panels, t,
    terminal_view::TerminalView,
    theme::Theme,
    workspace::Workspace,
};

pub const STATUS_H: f32 = 26.0;
pub const TAB_H: f32 = 34.0;
pub const HANDLE: f32 = 7.0;
pub const GAP: f32 = 1.0;
pub const HEADER_H: f32 = 30.0;
/// How far from a window's edge a carried panel is offered a dock.
const DOCK_BAND: f32 = 220.0;

pub struct WindowView {
    pub id: WindowId,
    pub workspace: Entity<Workspace>,
    focus: FocusHandle,
    /// A resize in progress: a divider or a dock edge.
    resize: Option<Resize>,
    /// A tab or a panel carried by the pointer.
    carry: Option<Carrying>,
    notice: Option<String>,
    _observe: Subscription,
    _appearance: Subscription,
}

enum Resize {
    Divider { path: Vec<usize>, index: usize, axis: Axis, extent: f32, last: Point<Pixels> },
    Dock { side: DockSide, last: Point<Pixels> },
}

enum Carry {
    Tab { tab: TabId, label: String, color: u8 },
    Panel { kind: PanelKind, title: String },
}

/// Where a carried thing would land if released now.
#[derive(Clone, Copy, PartialEq)]
enum Target {
    Pane { pane: PaneId, edge: Option<Direction> },
    Dock(DockSide),
}

struct Carrying {
    what: Carry,
    start: Point<Pixels>,
    at: Point<Pixels>,
    /// A press is not a drag until the pointer has travelled a little.
    moved: bool,
    target: Option<Target>,
}

#[derive(Clone)]
pub struct TabInfo {
    pub label: String,
    pub color: u8,
    pub view: Entity<TerminalView>,
    pub agent: Option<String>,
}

impl WindowView {
    pub fn new(id: WindowId, workspace: Entity<Workspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _observe = cx.observe(&workspace, |_, _, cx| cx.notify());
        // GPUI's own signal: the platform reports the desktop's light/dark
        // choice (the portal, on Linux) and calls this when it changes. The
        // palettes are ours — GPUI has none; Zed keeps its in a crate of its
        // own — so the workspace swaps them.
        let _appearance = window.observe_window_appearance({
            let workspace = workspace.clone();
            move |window, cx| {
                let appearance = window.appearance();
                workspace.update(cx, |ws, cx| ws.set_appearance(appearance, cx));
            }
        });
        // The portal answers after the window opened: ask once now too.
        let appearance = window.appearance();
        let ws = workspace.clone();
        cx.defer(move |cx| ws.update(cx, |ws, cx| ws.set_appearance(appearance, cx)));
        Self { id, workspace, focus: cx.focus_handle(), resize: None, carry: None, notice: None, _observe, _appearance }
    }

    fn with_ws<R>(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut Workspace, &mut Context<Workspace>) -> R) -> R {
        self.workspace.update(cx, f)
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
            let center = center_rect(f32::from(viewport.width), f32::from(viewport.height), &record.docks);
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

    // ---------------------------------------------------------------- resize

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        let position = event.position;
        match &mut self.resize {
            Some(Resize::Divider { path, index, axis, extent, last }) => {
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
            Some(Resize::Dock { side, last }) => {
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
        if self.resize.take().is_some() {
            cx.notify();
        }
    }

    // ----------------------------------------------------------------- carry

    fn carry_moved(&mut self, position: Point<Pixels>, viewport: Size<Pixels>, cx: &mut Context<Self>) {
        let Some(carry) = &mut self.carry else { return };
        carry.at = position;
        if !carry.moved {
            let dx = f32::from(position.x - carry.start.x);
            let dy = f32::from(position.y - carry.start.y);
            if dx * dx + dy * dy < 16.0 {
                return;
            }
            carry.moved = true;
        }
        let id = self.id;
        let size = (f32::from(viewport.width), f32::from(viewport.height));
        let local = (f32::from(position.x), f32::from(position.y));
        let target = match &carry.what {
            Carry::Tab { .. } => {
                let ws = self.workspace.read(cx);
                ws.pane_zone(id, size, local).map(|(pane, edge)| Target::Pane { pane, edge })
            }
            Carry::Panel { .. } => dock_band(size, local).map(Target::Dock),
        };
        if let Some(carry) = &mut self.carry {
            carry.target = target;
        }
        cx.notify();
    }

    /// The pointer came up. A tab over one of our windows goes into the pane
    /// there — split on an edge, into the strip otherwise; over none of them
    /// it becomes a window where the pointer is (W10). A panel over a dock
    /// band moves there. All arithmetic: windows live in one process and
    /// their bounds are known.
    fn carry_dropped(&mut self, global: (f32, f32), cx: &mut Context<Self>) {
        let Some(carry) = self.carry.take() else { return };
        cx.notify();
        if !carry.moved {
            return;
        }
        let id = self.id;
        match carry.what {
            Carry::Tab { tab, .. } => self.with_ws(cx, |ws, cx| match ws.window_at(global) {
                Some((window, local)) => {
                    let size = ws.windows.get(&window).map(|r| (r.bounds[2], r.bounds[3])).unwrap_or((1.0, 1.0));
                    match ws.pane_zone(window, size, local) {
                        Some((pane, Some(edge))) => ws.attach_split(tab, window, pane, edge, cx),
                        Some((pane, None)) => ws.attach(tab, window, pane, None, cx),
                        None => {}
                    }
                }
                None => ws.detach(id, tab, Some(global), cx),
            }),
            Carry::Panel { kind, .. } => {
                if let Some(Target::Dock(side)) = carry.target {
                    self.with_ws(cx, |ws, cx| ws.move_panel(kind, side, cx));
                }
            }
        }
    }

    /// While something is carried: a hitbox over the whole window, the
    /// pointer captured on it **every frame** (ids are fresh per frame), the
    /// move/up listeners at window level so events outside the window still
    /// arrive — the two findings of research/window-drag, verbatim.
    fn render_carry_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.carry.as_ref()?;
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
                        let _ = on_move.update(cx, |this, cx| this.carry_moved(position, viewport, cx));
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
                            let _ = on_up.update(cx, |this, cx| this.carry_dropped(global, cx));
                        });
                    });
                },
            )
            .absolute()
            .size_full()
            .into_any_element(),
        )
    }

    /// The label that follows the pointer.
    fn render_ghost(&self, theme: &Theme) -> Option<AnyElement> {
        let carry = self.carry.as_ref().filter(|c| c.moved)?;
        let (label, color) = match &carry.what {
            Carry::Tab { label, color, .. } => (label.clone(), Some(*color)),
            Carry::Panel { title, .. } => (title.clone(), None),
        };
        Some(
            div()
                .absolute()
                .left(carry.at.x + px(14.))
                .top(carry.at.y + px(10.))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .px(px(10.))
                .py(px(5.))
                .rounded(px(6.))
                .bg(theme.surface_raised)
                .border_1()
                .border_color(theme.accent)
                .text_size(px(12.5))
                .text_color(theme.foreground)
                .when_some(color, |el, color| el.child(Self::chip(theme, color)))
                .child(SharedString::from(label))
                .into_any_element(),
        )
    }

    /// The band a carried panel is over, painted so the drop is legible.
    fn render_dock_band(&self, viewport: Size<Pixels>, theme: &Theme) -> Option<AnyElement> {
        let carry = self.carry.as_ref().filter(|c| c.moved)?;
        let Some(Target::Dock(side)) = carry.target else { return None };
        let (w, h) = (f32::from(viewport.width), f32::from(viewport.height));
        let band = div().absolute().bg(theme.accent.opacity(0.10)).border_2().border_color(theme.accent.opacity(0.6));
        let band = match side {
            DockSide::Left => band.left_0().top_0().w(px(DOCK_BAND)).h(px(h - STATUS_H)),
            DockSide::Right => band.right_0().top_0().w(px(DOCK_BAND)).h(px(h - STATUS_H)),
            DockSide::Bottom => band.left_0().top(px(h - STATUS_H - DOCK_BAND)).w(px(w)).h(px(DOCK_BAND)),
        };
        Some(band.into_any_element())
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
        theme: &Arc<Theme>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(p) = tree.pane(pane) else { return div().into_any_element() };
        let id = self.id;
        let t = theme.clone();

        let mut strip = div()
            .flex()
            .flex_row()
            .items_stretch()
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
            let line = t.project(color);
            strip = strip.child(
                div()
                    .id(("tab", tab.0 as usize))
                    .relative()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(9.))
                    .px(px(14.))
                    .max_w(px(260.))
                    .border_r_1()
                    .border_color(t.border)
                    .text_size(px(12.5))
                    .text_color(if is_active { t.foreground } else { t.muted })
                    .when(is_active, |el| el.bg(t.surface_raised))
                    .hover(|s| s.bg(t.hover))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener({
                            let label = label.clone();
                            move |this, event: &MouseDownEvent, _, cx| {
                                this.carry = Some(Carrying {
                                    what: Carry::Tab { tab, label: label.clone(), color },
                                    start: event.position,
                                    at: event.position,
                                    moved: false,
                                    target: None,
                                });
                                this.with_ws(cx, |ws, cx| ws.activate(tab, cx));
                            }
                        }),
                    )
                    // The project's colour as a line on top of the active
                    // tab — the demo's way of saying where you are.
                    .when(is_active, |el| {
                        el.child(div().absolute().left_0().right_0().top_0().h(px(2.)).bg(if active { line } else { line.opacity(0.35) }))
                    })
                    .child(Self::chip(&t, color))
                    .child(div().whitespace_nowrap().overflow_hidden().child(SharedString::from(label)))
                    .when(agent.is_some(), |el| {
                        el.child(div().w(px(6.)).h(px(6.)).rounded(px(3.)).bg(line).flex_none())
                    })
                    .child(
                        div()
                            .id(("close", tab.0 as usize))
                            .ml(px(2.))
                            .px(px(3.))
                            .rounded(px(4.))
                            .text_color(t.muted)
                            .hover(|s| s.text_color(t.foreground).bg(t.surface_sunken))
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
        strip = strip.child(
            div()
                .id(("plus", pane.0 as usize))
                .px(px(12.))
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
        );

        let content = p.active_tab().and_then(|tab| tabs.get(&tab)).map(|info| info.view.clone());

        // The drop zone of a carried tab: the whole pane for "into the
        // strip", one half for a split on that side.
        let zone = self
            .carry
            .as_ref()
            .filter(|c| c.moved && matches!(c.what, Carry::Tab { .. }))
            .and_then(|c| match c.target {
                Some(Target::Pane { pane: over, edge }) if over == pane => Some(edge),
                _ => None,
            });
        let overlay = zone.map(|edge| {
            let base = div().absolute().bg(t.accent.opacity(0.12)).border_2().border_color(t.accent.opacity(0.7));
            match edge {
                None => base.left_0().top(px(TAB_H)).w(px(rect.w)).h(px(rect.h - TAB_H)),
                Some(Direction::Left) => base.left_0().top(px(TAB_H)).w(px(rect.w / 2.0)).h(px(rect.h - TAB_H)),
                Some(Direction::Right) => base.left(px(rect.w / 2.0)).top(px(TAB_H)).w(px(rect.w / 2.0)).h(px(rect.h - TAB_H)),
                Some(Direction::Up) => base.left_0().top(px(TAB_H)).w(px(rect.w)).h(px((rect.h - TAB_H) / 2.0)),
                Some(Direction::Down) => base.left_0().top(px(TAB_H + (rect.h - TAB_H) / 2.0)).w(px(rect.w)).h(px((rect.h - TAB_H) / 2.0)),
            }
        });

        div()
            .absolute()
            .left(px(rect.x))
            .top(px(rect.y))
            .w(px(rect.w))
            .h(px(rect.h))
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(t.background)
            .key_context("Pane")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.with_ws(cx, |ws, cx| ws.activate_pane(id, pane, cx));
                }),
            )
            .child(strip)
            .child(div().flex_1().min_h_0().w_full().children(content))
            .children(overlay)
            .into_any_element()
    }

    fn render_divider(&self, path: Vec<usize>, index: usize, axis: Axis, rect: Rect, extent: f32, cx: &mut Context<Self>) -> AnyElement {
        // A one-pixel gap is drawn; a wider invisible strip is what the
        // pointer grabs.
        let (x, y, w, h) = match axis {
            Axis::Horizontal => (rect.x - HANDLE / 2.0, rect.y, HANDLE, rect.h),
            Axis::Vertical => (rect.x, rect.y - HANDLE / 2.0, rect.w, HANDLE),
        };
        let el = div()
            .id(("divider", path.len() * 1000 + index))
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(h))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.resize = Some(Resize::Divider {
                        path: path.clone(),
                        index,
                        axis,
                        extent,
                        last: event.position,
                    });
                }),
            );
        match axis {
            Axis::Horizontal => el.cursor_col_resize(),
            Axis::Vertical => el.cursor_row_resize(),
        }
        .into_any_element()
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
                    this.resize = Some(Resize::Dock { side, last: event.position });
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

    /// A panel: a header that is its handle, and a body. No buttons to move
    /// it — you carry it to the dock you want.
    fn render_panel(&self, kind: PanelKind, side: DockSide, theme: &Arc<Theme>, cx: &mut Context<Self>) -> AnyElement {
        let t = theme.clone();
        let id = self.id;
        let title = match kind {
            PanelKind::Projects => t!("panel-projects"),
            PanelKind::Git => t!("panel-git"),
        };
        let carried = self.carry.as_ref().is_some_and(|c| c.moved && matches!(c.what, Carry::Panel { kind: k, .. } if k == kind));
        let header = div()
            .id(("panel-header", kind as usize))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .h(px(HEADER_H))
            .flex_none()
            .border_b_1()
            .border_color(t.border)
            .text_size(px(11.5))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(if carried { t.accent } else { t.muted })
            .cursor_grab()
            .hover(|s| s.bg(t.hover))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener({
                    let title = title.clone();
                    move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.carry = Some(Carrying {
                            what: Carry::Panel { kind, title: title.clone() },
                            start: event.position,
                            at: event.position,
                            moved: false,
                            target: None,
                        });
                        cx.notify();
                    }
                }),
            )
            .child(SharedString::from(title))
            .child(div().flex_1())
            .child(
                div()
                    .id(("hide", kind as usize))
                    .px(px(4.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.text_color(t.foreground).bg(t.surface_sunken))
                    .child("✕")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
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
            .when(carried, |el| el.opacity(0.5))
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


        let center = center_rect(f32::from(viewport.width), f32::from(viewport.height), &docks);
        let (rects, dividers) = tree.layout(Rect { x: 0.0, y: 0.0, w: center.w, h: center.h }, GAP);

        let mut panes: Vec<AnyElement> = Vec::new();
        for (pane, rect) in &rects {
            panes.push(self.render_pane(*pane, *rect, &tree, &tabs, *pane == active_pane, &theme, cx));
        }
        for divider in dividers {
            let extent = match divider.axis {
                Axis::Horizontal => center.w,
                Axis::Vertical => center.h,
            };
            panes.push(self.render_divider(divider.path, divider.index, divider.axis, divider.rect, extent, cx));
        }

        // The gap between panes is the border colour showing through.
        let center_el = div().relative().flex_1().min_w_0().h_full().overflow_hidden().bg(theme.border).children(panes);
        let left = docks.left.open.then(|| self.render_dock(DockSide::Left, &docks, &theme, cx));
        let right = docks.right.open.then(|| self.render_dock(DockSide::Right, &docks, &theme, cx));
        let bottom = docks.bottom.open.then(|| self.render_dock(DockSide::Bottom, &docks, &theme, cx));
        let status = self.render_status(&theme, cx);
        let band = self.render_dock_band(viewport, &theme);
        let carry_layer = self.render_carry_layer(cx);
        let ghost = self.render_ghost(&theme);

        div()
            .id("window")
            .relative()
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
            .children(band)
            .children(carry_layer)
            .children(ghost)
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

/// Which dock a point near a window's edge offers to a carried panel.
fn dock_band(size: (f32, f32), local: (f32, f32)) -> Option<DockSide> {
    let (w, h) = size;
    if local.1 > h - STATUS_H {
        None
    } else if local.0 < DOCK_BAND {
        Some(DockSide::Left)
    } else if local.0 > w - DOCK_BAND {
        Some(DockSide::Right)
    } else if local.1 > h - STATUS_H - DOCK_BAND {
        Some(DockSide::Bottom)
    } else {
        None
    }
}
