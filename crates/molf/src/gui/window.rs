//! One GPUI window drawing one model window (W1): the session list beside the
//! layout, splits with draggable borders, groups with their own strip of tabs,
//! drop zones. Gestures and commands become model calls through
//! [`shell::later`]; the view keeps only what a gesture needs while it lasts,
//! never a copy of the layout.

use gpui::{
    AnyElement, App, Context, DragMoveEvent, FocusHandle, Focusable, MouseButton, MouseUpEvent, Pixels, Point, Role,
    SharedString, Subscription, Window, div, prelude::*, px, relative,
};
use gpui_component::{ActiveTheme as _, IconName, Root, Sizable as _, h_flex, menu::ContextMenuExt as _};
use molf_settings::gui::Side as SidebarSide;
use molf_keymap::actions::{appearance, daemon as daemon_actions, keymap as keymap_actions, settings as settings_actions, workspace as ws_actions};
use molf_layout::{Axis, Content, GroupId, Node, Place, Side, SplitId, TabId, WindowId, Zone, drop_zone};

use super::{
    control::control_with_id,
    sessions::SessionList,
    shell::{self, Dragged, LinkState, Shell},
};
use crate::t;

/// A border between two children of a split, being dragged.
#[derive(Clone, Copy)]
struct BorderDrag {
    split: SplitId,
    boundary: usize,
}

/// What a dragged tab shows under the cursor.
struct DragGhost(SharedString);

impl Render for DragGhost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .px_2()
            .py_1()
            .rounded(px(4.))
            .bg(theme.secondary)
            .border_1()
            .border_color(theme.border)
            .text_color(theme.foreground)
            .text_sm()
            .child(self.0.clone())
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

fn side(dir: molf_keymap::Direction) -> Side {
    match dir {
        molf_keymap::Direction::Up => Side::Up,
        molf_keymap::Direction::Down => Side::Down,
        molf_keymap::Direction::Left => Side::Left,
        molf_keymap::Direction::Right => Side::Right,
    }
}

pub struct WindowView {
    pub id: WindowId,
    /// The tab the keyboard was last put into, so focus is moved only when
    /// the model's choice changes, not on every frame.
    focused: Option<TabId>,
    /// The layout revision last acted upon. When the layout changes, the
    /// keyboard goes where the model says, even when that is "nowhere" — a
    /// hidden terminal must not keep it (archive, windows.md).
    seen_revision: Option<u64>,
    /// The group and zone a dragged tab is over (W5), shown until release.
    hover: Option<(GroupId, Zone)>,
    /// Where focus was when a drag began: `Escape` puts it back (D76).
    focus_before_drag: Option<FocusHandle>,
    root_focus: FocusHandle,
    list: gpui::Entity<SessionList>,
    /// The next focus pass goes to the terminal even out of the list: the
    /// person showed a session from it, or left it with Escape.
    to_terminal: bool,
    _subscriptions: Vec<Subscription>,
}

impl WindowView {
    pub fn new(id: WindowId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let shell = shell::shell(cx);
        // Any change to the layout puts the keyboard back into this window's
        // active tab: a click on a strip or a border must not leave it on the
        // root, which takes focus on any click it sees.
        let observe = cx.observe(&shell, |_, _, cx| cx.notify());
        let activation = cx.observe_window_activation(window, move |this, window, cx| {
            if window.is_window_active() {
                let id = this.id;
                shell::later(cx, move |shell, cx| {
                    if shell.model.active_window() != id {
                        let _ = shell.apply(cx, |ws| ws.set_active_window(id));
                    } else {
                        // Back to a window already active: what is on view
                        // there is being looked at again (S10).
                        shell.mark_seen_if_looked_at(cx);
                    }
                });
            }
        });
        let bounds = cx.observe_window_bounds(window, |this, window, cx| Self::record_bounds(this.id, window, cx));
        // Where it opened counts too: without a move, bounds are never
        // reported, and the next start would put the window anywhere.
        Self::record_bounds(id, window, cx);
        window.on_window_should_close(cx, move |_, cx| {
            Self::request_close(id, cx);
            false
        });
        Self {
            id,
            focused: None,
            seen_revision: None,
            hover: None,
            focus_before_drag: None,
            root_focus: cx.focus_handle(),
            list: cx.new(|cx| SessionList::new(id, cx)),
            to_terminal: false,
            _subscriptions: vec![observe, activation, bounds],
        }
    }

