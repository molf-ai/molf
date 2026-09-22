//! One GPUI window drawing one model window: splits with draggable borders,
//! groups with a strip of tabs, drop zones. Gestures become model calls
//! through [`shell::later`]; the view keeps only what a gesture needs while
//! it lasts (the hovered zone), never a copy of the layout.

use gpui::{
    AnyElement, App, Context, DragMoveEvent, FocusHandle, Focusable, MouseButton, MouseUpEvent, Pixels, Point,
    Subscription, Window, actions, div, prelude::*, px, relative, rgb, rgba,
};
use molf_layout::{Axis, GroupId, Node, Place, Side, SplitId, TabId, WindowId, Zone, drop_zone};

use crate::shell::{self, Shell, TabDrag};

actions!(
    workspace,
    [
        NewTerminal,
        CloseTab,
        SplitRight,
        SplitDown,
        DetachTab,
        NextTab,
        PreviousTab,
        MoveTabLeft,
        MoveTabRight,
        FocusLeft,
        FocusRight,
        FocusUp,
        FocusDown,
        MoveToPaneLeft,
        MoveToPaneRight,
        MoveToPaneUp,
        MoveToPaneDown,
        ActivateTab1,
        ActivateTab2,
        ActivateTab3,
        CancelDrag,
    ]
);

pub fn bind_keys(cx: &mut App) {
    use gpui::KeyBinding;
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-t", NewTerminal, Some("Workspace")),
        KeyBinding::new("ctrl-shift-w", CloseTab, Some("Workspace")),
        KeyBinding::new("ctrl-shift-d", SplitRight, Some("Workspace")),
        KeyBinding::new("ctrl-shift-e", SplitDown, Some("Workspace")),
        KeyBinding::new("ctrl-shift-n", DetachTab, Some("Workspace")),
        KeyBinding::new("ctrl-pagedown", NextTab, Some("Workspace")),
        KeyBinding::new("ctrl-pageup", PreviousTab, Some("Workspace")),
        KeyBinding::new("ctrl-shift-pageup", MoveTabLeft, Some("Workspace")),
        KeyBinding::new("ctrl-shift-pagedown", MoveTabRight, Some("Workspace")),
        KeyBinding::new("ctrl-shift-left", FocusLeft, Some("Workspace")),
        KeyBinding::new("ctrl-shift-right", FocusRight, Some("Workspace")),
        KeyBinding::new("ctrl-shift-up", FocusUp, Some("Workspace")),
        KeyBinding::new("ctrl-shift-down", FocusDown, Some("Workspace")),
        KeyBinding::new("ctrl-shift-alt-left", MoveToPaneLeft, Some("Workspace")),
        KeyBinding::new("ctrl-shift-alt-right", MoveToPaneRight, Some("Workspace")),
        KeyBinding::new("ctrl-shift-alt-up", MoveToPaneUp, Some("Workspace")),
        KeyBinding::new("ctrl-shift-alt-down", MoveToPaneDown, Some("Workspace")),
        KeyBinding::new("alt-1", ActivateTab1, Some("Workspace")),
        KeyBinding::new("alt-2", ActivateTab2, Some("Workspace")),
        KeyBinding::new("alt-3", ActivateTab3, Some("Workspace")),
        KeyBinding::new("escape", CancelDrag, Some("Dragging")),
    ]);
}

/// A border between two children of a split, being dragged.
#[derive(Clone, Copy)]
struct BorderDrag {
    split: SplitId,
    boundary: usize,
}

/// What a drag shows under the cursor.
struct DragGhost(String);

impl Render for DragGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px_2().py_1().bg(rgb(0x3b4252)).text_color(rgb(0xe6e6e6)).text_sm().child(self.0.clone())
    }
}

struct Nothing;

impl Render for Nothing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// The thinnest a group gets when a border is dragged.
const MIN_GROUP: f32 = 80.0;
const BORDER: f32 = 4.0;
const STRIP: f32 = 30.0;