    /// Back from the list to the terminal: the next frame gives the keyboard
    /// to the active tab, as after any change of the layout.
    pub fn focus_terminal(&mut self, cx: &mut Context<Self>) {
        self.seen_revision = None;
        self.focused = None;
        self.to_terminal = true;
        // With the list itself the active tab, "the terminal" is the one last
        // looked at in this window.
        self.act(cx, |shell, id, cx| {
            let on_list = shell.model.selected_tab(id).and_then(|t| shell.model.tab(t)).is_some_and(|t| t.is_list());
            if !on_list {
                return;
            }
            let last = shell
                .recent
                .iter()
                .filter_map(|s| shell.model.tab_of(molf_layout::SessionId(s.0)))
                .find(|tab| shell.model.find_tab(*tab).is_some_and(|(w, _)| w == id));
            if let Some(tab) = last {
                shell.apply(cx, |ws| ws.select(tab)).ok();
            }
        });
        cx.notify();
    }

    /// The window's close button. The model decides: another window alive —
    /// this one's tabs are hidden and reconcile closes it; the last one — the
    /// window process ends with the layout kept (W9).
    pub fn request_close(id: WindowId, cx: &mut App) {
        shell::later(cx, move |shell, cx| {
            if shell.apply(cx, |ws| ws.close_window(id)).is_err() {
                shell.quit(cx);
            }
        });
    }

    fn record_bounds(id: WindowId, window: &Window, cx: &mut App) {
        let b = window.bounds();
        let bounds = molf_layout::Bounds {
            x: f32::from(b.origin.x),
            y: f32::from(b.origin.y),
            width: f32::from(b.size.width),
            height: f32::from(b.size.height),
        };
        shell::later(cx, move |shell, cx| {
            if shell.model.window(id).is_some_and(|w| w.bounds != Some(bounds)) {
                let _ = shell.apply(cx, |ws| ws.set_bounds(id, bounds));
            }
        });
    }

    // ── Commands ────────────────────────────────────────────────────────

    fn act(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut Shell, WindowId, &mut Context<Shell>) + 'static) {
        let id = self.id;
        shell::later(cx, move |shell, cx| f(shell, id, cx));
    }

    fn with_model(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut molf_layout::Workspace, WindowId) + 'static) {
        self.act(cx, move |shell, id, cx| shell.apply(cx, |ws| f(ws, id)));
    }

    fn new_terminal(&mut self, place: impl FnOnce(&molf_layout::Window) -> Place + 'static, cx: &mut Context<Self>) {
        self.act(cx, move |shell, id, cx| {
            let Some(window) = shell.model.window(id) else { return };
            let place = place(window);
            let cwd = shell.cwd_for(id);
            shell.spawn_at(cwd, place, cx);
        });
    }

    fn register_actions(&self, root: gpui::Stateful<gpui::Div>, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        root.on_action(cx.listener(|this, _: &ws_actions::NewTerminal, _, cx| {
            this.new_terminal(|w| Place::Window(w.id), cx)
        }))
        .on_action(cx.listener(|this, _: &ws_actions::SplitRight, _, cx| {
            this.new_terminal(|w| Place::Edge { group: w.active_group(), side: Side::Right }, cx)
        }))
        .on_action(cx.listener(|this, _: &ws_actions::SplitDown, _, cx| {
            this.new_terminal(|w| Place::Edge { group: w.active_group(), side: Side::Down }, cx)
        }))
        .on_action(cx.listener(|this, _: &ws_actions::NewWindow, _, cx| {
            this.new_terminal(|_| Place::NewWindow { bounds: None }, cx)
        }))
        .on_action(cx.listener(|this, _: &ws_actions::CloseTab, _, cx| {
            this.with_model(cx, |ws, id| {
                if let Some(tab) = ws.selected_tab(id) {
                    let _ = ws.close_tab(tab);
                }
            })
        }))
        .on_action(cx.listener(|this, _: &ws_actions::DetachTab, window, cx| {
            // A window of its own beside this one; X11 honours the spot.
            let b = window.bounds();
            let bounds = molf_layout::Bounds {
                x: f32::from(b.origin.x) + 40.0,
                y: f32::from(b.origin.y) + 40.0,
                width: f32::from(b.size.width),
                height: f32::from(b.size.height),
            };
            this.with_model(cx, move |ws, id| drop(ws.detach(id, Some(bounds))))
        }))
        .on_action(cx.listener(|this, action: &ws_actions::MoveTabToWindow, _, cx| {
            let number = action.window as u32;
            this.with_model(cx, move |ws, id| {
                let target = ws.windows().iter().find(|w| w.number == number).map(|w| w.id);
                if let (Some(target), Some(tab)) = (target, ws.selected_tab(id))
                    && target != id
                {
                    let _ = ws.move_tab(tab, Place::Window(target));
                }
            })
        }))
        .on_action(cx.listener(|this, _: &ws_actions::NextTab, _, cx| this.with_model(cx, |ws, id| drop(ws.cycle(id, 1)))))
        .on_action(cx.listener(|this, _: &ws_actions::PreviousTab, _, cx| this.with_model(cx, |ws, id| drop(ws.cycle(id, -1)))))
        .on_action(cx.listener(|this, _: &ws_actions::MoveTabLeft, _, cx| this.with_model(cx, |ws, id| drop(ws.shift(id, -1)))))
        .on_action(cx.listener(|this, _: &ws_actions::MoveTabRight, _, cx| this.with_model(cx, |ws, id| drop(ws.shift(id, 1)))))
        .on_action(cx.listener(|this, action: &ws_actions::ActivateTab, _, cx| {
            let n = action.0 as usize;
            this.with_model(cx, move |ws, id| {
                // Nine is the last tab, however many there are.
                let n = if n == 9 { ws.window(id).map_or(9, |w| w.active().tabs().len()) } else { n };
                let _ = ws.activate_nth(id, n);
            })
        }))
        .on_action(cx.listener(|this, action: &ws_actions::FocusPane, _, cx| {
            let dir = side(action.dir);
            this.with_model(cx, move |ws, id| drop(ws.focus(id, dir)))
        }))
        .on_action(cx.listener(|this, action: &ws_actions::MoveTabToPane, _, cx| {
            let dir = side(action.dir);
            this.with_model(cx, move |ws, id| drop(ws.move_to_pane(id, dir)))
        }))
        .on_action(cx.listener(|this, _: &ws_actions::ToggleSidebar, _, cx| {
            this.act(cx, |shell, id, cx| {
                let side = shell.list_side();
                shell
                    .apply(cx, |ws| match ws.window(id).and_then(|w| w.list_tab()) {
                        Some(_) => ws.hide_list(id),
                        None => ws.show_list(id, side).map(drop),
                    })
                    .ok();
            })
        }))
        .on_action(cx.listener(|this, _: &ws_actions::FocusSidebar, _, cx| {
            // Into the list, showing it if it is hidden (W10, S2): its group
            // becomes the active one, and the keyboard follows the model there.
            this.act(cx, |shell, id, cx| {
                let side = shell.list_side();
                shell
                    .apply(cx, |ws| {
                        let tab = ws.show_list(id, side)?;
                        ws.select(tab)
                    })
                    .ok();
            })
        }))
        .on_action(cx.listener(|this, _: &ws_actions::CommandPalette, window, cx| {
            super::palette::open(this.id, this.root_focus.clone(), window, cx)
        }))
        .on_action(cx.listener(|this, _: &ws_actions::SwitchSession, window, cx| super::switcher::open(this.id, window, cx)))
        .on_action(cx.listener(|this, action: &appearance::SelectTheme, _, cx| {
            let name = action.name.clone();
            this.act(cx, move |shell, _, cx| shell.select_theme(&name, cx))
        }))
        .on_action(cx.listener(|this, _: &appearance::SelectModeSystem, _, cx| this.act(cx, |shell, _, cx| shell.select_mode("system", cx))))
        .on_action(cx.listener(|this, _: &appearance::SelectModeLight, _, cx| this.act(cx, |shell, _, cx| shell.select_mode("light", cx))))
        .on_action(cx.listener(|this, _: &appearance::SelectModeDark, _, cx| this.act(cx, |shell, _, cx| shell.select_mode("dark", cx))))
        .on_action(cx.listener(|this, _: &settings_actions::OpenFile, _, cx| {
            this.act(cx, |shell, id, cx| shell.open_config_file(shell.dirs.settings_file(), id, cx))
        }))
        .on_action(cx.listener(|this, _: &keymap_actions::OpenFile, _, cx| {
            this.act(cx, |shell, id, cx| shell.open_config_file(shell.dirs.keymap_file(), id, cx))
        }))
        .on_action(cx.listener(|this, _: &daemon_actions::OpenFile, _, cx| {
            this.act(cx, |shell, id, cx| shell.open_config_file(shell.dirs.daemon_file(), id, cx))
        }))
        .on_action(cx.listener(|this, _: &ws_actions::Quit, _, cx| this.act(cx, |shell, _, cx| shell.quit(cx))))
        .on_action(cx.listener(|this, _: &ws_actions::QuitAndStopSessions, _, cx| {
            this.act(cx, |shell, _, cx| shell.quit_and_stop(cx))
        }))
        .on_action(cx.listener(Self::cancel_drag))
    }

    // ── Dragging a tab ──────────────────────────────────────────────────

    fn begin_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus_before_drag.is_none() {
            self.focus_before_drag = window.focused(cx);
            // Escape must reach `CancelDrag`, not a focused terminal.
            window.focus(&self.root_focus, cx);
        }
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) -> Option<Dragged> {
        self.hover = None;
        // The drag took the focus to the root; the next frame gives it to
        // whatever tab the model now selects.
        if self.focus_before_drag.take().is_some() {
            self.seen_revision = None;
        }
        cx.notify();
        shell::shell(cx).update(cx, |shell, _| shell.drag.take())
    }

    fn cancel_drag(&mut self, _: &ws_actions::CancelDrag, window: &mut Window, cx: &mut Context<Self>) {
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
    ///
    /// Which window is under the pointer is asked of the compositor, not
    /// worked out from window bounds: on Wayland every window's origin reads
    /// (0, 0), and on X11 the arithmetic cannot see a stranger's window lying
    /// on top. The compositor tells a window the pointer entered it only once
    /// the button is up (the press grabbed the pointer), so the answer comes a
    /// moment after the release.
    fn drop_outside(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.end_drag(cx) else { return };
        let area = window.viewport_size();
        let p = event.position;
        if p.x >= px(0.) && p.y >= px(0.) && p.x < area.width && p.y < area.height {
            return;
        }
        let origin = window.bounds().origin;
        let (x, y) = (f32::from(origin.x + p.x), f32::from(origin.y + p.y));
        let size = window.bounds().size;
        let (width, height) = (f32::from(size.width), f32::from(size.height));
        let here = self.id;
        cx.spawn(async move |_, cx| {
            let mut target = None;
            for _ in 0..HOVER_CHECKS {
                cx.background_executor().timer(HOVER_CHECK_EVERY).await;
                target = cx.update(|cx| hovered_window(here, cx));
                if target.is_some() {
                    break;
                }
            }
            cx.update(|cx| {
                shell::later(cx, move |shell, cx| {
                    let place = match target {
                        Some(other) => Place::Window(other),
                        // The tab's strip lands under the cursor.
                        None => Place::NewWindow { bounds: Some(molf_layout::Bounds { x: x - 60.0, y: y - 15.0, width, height }) },
                    };
                    shell.place(drag, place, cx);
                })
            });
        })
        .detach();
    }

    fn drop_on_group(&mut self, group: GroupId, drag: &Dragged, cx: &mut Context<Self>) {
        let zone = match self.hover {
            Some((g, zone)) if g == group => zone,
            _ => Zone::Center,
        };
        let dragged = *drag;
        self.end_drag(cx);
        let place = match zone {
            Zone::Center => Place::Group { group, index: None },
            Zone::Edge(side) => Place::Edge { group, side },
        };
        shell::later(cx, move |shell, cx| shell.place(dragged, place, cx));
    }

    fn drop_on_strip(&mut self, group: GroupId, index: Option<usize>, drag: &Dragged, cx: &mut Context<Self>) {
        let dragged = *drag;
        self.end_drag(cx);
        shell::later(cx, move |shell, cx| shell.place(dragged, Place::Group { group, index }, cx));
    }

    fn hover_group(&mut self, group: GroupId, event: &DragMoveEvent<Dragged>, cx: &mut Context<Self>) {
        let b = event.bounds;
        let p = event.event.position;
        let next = if b.contains(&p) {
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
            Node::Group(group) => self.group(group, group.id == active, cx),
            Node::Split(split) => {
                let id = split.id;
                let axis = split.axis;
                let mut container = div().id(("split", id.0)).size_full().flex().min_w_0().min_h_0();
                container = match axis {
                    Axis::Horizontal => container.flex_row(),
                    Axis::Vertical => container.flex_col(),
                };
                container = container.on_drag_move(cx.listener(move |_, event: &DragMoveEvent<BorderDrag>, _, cx| {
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
                    let min = MIN_GROUP / extent;
                    shell::later(cx, move |shell, cx| {
                        // Measured from the model each time: the ratios drawn
                        // last frame are stale after the first step.
                        let now: Option<f32> = shell
                            .model
                            .windows()
                            .iter()
                            .find_map(|w| w.root().split(id))
                            .map(|s| s.children[..=drag.boundary].iter().map(|c| c.ratio).sum());
                        if let Some(now) = now {
                            let _ = shell.apply(cx, |ws| ws.resize(id, drag.boundary, target - now, min));
                        }
                    });
                }));
                let border_color = cx.theme().border;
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
                            .bg(border_color)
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

    fn group(&self, group: &molf_layout::Group, active: bool, cx: &mut Context<Self>) -> AnyElement {
        let gid = group.id;
        let shell = shell::shell(cx);
        let theme = cx.theme().clone();
        // The other windows a tab here can be sent to (P16 in the archive).
        let targets: Vec<(u32, WindowId)> =
            shell.read(cx).model.windows().iter().filter(|w| w.id != self.id).map(|w| (w.number, w.id)).collect();
        let strip = div()
            .id(("strip", gid.0))
            .debug_selector(move || format!("strip-{}", gid.0))
            .h(px(STRIP))
            .flex_none()
            .flex()
            .flex_row()
            .overflow_x_hidden()
            .bg(theme.tab_bar)
            .border_b_1()
            .border_color(theme.border)
            .drag_over::<Dragged>(move |style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(move |this, drag: &Dragged, _, cx| this.drop_on_strip(gid, None, drag, cx)))
            .children(group.tabs().iter().enumerate().map(|(i, tab)| {
                let selected = group.selected_index() == i;
                let tab_id = tab.id;
                let session = tab.session().and_then(|s| shell.read(cx).session(molf_proto::SessionId(s.0)));
                let label: SharedString = match tab.content {
                    Content::SessionList => t!("sessions-title").into(),
                    Content::Session(_) => session.map(|s| s.name.clone()).unwrap_or_default().into(),
                };
                // The agent's dot on the tab as in the list (W4, S8).
                let dot = session.and_then(|s| super::sessions::agent_dot(s, &theme));
                let bell = tab.session().and_then(|s| shell.read(cx).view(s)).is_some_and(|v| v.read(cx).bell);
                let ghost = label.clone();
                control_with_id(("tab", tab_id.0), Role::Tab, label.clone())
                    .debug_selector(move || format!("tab-{}", tab_id.0))
                    .flex_none()
                    .max_w(px(220.))
                    .px_3()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .text_color(if selected { theme.tab_active_foreground } else { theme.tab_foreground })
                    .when(selected, |d| d.bg(theme.tab_active))
                    // Where the keyboard goes: the selected tab of the active
                    // group carries the accent.
                    .border_t_2()
                    .border_color(if selected && active { theme.primary } else { gpui::transparent_black() })
                    .children(dot)
                    .when(bell, |d| d.child(div().size(px(7.)).rounded_full().bg(theme.warning)))
                    .child(div().overflow_hidden().text_ellipsis().whitespace_nowrap().child(label))
                    .child(
                        control_with_id(("close", tab_id.0), Role::Button, t!("tab-close"))
                            .debug_selector(move || format!("close-{}", tab_id.0))
                            .p(px(2.))
                            .rounded(px(3.))
                            .text_color(theme.muted_foreground)
                            .hover(|s| s.bg(theme.secondary_hover))
                            .child(gpui_component::Icon::new(IconName::Close).xsmall())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.with_model(cx, move |ws, _| drop(ws.close_tab(tab_id)));
                            })),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.with_model(cx, move |ws, _| drop(ws.select(tab_id)))))
                    .on_drag(Dragged::Tab(tab_id), move |drag, _, _, cx| {
                        // Kept where a release outside every window can find
                        // it; this window is mid-update here, so the view
                        // itself hears of the drag from its root (W6).
                        let drag = *drag;
                        shell::shell(cx).update(cx, |shell, _| shell.drag = Some(drag));
                        let ghost = ghost.clone();
                        cx.new(|_| DragGhost(ghost))
                    })
                    .drag_over::<Dragged>(|style, _, _, cx| style.bg(cx.theme().drop_target))
                    .on_drop(cx.listener(move |this, drag: &Dragged, _, cx| {
                        cx.stop_propagation();
                        this.drop_on_strip(gid, Some(i), drag, cx)
                    }))
                    .context_menu({
                        let targets = targets.clone();
                        move |menu, _, _| {
                            use gpui_component::menu::PopupMenuItem;
                            let mut menu = menu;
                            for (number, target) in targets.iter().copied() {
                                menu = menu.item(PopupMenuItem::new(t!("move-to-window", n = number)).on_click(move |_, _, cx| {
                                    shell::later(cx, move |shell, cx| drop(shell.apply(cx, |ws| ws.move_tab(tab_id, Place::Window(target)))))
                                }));
                            }
                            menu.item(PopupMenuItem::new(t!("tab-close")).on_click(move |_, _, cx| {
                                shell::later(cx, move |shell, cx| drop(shell.apply(cx, |ws| ws.close_tab(tab_id))))
                            }))
                        }
                    })
            }))
            // `+` above the list is a new terminal, as `NewTerminal` from
            // here (S2): it goes beside the list, not into its group.
            .when(group.tabs().iter().any(|t| t.is_list()), |strip| {
                use gpui_component::button::{Button, ButtonVariants as _};
                strip.child(div().flex_1()).child(
                    div().h_full().flex().items_center().px_1().child(
                        Button::new(("new-terminal", gid.0))
                            .icon(IconName::Plus)
                            .ghost()
                            .xsmall()
                            .tooltip_with_action(t!("sessions-new-terminal"), &ws_actions::NewTerminal, None)
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(ws_actions::NewTerminal), cx)),
                    ),
                )
            });

        let content = match group.selected().map(|tab| tab.content) {
            Some(Content::SessionList) => div().size_full().bg(theme.sidebar).child(self.list.clone()).into_any_element(),
            Some(Content::Session(session)) => {
                shell.read(cx).view(session).cloned().map(|view| view.into_any_element()).unwrap_or_else(|| div().into_any_element())
            }
            None => div().into_any_element(),
        };
        let zone = self.hover.filter(|(g, _)| *g == gid).map(|(_, z)| z);
        let overlay = theme.drop_target;
        let body = div()
            .id(("body", gid.0))
            .debug_selector(move || format!("body-{}", gid.0))
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .child(content)
            .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<Dragged>, _, cx| this.hover_group(gid, event, cx)))
            .on_drop(cx.listener(move |this, drag: &Dragged, _, cx| this.drop_on_group(gid, drag, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| this.with_model(cx, move |ws, _| drop(ws.focus_group(gid)))))
            .when_some(zone, |body, zone| body.child(zone_overlay(zone, overlay)));

        div()
            .id(("group", gid.0))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .child(strip)
            .child(body)
            .into_any_element()
    }

    /// The window's own strip above the layout: what is wrong with the
    /// configuration, and the appearance menu (C3, C12).
    fn top_bar(&self, shell: &Shell, cx: &App) -> AnyElement {
        use gpui_component::{
            Sizable as _,
            button::{Button, ButtonVariants as _},
            menu::DropdownMenu as _,
        };
        let theme = cx.theme();
        let problems = shell.config_problems.clone();
        let count = problems.len();
        let shown = theme.theme_name().clone();
        let mode = shell.settings.settings().appearance.mode;
        let themes = crate::themes::available(cx);
        let badge = (count > 0).then(|| {
            Button::new("config-problems")
                .label(SharedString::from(t!("config-problems", count = count)))
                .danger()
                .xsmall()
                .on_click(move |_, window, cx| {
                    use gpui_component::WindowExt as _;
                    let problems = problems.clone();
                    window.open_dialog(cx, move |dialog, _, _| {
                        dialog.title(SharedString::from(t!("config-problems-title"))).w(px(720.)).child(
                            gpui_component::v_flex()
                                .gap_1()
                                .children(problems.iter().map(|p| div().text_sm().font_family("Lilex").child(SharedString::from(p.clone())))),
                        )
                    });
                })
        });
        let menu = Button::new("appearance-menu")
            .icon(IconName::Palette)
            .ghost()
            .xsmall()
            .tooltip(t!("appearance-menu"))
            .dropdown_menu(move |menu, window, cx| {
                use molf_settings::gui::Mode;
                let mut menu = menu.submenu(t!("appearance-mode"), window, cx, move |sub, _, _| {
                    sub.menu_with_check(t!("cmd-appearance-select-mode-system"), mode == Mode::System, Box::new(appearance::SelectModeSystem))
                        .menu_with_check(t!("cmd-appearance-select-mode-light"), mode == Mode::Light, Box::new(appearance::SelectModeLight))
                        .menu_with_check(t!("cmd-appearance-select-mode-dark"), mode == Mode::Dark, Box::new(appearance::SelectModeDark))
                });
                menu = menu.separator();
                // The check marks the theme actually on screen, not the one
                // configured for a mode that is not showing (F7 in the archive).
                for (name, _) in &themes {
                    menu = menu.menu_with_check(
                        name.clone(),
                        *name == shown,
                        Box::new(appearance::SelectTheme { name: name.to_string() }),
                    );
                }
                menu.scrollable(true).max_h(px(520.))
            });
        // The list has no key of its own to show it (W11), so without this
        // button a window whose list is folded — every moved-out window (W8)
        // — gives no hint that there is one.
        let side = shell.settings.settings().sidebar.side;
        let toggle = Button::new("toggle-sidebar")
            .icon(match side {
                SidebarSide::Left => IconName::PanelLeft,
                SidebarSide::Right => IconName::PanelRight,
            })
            .ghost()
            .xsmall()
            .tooltip_with_action(t!("cmd-workspace-toggle-sidebar"), &ws_actions::ToggleSidebar, None)
            .on_click(|_, window, cx| window.dispatch_action(Box::new(ws_actions::ToggleSidebar), cx));
        let (first, last) = match side {
            SidebarSide::Left => (Some(toggle), None),
            SidebarSide::Right => (None, Some(toggle)),
        };
        // With two windows or more each says which it is, as the list does.
        let badge_number = (shell.model.windows().len() > 1).then(|| shell.model.window(self.id).map(|w| w.number)).flatten();
        let window_badge = badge_number.map(|n| {
            div()
                .flex_none()
                .px(px(6.))
                .rounded(px(4.))
                .border_1()
                .border_color(theme.border)
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(SharedString::from(t!("session-in-window", n = n)))
        });
        // A window with one terminal puts it back where it came from (W22).
        let reattach = shell.model.reattach_target(self.id).map(|_| {
            Button::new("reattach")
                .icon(IconName::ArrowLeft)
                .ghost()
                .xsmall()
                .tooltip_with_action(t!("window-reattach"), &ws_actions::DetachTab, None)
                .on_click(|_, window, cx| window.dispatch_action(Box::new(ws_actions::DetachTab), cx))
        });
        h_flex()
            .w_full()
            .h(px(28.))
            .flex_none()
            .px_2()
            .gap_2()
            .items_center()
            .bg(theme.title_bar)
            .border_b_1()
            .border_color(theme.title_bar_border)
            .children(first)
            .children(window_badge)
            .child(div().flex_1())
            .children(reattach)
            .children(badge)
            .child(menu)
            .children(last)
            .into_any_element()
    }

    /// What the window says when it has nothing to show, or no daemon.
    fn status(&self, shell: &Shell, cx: &App) -> Option<AnyElement> {
        let text = match &shell.link_state {
            LinkState::Connecting => t!("daemon-connecting"),
            LinkState::Reconnecting => t!("daemon-reconnecting"),
            LinkState::Stopped => t!("daemon-stopped"),
            LinkState::Failed(_) => t!("daemon-failed", log = shell.dirs.daemon_log().display().to_string()),
            LinkState::Connected => return None,
        };
        let theme = cx.theme();
        Some(
            h_flex()
                .w_full()
                .px_3()
                .py_1()
                .text_sm()
                .bg(theme.secondary)
                .text_color(theme.muted_foreground)
                .child(text)
                .into_any_element(),
        )
    }
}