pub struct WindowView {
    pub id: WindowId,
    /// The tab the keyboard was last put into, so focus is moved only when
    /// the model's choice changes, not on every frame.
    focused: Option<TabId>,
    /// The group and zone a dragged tab is over (W5), shown until release.
    hover: Option<(GroupId, Zone)>,
    /// Where focus was when a drag began: `Escape` puts it back (D76).
    focus_before_drag: Option<FocusHandle>,
    root_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl WindowView {
    pub fn new(id: WindowId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let shell = shell::shell(cx);
        // Any change to the layout puts the keyboard back into this window's
        // active tab: a click on a strip or a border must not leave it on the
        // root, which takes focus on any click it sees.
        let observe = cx.observe(&shell, |this, _, cx| {
            this.focused = None;
            cx.notify()
        });
        let activation = cx.observe_window_activation(window, move |this, window, cx| {
            if window.is_window_active() {
                let id = this.id;
                shell::later(cx, move |shell, cx| {
                    let _ = shell.apply(cx, |ws| ws.set_active_window(id));
                });
            }
        });
        window.on_window_should_close(cx, move |_, cx| {
            // The model decides: another window alive — this one's tabs are
            // hidden and reconcile closes it; the last one — the process quits
            // with the layout kept (W9).
            shell::later(cx, move |shell, cx| {
                if shell.apply(cx, |ws| ws.close_window(id)).is_err() {
                    cx.quit();
                }
            });
            false
        });
        Self {
            id,
            focused: None,
            hover: None,
            focus_before_drag: None,
            root_focus: cx.focus_handle(),
            _subscriptions: vec![observe, activation],
        }
    }

    fn model<'a>(&self, cx: &'a App) -> Option<&'a molf_layout::Window> {
        let shell = cx.global::<shell::GlobalShell>().0.read(cx);
        shell.model.window(self.id)
    }

    // ── Commands ────────────────────────────────────────────────────────

    fn act(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut Shell, WindowId, &mut Context<Shell>) + 'static) {
        let id = self.id;
        shell::later(cx, move |shell, cx| f(shell, id, cx));
    }

    fn new_terminal(&mut self, _: &NewTerminal, _: &mut Window, cx: &mut Context<Self>) {
        self.act(cx, |shell, id, cx| {
            let session = shell.new_session(cx);
            let group = shell.model.window(id).map(|w| w.active_group());
            if let Some(group) = group {
                let _ = shell.apply(cx, |ws| ws.open(session, Place::Group { group, index: None }));
            }
        });
    }

    fn split(&mut self, side: Side, cx: &mut Context<Self>) {
        self.act(cx, move |shell, id, cx| {
            let session = shell.new_session(cx);
            let group = shell.model.window(id).map(|w| w.active_group());
            if let Some(group) = group {
                let _ = shell.apply(cx, |ws| ws.open(session, Place::Edge { group, side }));
            }
        });
    }

    fn with_model(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut molf_layout::Workspace, WindowId) + 'static) {
        self.act(cx, move |shell, id, cx| shell.apply(cx, |ws| f(ws, id)));
    }

    fn register_actions(&self, root: gpui::Stateful<gpui::Div>, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        root.on_action(cx.listener(Self::new_terminal))
            .on_action(cx.listener(|this, _: &SplitRight, _, cx| this.split(Side::Right, cx)))
            .on_action(cx.listener(|this, _: &SplitDown, _, cx| this.split(Side::Down, cx)))
            .on_action(cx.listener(|this, _: &CloseTab, _, cx| {
                this.with_model(cx, |ws, id| {
                    if let Some(tab) = ws.selected_tab(id) {
                        let _ = ws.close_tab(tab);
                    }
                })
            }))
            .on_action(cx.listener(|this, _: &DetachTab, window, cx| {
                // A window of its own beside this one; X11 honours the spot.
                let origin = window.bounds().origin;
                let bounds = molf_layout::Bounds { x: f32::from(origin.x) + 40.0, y: f32::from(origin.y) + 40.0, width: 700.0, height: 480.0 };
                this.with_model(cx, move |ws, id| drop(ws.detach(id, Some(bounds))))
            }))
            .on_action(cx.listener(|this, _: &NextTab, _, cx| this.with_model(cx, |ws, id| drop(ws.cycle(id, 1)))))
            .on_action(cx.listener(|this, _: &PreviousTab, _, cx| this.with_model(cx, |ws, id| drop(ws.cycle(id, -1)))))
            .on_action(cx.listener(|this, _: &MoveTabLeft, _, cx| this.with_model(cx, |ws, id| drop(ws.shift(id, -1)))))
            .on_action(cx.listener(|this, _: &MoveTabRight, _, cx| this.with_model(cx, |ws, id| drop(ws.shift(id, 1)))))
            .on_action(cx.listener(|this, _: &FocusLeft, _, cx| this.with_model(cx, |ws, id| drop(ws.focus(id, Side::Left)))))
            .on_action(cx.listener(|this, _: &FocusRight, _, cx| this.with_model(cx, |ws, id| drop(ws.focus(id, Side::Right)))))
            .on_action(cx.listener(|this, _: &FocusUp, _, cx| this.with_model(cx, |ws, id| drop(ws.focus(id, Side::Up)))))
            .on_action(cx.listener(|this, _: &FocusDown, _, cx| this.with_model(cx, |ws, id| drop(ws.focus(id, Side::Down)))))
            .on_action(cx.listener(|this, _: &MoveToPaneLeft, _, cx| this.with_model(cx, |ws, id| drop(ws.move_to_pane(id, Side::Left)))))
            .on_action(cx.listener(|this, _: &MoveToPaneRight, _, cx| this.with_model(cx, |ws, id| drop(ws.move_to_pane(id, Side::Right)))))
            .on_action(cx.listener(|this, _: &MoveToPaneUp, _, cx| this.with_model(cx, |ws, id| drop(ws.move_to_pane(id, Side::Up)))))
            .on_action(cx.listener(|this, _: &MoveToPaneDown, _, cx| this.with_model(cx, |ws, id| drop(ws.move_to_pane(id, Side::Down)))))
            .on_action(cx.listener(|this, _: &ActivateTab1, _, cx| this.with_model(cx, |ws, id| drop(ws.activate_nth(id, 1)))))
            .on_action(cx.listener(|this, _: &ActivateTab2, _, cx| this.with_model(cx, |ws, id| drop(ws.activate_nth(id, 2)))))
            .on_action(cx.listener(|this, _: &ActivateTab3, _, cx| this.with_model(cx, |ws, id| drop(ws.activate_nth(id, 3)))))
            .on_action(cx.listener(Self::cancel_drag))
    }

    // ── Dragging a tab ──────────────────────────────────────────────────

    fn begin_drag(&mut self, drag: TabDrag, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus_before_drag.is_none() {
            self.focus_before_drag = window.focused(cx);
            // Escape must reach `CancelDrag`, not a focused terminal.
            window.focus(&self.root_focus, cx);
        }
        shell::shell(cx).update(cx, |shell, _| shell.drag = Some(drag));
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) -> Option<TabDrag> {
        self.hover = None;
        // The drag took the focus to the root; the next frame gives it to
        // whatever tab the model now selects.
        if self.focus_before_drag.take().is_some() {
            self.focused = None;
        }
        cx.notify();
        shell::shell(cx).update(cx, |shell, _| shell.drag.take())
    }

    fn cancel_drag(&mut self, _: &CancelDrag, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.focus_before_drag.clone();
        cx.stop_active_drag(window);
        self.end_drag(cx);
        if let Some(focus) = focus {
            window.focus(&focus, cx);
        }
    }

    /// Released outside this window, which is what the root covers (W7):
    /// over another of our windows the tab joins its active group; anywhere
    /// else it becomes a window of its own at that spot.
    fn drop_outside(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.end_drag(cx) else { return };
        let area = window.viewport_size();
        let p = event.position;
        if p.x >= px(0.) && p.y >= px(0.) && p.x < area.width && p.y < area.height {
            return;
        }
        let origin = window.bounds().origin;
        let (x, y) = (f32::from(origin.x + p.x), f32::from(origin.y + p.y));
        let here = self.id;
        shell::later(cx, move |shell, cx| {
            let place = match shell.window_under(x, y, here, cx) {
                Some(other) => Place::Window(other),
                None => Place::NewWindow {
                    // The tab's strip lands under the cursor.
                    bounds: Some(molf_layout::Bounds { x: x - 60.0, y: y - 15.0, width: 700.0, height: 480.0 }),
                },
            };
            let _ = shell.apply(cx, |ws| ws.move_tab(drag.tab, place));
        });
    }

    fn drop_on_group(&mut self, group: GroupId, drag: &TabDrag, cx: &mut Context<Self>) {
        let zone = match self.hover {
            Some((g, zone)) if g == group => zone,
            _ => Zone::Center,
        };
        let tab = drag.tab;
        self.end_drag(cx);
        let place = match zone {
            Zone::Center => Place::Group { group, index: None },
            Zone::Edge(side) => Place::Edge { group, side },
        };
        shell::later(cx, move |shell, cx| drop(shell.apply(cx, |ws| ws.move_tab(tab, place))));
    }

    fn drop_on_strip(&mut self, group: GroupId, index: Option<usize>, drag: &TabDrag, cx: &mut Context<Self>) {
        let tab = drag.tab;
        self.end_drag(cx);
        shell::later(cx, move |shell, cx| drop(shell.apply(cx, |ws| ws.move_tab(tab, Place::Group { group, index }))));
    }

    fn hover_group(&mut self, group: GroupId, event: &DragMoveEvent<TabDrag>, cx: &mut Context<Self>) {
        let b = event.bounds;
        let p = event.event.position;
        let inside = b.contains(&p);
        let next = if inside {
            let local: Point<Pixels> = p - b.origin;
            Some((group, drop_zone(f32::from(b.size.width), f32::from(b.size.height), f32::from(local.x), f32::from(local.y))))
        } else if self.hover.is_some_and(|(g, _)| g == group) {
            None
        } else {
            return;
        };
        if next != self.hover {
            self.hover = next;
            cx.notify();
        }
    }

    // ── Drawing ─────────────────────────────────────────────────────────

    fn node(&self, node: &Node, active: GroupId, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match node {
            Node::Group(group) => self.group(group, group.id == active, window, cx),
            Node::Split(split) => {
                let id = split.id;
                let axis = split.axis;
                let mut container = div().id(("split", id.0)).size_full().flex().min_w_0().min_h_0();
                container = match axis {
                    Axis::Horizontal => container.flex_row(),
                    Axis::Vertical => container.flex_col(),
                };
                let ratios: Vec<f32> = split.children.iter().map(|c| c.ratio).collect();
                container = container.on_drag_move(cx.listener(move |this, event: &DragMoveEvent<BorderDrag>, _, cx| {
                    let drag = *event.drag(cx);
                    if drag.split != id {
                        return;
                    }
                    let (pos, start, extent) = match axis {
                        Axis::Horizontal => (event.event.position.x, event.bounds.origin.x, event.bounds.size.width),
                        Axis::Vertical => (event.event.position.y, event.bounds.origin.y, event.bounds.size.height),
                    };
                    let extent = f32::from(extent);
                    if extent <= 0.0 {
                        return;
                    }
                    let target = f32::from(pos - start) / extent;
                    let current: f32 = ratios[..=drag.boundary].iter().sum();
                    let min = MIN_GROUP / extent;
                    let _ = this;
                    shell::later(cx, move |shell, cx| {
                        // The ratios captured at render are stale after the
                        // first step: measure from the model each time.
                        let now: f32 = shell
                            .model
                            .windows()
                            .iter()
                            .find_map(|w| split_ratios(w.root(), id))
                            .map(|r| r[..=drag.boundary].iter().sum())
                            .unwrap_or(current);
                        let _ = shell.apply(cx, |ws| ws.resize(id, drag.boundary, target - now, min));
                    });
                }));
                let count = split.children.len();
                for (i, child) in split.children.iter().enumerate() {
                    let mut cell = div().min_w_0().min_h_0().overflow_hidden().flex().child(self.node(&child.node, active, window, cx));
                    // Grow by share from a zero basis: the borders take their
                    // pixels first and the rest is split exactly by ratio.
                    cell.style().flex_basis = Some(relative(0.).into());
                    cell.style().flex_grow = Some(child.ratio);
                    cell.style().flex_shrink = Some(1.);
                    container = container.child(cell);
                    if i + 1 < count {
                        let boundary = i;
                        let mut border = div()
                            .id(("border", id.0 * 64 + i as u64))
                            .flex_none()
                            .bg(rgb(0x2e3440))
                            // Grabbing a border is not a reason to take the
                            // keyboard from the terminal.
                            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                            .on_drag(BorderDrag { split: id, boundary }, |_, _, _, cx| cx.new(|_| Nothing));
                        border = match axis {
                            Axis::Horizontal => border.w(px(BORDER)).h_full().cursor_col_resize(),
                            Axis::Vertical => border.h(px(BORDER)).w_full().cursor_row_resize(),
                        };
                        container = container.child(border);
                    }
                }
                container.into_any_element()
            }
        }
    }

    fn group(&self, group: &molf_layout::Group, active: bool, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let gid = group.id;
        let shell = shell::shell(cx);
        let strip = div()
            .id(("strip", gid.0))
            .debug_selector(move || format!("strip-{}", gid.0))
            .h(px(STRIP))
            .flex_none()
            .flex()
            .flex_row()
            .bg(if active { rgb(0x2b303b) } else { rgb(0x252a33) })
            .drag_over::<TabDrag>(|style, _, _, _| style.bg(rgb(0x34405a)))
            .on_drop(cx.listener(move |this, drag: &TabDrag, _, cx| this.drop_on_strip(gid, None, drag, cx)))
            .children(group.tabs().iter().enumerate().map(|(i, tab)| {
                let selected = group.selected_index() == i;
                let drag = TabDrag { tab: tab.id };
                let tab_id = tab.id;
                let label = format!("session {}", tab.session.0);
                let ghost = label.clone();
                div()
                    .id(("tab", tab.id.0))
                    .debug_selector(move || format!("tab-{}", tab_id.0))
                    .px_3()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .text_color(if selected { rgb(0xe6e6e6) } else { rgb(0x8a8f98) })
                    .when(selected, |d| d.bg(rgb(0x1e222a)))
                    .border_r_1()
                    .border_color(rgb(0x1b1f26))
                    .child(label)
                    .child(
                        div()
                            .id(("close", tab.id.0))
                            .debug_selector(move || format!("close-{}", tab_id.0))
                            .px_1()
                            .child("×")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.with_model(cx, move |ws, _| drop(ws.close_tab(tab_id)));
                            })),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.with_model(cx, move |ws, _| drop(ws.select(tab_id)))))
                    .on_drag(drag, move |drag, _, _, cx| {
                        // Kept where a release outside every window can find
                        // it; this window is mid-update here, so the view
                        // itself hears of the drag from its root (W6).
                        let drag = *drag;
                        shell::shell(cx).update(cx, |shell, _| shell.drag = Some(drag));
                        let ghost = ghost.clone();
                        cx.new(|_| DragGhost(ghost))
                    })
                    .drag_over::<TabDrag>(|style, _, _, _| style.bg(rgb(0x3b4a6b)))
                    .on_drop(cx.listener(move |this, drag: &TabDrag, _, cx| {
                        cx.stop_propagation();
                        this.drop_on_strip(gid, Some(i), drag, cx)
                    }))
            }));

        let content = group
            .selected()
            .and_then(|tab| shell.read(cx).view(tab.session).cloned())
            .map(|view| view.into_any_element())
            .unwrap_or_else(|| div().into_any_element());
        let zone = self.hover.filter(|(g, _)| *g == gid).map(|(_, z)| z);
        let body = div()
            .id(("body", gid.0))
            .debug_selector(move || format!("body-{}", gid.0))
            .relative()
            .flex_1()
            .min_h_0()
            .bg(rgb(0x1e222a))
            .child(content)
            .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<TabDrag>, _, cx| this.hover_group(gid, event, cx)))
            .on_drop(cx.listener(move |this, drag: &TabDrag, _, cx| this.drop_on_group(gid, drag, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| this.with_model(cx, move |ws, _| drop(ws.focus_group(gid)))))
            .when_some(zone, |body, zone| body.child(zone_overlay(zone)));

        div()
            .id(("group", gid.0))
            .size_full()
            .flex()
            .flex_col()
            .border_1()
            .border_color(if active { rgb(0x5e81ac) } else { rgb(0x1b1f26) })
            .child(strip)
            .child(body)
            .into_any_element()
    }
}