/// How long a drop outside the window waits to hear which of our windows
/// the pointer entered: the enter follows the release within a round trip to
/// the compositor; nothing heard by then means no window of ours is there.
const HOVER_CHECKS: u32 = 10;
const HOVER_CHECK_EVERY: std::time::Duration = std::time::Duration::from_millis(20);

/// The one of our windows, other than `except`, that the pointer is over.
fn hovered_window(except: WindowId, cx: &mut App) -> Option<WindowId> {
    let shell = shell::shell(cx);
    let candidates: Vec<(WindowId, gpui::AnyWindowHandle)> =
        shell.read(cx).model.windows().iter().filter(|w| w.id != except).filter_map(|w| Some((w.id, shell.read(cx).handle(w.id)?))).collect();
    candidates.into_iter().find_map(|(id, handle)| handle.update(cx, |_, window, _| window.is_window_hovered()).ok()?.then_some(id))
}

/// The part of a group a drop would take, tinted.
fn zone_overlay(zone: Zone, color: gpui::Hsla) -> impl IntoElement {
    let base = div().absolute().bg(color);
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
        let shell_entity = shell::shell(cx);
        let Some(model) = shell_entity.read(cx).model.window(self.id).cloned() else { return div().into_any_element() };
        let count = shell_entity.read(cx).model.windows().len();
        // "molf", and with two or more windows "molf — N" (W8).
        let title = if count > 1 { t!("window-title-numbered", n = model.number) } else { t!("window-title") };
        window.set_window_title(&title);

        // The keyboard follows the model: when the selected tab of the active
        // group changes, it gets the focus — unless a drag holds it.
        let target = model.active().selected().map(|t| (t.id, t.content));
        let dragging = shell_entity.read(cx).drag.is_some();
        let revision = shell_entity.read(cx).layout_revision;
        if !dragging && (self.seen_revision != Some(revision) || target.map(|t| t.0) != self.focused) {
            self.seen_revision = Some(revision);
            // Another tab came to the front — a new terminal, one shown from
            // the list: the keyboard goes to it even from the list.
            let another = target.map(|t| t.0) != self.focused;
            self.focused = target.map(|t| t.0);

            let list_open = model.list_tab().is_some();
            let view = target.and_then(|(_, content)| match content {
                Content::Session(session) => shell_entity.read(cx).view(session).cloned(),
                Content::SessionList => None,
            });
            match view {
                // The list is the selected tab of the active group: it takes
                // the keyboard, as a terminal would.
                None if matches!(target, Some((_, Content::SessionList))) => {
                    let list = self.list.clone();
                    window.defer(cx, move |window, cx| list.update(cx, |list, cx| list.focus_list(window, cx)));
                }
                Some(view) => {
                    // The list keeps the keyboard it was given — news from
                    // the daemon does not take it away — unless the person
                    // asked to go to the terminal or brought another tab up.
                    if self.to_terminal || another || !self.list.read(cx).has_focus(window, cx) {
                        window.focus(&view.focus_handle(cx), cx)
                    }
                }
                // An empty window: the keyboard goes to the list (W9).
                None if list_open => {
                    let list = self.list.clone();
                    window.defer(cx, move |window, cx| list.update(cx, |list, cx| list.focus_list(window, cx)));
                }
                None => window.focus(&self.root_focus, cx),
            }
            self.to_terminal = false;
        }

        let status = self.status(shell_entity.read(cx), cx);
        let top_bar = self.top_bar(shell_entity.read(cx), cx);
        let theme = cx.theme().clone();
        let root = div()
            .id("root")
            .track_focus(&self.root_focus)
            .key_context(if dragging { "Workspace Dragging" } else { "Workspace" })
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            // The window that started a drag hears every move and the
            // release, wherever they happen (W7).
            .on_drag_move(cx.listener(|this, _: &DragMoveEvent<Dragged>, window, cx| this.begin_drag(window, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::drop_outside))
            // A release inside the window but on no target ends the gesture.
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.end_drag(cx);
            }));
        let root = self.register_actions(root, cx);
        let body = div()
            .id("body")
            .flex_1()
            .min_h_0()
            .flex()
            .child(div().flex_1().min_w_0().h_full().flex().child(self.node(model.root(), model.active_group(), window, cx)));
        root.child(top_bar)
            .children(status)
            .child(body)
            .children(Root::render_notification_layer(window, cx))
            .children(Root::render_dialog_layer(window, cx))
            .into_any_element()
    }
}