fn split_ratios(node: &Node, id: SplitId) -> Option<Vec<f32>> {
    node.split(id).map(|s| s.children.iter().map(|c| c.ratio).collect())
}

/// The part of a group a drop would take, tinted.
fn zone_overlay(zone: Zone) -> impl IntoElement {
    let base = div().absolute().bg(rgba(0x5e81ac55));
    match zone {
        Zone::Center => base.inset_0(),
        Zone::Edge(Side::Left) => base.top_0().bottom_0().left_0().w(relative(0.5)),
        Zone::Edge(Side::Right) => base.top_0().bottom_0().right_0().w(relative(0.5)),
        Zone::Edge(Side::Up) => base.left_0().right_0().top_0().h(relative(0.5)),
        Zone::Edge(Side::Down) => base.left_0().right_0().bottom_0().h(relative(0.5)),
    }
}

impl Focusable for WindowView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.root_focus.clone()
    }
}

impl Render for WindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(model) = self.model(cx).cloned() else { return div().into_any_element() };
        let count = cx.global::<shell::GlobalShell>().0.read(cx).model.windows().len();
        let title = if count > 1 { format!("molf — {}", model.number) } else { "molf".to_string() };
        window.set_window_title(&title);

        // The keyboard follows the model: when the selected tab of the active
        // group changes, it gets the focus — unless a drag holds it.
        let target = model.active().selected().map(|t| (t.id, t.session));
        let dragging = cx.global::<shell::GlobalShell>().0.read(cx).drag.is_some();
        if !dragging && target.map(|t| t.0) != self.focused {
            self.focused = target.map(|t| t.0);
            match target.and_then(|(_, session)| shell::shell(cx).read(cx).view(session).cloned()) {
                Some(view) => window.focus(&view.focus_handle(cx), cx),
                None => window.focus(&self.root_focus, cx),
            }
        }

        let root = div()
            .id("root")
            .track_focus(&self.root_focus)
            .key_context(if dragging { "Workspace Dragging" } else { "Workspace" })
            .size_full()
            .flex()
            .flex_row()
            .bg(rgb(0x1b1f26))
            .text_color(rgb(0xd8dee9))
            // The window that started a drag hears every move and the
            // release, wherever they happen (W7).
            .on_drag_move(cx.listener(|this, event: &DragMoveEvent<TabDrag>, window, cx| {
                let drag = *event.drag(cx);
                this.begin_drag(drag, window, cx)
            }))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::drop_outside))
            // A release inside the window but on no target ends the gesture.
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.end_drag(cx);
            }));
        let root = self.register_actions(root, cx);
        root.when(model.sidebar.visible, |root| {
            root.child(
                div().w(px(model.sidebar.width)).h_full().flex_none().p_2().text_sm().text_color(rgb(0x8a8f98)).child("sessions"),
            )
        })
        .child(div().flex_1().min_w_0().h_full().flex().child(self.node(model.root(), model.active_group(), window, cx)))
        .into_any_element()
    }
}
