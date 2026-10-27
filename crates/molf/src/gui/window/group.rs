//! The layout as drawn (D289): the session list's group as the sidebar when
//! it stands alone at an edge of the window's row, everything else on one
//! island — splits with a hairline between their groups, each group with its
//! own tab bar, and the drop zones over their bodies.

use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _};
use gpui_kit::{AnyElement, Context, DragMoveEvent, MouseButton, Window, div, prelude::*, px, relative};
use molf_keymap::actions::workspace as ws_actions;
use molf_layout::{Axis, Child, Content, Group, GroupId, Node, Place, Side, Split, SplitId, Zone};

use super::{Frame, Targets, WindowView, tab::Strip};
use crate::gui::look;
use crate::gui::scale::rems_from_px;
use crate::gui::shell::{self, Dragged, Shell};
use crate::t;

/// A border between two children of a split, being dragged.
#[derive(Clone, Copy)]
pub(super) struct BorderDrag {
    pub split: SplitId,
    pub boundary: usize,
}

struct Nothing;

impl Render for Nothing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// The thinnest a group gets when a border is dragged.
const MIN_GROUP: f32 = 80.0;

/// Where the session list stands (D289).
#[derive(Clone, Copy)]
pub(super) enum Shape<'a> {
    /// Alone in its group at an edge of the window's row — or the window's
    /// only group: the sidebar, on the window's material. `row` is the split
    /// it stands in, with its index there.
    Sidebar { group: &'a Group, row: Option<(&'a Split, usize)>, left: bool },
    /// Anywhere else, or hidden: the island takes the window.
    Island,
}

impl<'a> Shape<'a> {
    /// `edge` places a list that is the window's only group.
    pub fn of(root: &'a Node, edge_left: bool) -> Self {
        match root {
            Node::Group(group) if group.only_list() => Shape::Sidebar { group, row: None, left: edge_left },
            Node::Split(split) if split.axis == Axis::Horizontal => {
                let only_list =
                    |child: Option<&Child>| matches!(child.map(|c| &c.node), Some(Node::Group(g)) if g.only_list());
                let last = split.children.len().saturating_sub(1);
                if only_list(split.children.first()) {
                    let Some(Child { node: Node::Group(group), .. }) = split.children.first() else {
                        return Shape::Island;
                    };
                    Shape::Sidebar { group, row: Some((split, 0)), left: true }
                } else if only_list(split.children.last()) {
                    let Some(Child { node: Node::Group(group), .. }) = split.children.last() else {
                        return Shape::Island;
                    };
                    Shape::Sidebar { group, row: Some((split, last)), left: false }
                } else {
                    Shape::Island
                }
            }
            _ => Shape::Island,
        }
    }

    /// The island's children: every child of the row but the sidebar's.
    pub fn island_children(&self) -> Option<Vec<(usize, &'a Child)>> {
        let Shape::Sidebar { row: Some((split, at)), .. } = self else { return None };
        Some(split.children.iter().enumerate().filter(|(i, _)| i != at).collect())
    }
}

impl WindowView {
    // ── Drawing ─────────────────────────────────────────────────────────
    //
    // The helpers take the shell and the theme by reference: the frame reads
    // the model where it is, with no copy of the window to get out of a
    // borrow.

    /// The children of the window's row that stand on the island, side by
    /// side: a row of their own, whose borders are still the row's. A border
    /// dragged here is put back into the row's terms — the island is
    /// narrower than the row by the sidebar.
    #[allow(clippy::too_many_arguments, reason = "the frame's context, passed down the tree as `node` passes it")]
    pub(super) fn island_row(
        &self,
        split: &Split,
        children: &[(usize, &Child)],
        active: GroupId,
        shell: &Shell,
        targets: &Targets,
        frame: &Frame,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = split.id;
        let before: f32 = split.children.iter().take(children.first().map_or(0, |(i, _)| *i)).map(|c| c.ratio).sum();
        let share: f32 = children.iter().map(|(_, c)| c.ratio).sum();
        let mut row = div().id(("island-row", id.0)).size_full().flex().flex_row().min_w_0().min_h_0();
        row = row.on_drag_move(cx.listener(move |_, event: &DragMoveEvent<BorderDrag>, _, cx| {
            let drag = *event.drag(cx);
            if drag.split != id {
                return;
            }
            let (start, extent) = (event.bounds.origin.x, f32::from(event.bounds.size.width));
            if extent <= 0.0 {
                return;
            }
            let target = before + f32::from(event.event.position.x - start) / extent * share;
            let min = MIN_GROUP / extent * share;
            shell::later(cx, move |shell, cx| {
                drop(shell.apply(cx, |ws| ws.set_boundary(id, drag.boundary, target, min)))
            });
        }));
        for (n, (i, child)) in children.iter().enumerate() {
            if n > 0 {
                // The border before child `i` is the row's boundary `i - 1`.
                row = row.child(self.split_line(id, *i - 1, Axis::Horizontal, frame));
            }
            row = row.child(self.cell(&child.node, child.ratio, active, shell, targets, frame, cx));
        }
        row.into_any_element()
    }

    pub(super) fn node(
        &self,
        node: &Node,
        active: GroupId,
        shell: &Shell,
        targets: &Targets,
        frame: &Frame,
        cx: &Context<Self>,
    ) -> AnyElement {
        match node {
            Node::Group(group) => self.group(group, group.id == active, shell, targets, frame, cx),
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
                    // The border goes where the pointer is, not by a delta from
                    // the ratios drawn last frame: those are stale after the
                    // first step.
                    shell::later(cx, move |shell, cx| {
                        drop(shell.apply(cx, |ws| ws.set_boundary(id, drag.boundary, target, min)))
                    });
                }));
                let count = split.children.len();
                for (i, child) in split.children.iter().enumerate() {
                    container = container.child(self.cell(&child.node, child.ratio, active, shell, targets, frame, cx));
                    if i + 1 < count {
                        container = container.child(self.split_line(id, i, axis, frame));
                    }
                }
                container.into_any_element()
            }
        }
    }

    /// One child of a split, its share of the extent.
    #[allow(clippy::too_many_arguments, reason = "the frame's context, passed down the tree as `node` passes it")]
    fn cell(
        &self,
        node: &Node,
        ratio: f32,
        active: GroupId,
        shell: &Shell,
        targets: &Targets,
        frame: &Frame,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut cell = div()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .child(self.node(node, active, shell, targets, frame, cx));
        // Grow by share from a zero basis: the borders take their pixels
        // first and the rest is split exactly by ratio.
        cell.style().flex_basis = Some(relative(0.).into());
        cell.style().flex_grow = Some(ratio);
        cell.style().flex_shrink = Some(1.);
        cell
    }

    /// The border between two groups on the island: a hairline in a few
    /// pixels that take the pointer (D289).
    fn split_line(&self, split: SplitId, boundary: usize, axis: Axis, frame: &Frame) -> impl IntoElement + use<> {
        let line = div().bg(frame.chrome.edge);
        let line = match axis {
            Axis::Horizontal => line.w(px(1.)).h_full(),
            Axis::Vertical => line.h(px(1.)).w_full(),
        };
        // Named within its split, whose own id scopes it.
        let border = div()
            .id(("border", boundary))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            // Grabbing a border is not a reason to take the keyboard from the
            // terminal.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_drag(BorderDrag { split, boundary }, |_, _, _, cx| cx.new(|_| Nothing))
            .child(line);
        match axis {
            Axis::Horizontal => border.w(px(look::SPLIT_GRAB)).h_full().cursor_col_resize(),
            Axis::Vertical => border.h(px(look::SPLIT_GRAB)).w_full().cursor_row_resize(),
        }
    }

    pub(super) fn group(
        &self,
        group: &Group,
        active: bool,
        shell: &Shell,
        targets: &Targets,
        frame: &Frame,
        cx: &Context<Self>,
    ) -> AnyElement {
        let gid = group.id;
        let tab_count = group.tabs().len();
        let chrome = frame.chrome;
        let strip_of = Strip { group: gid, selected: group.selected_index(), active, shell, targets, frame };
        // The island's corners carry what the window says of itself (D287):
        // the top-left one after the macOS buttons, and the window's leading
        // items when no sidebar carries them.
        let top_left = frame.top_left == Some(gid);
        let top_right = frame.top_right == Some(gid);
        let lead = if top_left && frame.lead { self.lead(shell, false, cx) } else { Vec::new() };
        let trail = if top_right { self.trail(shell, !frame.lead, cx) } else { Vec::new() };
        let lights = (top_left && frame.lights).then(|| {
            // From the island's left edge to the end of the buttons' room.
            let room = look::TRAFFIC_LIGHTS_SPACE - look::ISLAND_INSET - 1.0;
            self.grip(("grip-lights", gid.0), div().flex_none().w(px(room)).h_full())
        });
        let tabs = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_row()
            .items_center()
            .gap(rems_from_px(2.))
            .overflow_x_hidden()
            .children(group.tabs().iter().enumerate().flat_map(|(i, tab)| {
                // A line where the pinned sessions' tabs end and the others
                // begin (D115); the list's tab stands with the pinned ones
                // but draws no line of its own. Dropped on the line, a tab
                // is pinned and last among them (D123).
                let pinned =
                    |tab: &molf_layout::Tab| tab.session().and_then(|s| shell.session(s)).is_some_and(|s| s.pinned);
                let boundary = i > 0 && !pinned(tab) && tab.session().is_some() && pinned(&group.tabs()[i - 1]);
                let line = boundary.then(|| {
                    div()
                        .debug_selector(move || format!("line-{}", gid.0))
                        .flex_none()
                        .h_full()
                        .px_1()
                        .flex()
                        .items_center()
                        .rounded(rems_from_px(look::HOVER_RADIUS))
                        .drag_over::<Dragged>(|style, _, _, cx| style.bg(cx.theme().drop_target))
                        .on_drop(cx.listener(move |this, drag: &Dragged, window, cx| {
                            cx.stop_propagation();
                            this.drop_on_strip(gid, i, true, drag, window, cx)
                        }))
                        .child(div().w(px(1.)).h(rems_from_px(look::TAB_HEIGHT / 2.)).bg(chrome.edge))
                        .into_any_element()
                });
                line.into_iter().chain(std::iter::once(self.tab(&strip_of, i, tab, cx)))
            }))
            // `+` after the last tab of the island's top-right group, as a
            // browser has it: a new terminal, as `NewTerminal` (S2).
            .when(top_right, |tabs| tabs.child(self.new_terminal_buttons(gid, shell)))
            // Past the tabs the bar is chrome the window moves by.
            .child(self.grip(("grip-strip", gid.0), div().flex_1().min_w(rems_from_px(8.)).h_full()));
        let strip = div()
            .id(("strip", gid.0))
            .debug_selector(move || format!("strip-{}", gid.0))
            .h(rems_from_px(look::TAB_BAR_HEIGHT))
            .flex_none()
            .px(rems_from_px(6.))
            .flex()
            .flex_row()
            .items_center()
            .gap(rems_from_px(2.))
            .drag_over::<Dragged>(move |style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(move |this, drag: &Dragged, window, cx| {
                this.drop_on_strip(gid, tab_count, false, drag, window, cx)
            }))
            .children(lights)
            .children(lead)
            .child(tabs)
            .children(trail);

        let shows_list = group.selected().is_some_and(|tab| tab.is_list());
        let content = match group.selected().map(|tab| tab.content) {
            Some(Content::SessionList) => div().size_full().child(self.list.clone()).into_any_element(),
            Some(Content::Session(session)) => shell
                .view(session)
                .cloned()
                .map(|view| view.into_any_element())
                .unwrap_or_else(|| div().into_any_element()),
            None => div().into_any_element(),
        };
        let body =
            self.group_body(gid, shows_list, content, cx).px(rems_from_px(look::CONTENT_INSET)).pb(rems_from_px(4.));

        div().id(("group", gid.0)).size_full().flex().flex_col().child(strip).child(body).into_any_element()
    }

    /// What is shown in a group, with what a drag over it does: the zone a
    /// drop would take, tinted, and the drop itself. The sidebar's list sits
    /// in one as well.
    pub(super) fn group_body(
        &self,
        gid: GroupId,
        shows_list: bool,
        content: AnyElement,
        cx: &Context<Self>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        let zone = self.hover.filter(|(g, _)| *g == gid).map(|(_, z)| z);
        let overlay = cx.theme().drop_target;
        div()
            .id(("body", gid.0))
            .debug_selector(move || format!("body-{}", gid.0))
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .child(content)
            .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<Dragged>, _, cx| {
                this.hover_group(gid, shows_list, event, cx)
            }))
            .on_drop(cx.listener(move |this, drag: &Dragged, window, cx| {
                this.drop_on_group(gid, shows_list, drag, window, cx)
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| this.with_model(cx, move |ws, _| drop(ws.focus_group(gid)))),
            )
            .when_some(zone, |body, zone| body.child(zone_overlay(zone, overlay)))
    }

    /// `+` and, with more than one host, the arrow beside it for the
    /// others (D211); `+` itself goes where the tab in front is.
    pub(super) fn new_terminal_buttons(&self, gid: GroupId, shell: &Shell) -> impl IntoElement + use<> {
        use gpui_kit::component::button::{Button, ButtonVariants as _};
        use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
        // More than one host: an arrow beside "+" for the
        // others (D211); "+" itself goes where the tab in front is.
        let choose = (shell.hosts().len() > 1).then(|| {
            let window = self.id;
            Button::new(("new-terminal-on", gid.0))
                .icon(IconName::ChevronDown)
                .ghost()
                .xsmall()
                .accessibility_label(t!("new-terminal-choose"))
                .dropdown_menu(move |menu, _, cx| {
                    let (front, hosts) = {
                        let shell = shell::shell(cx);
                        let shell = shell.read(cx);
                        let front = shell.host_for(window);
                        let hosts: Vec<(crate::gui::table::HostId, String)> = shell
                            .hosts()
                            .into_iter()
                            .filter(|c| shell.connected_to(*c))
                            .map(|c| (c, shell.host_name(c)))
                            .collect();
                        (front, hosts)
                    };
                    let mut menu = menu.label(t!("new-terminal-on"));
                    for (host, name) in hosts {
                        menu = menu.item(PopupMenuItem::new(name).checked(host == front).on_click(move |_, _, cx| {
                            shell::later(cx, move |shell, cx| {
                                let (host, cwd) = shell.new_terminal_at(window, Some(host));
                                shell.spawn_at(host, cwd, Place::Window(window), cx);
                            })
                        }));
                    }
                    menu.separator().item(
                        PopupMenuItem::new(t!("cmd-workspace-connect-host")).action(Box::new(ws_actions::ConnectHost)),
                    )
                })
        });
        let plus = Button::new(("new-terminal", gid.0)).icon(IconName::Plus).ghost().small();
        // What to start, at the button (D445): an item picked is its
        // command, as its key — in the tab in front's folder, on its host,
        // in the project the window shows. With the menu off or nothing but
        // a terminal to offer (no agent line, no program, no DeepSeek on
        // that host), "+" is the terminal it always was.
        // The host it starts on decides DeepSeek (D459): the tab in front's.
        let (host, here) = (shell.agent_folder(self.id).0, self.id);
        let plus = if crate::gui::plus::has_menu(shell, host) {
            plus.accessibility_label(t!("plus-new"))
                .tooltip(t!("plus-new"))
                .dropdown_menu(move |menu, window, cx| crate::gui::plus::menu(menu, host, here, None, window, cx))
                .into_any_element()
        } else {
            plus.accessibility_label(t!("sessions-new-terminal"))
                .tooltip_with_action(t!("sessions-new-terminal"), &ws_actions::NewTerminal, None)
                .on_click(|_, window, cx| window.dispatch_action(Box::new(ws_actions::NewTerminal), cx))
                .into_any_element()
        };
        div()
            .flex_none()
            .h_full()
            .flex()
            .items_center()
            .child(
                div()
                    .id(("tab-plus", gid.0))
                    .flex_none()
                    .debug_selector(|| "tab-plus".into())
                    .child(plus)
                    // What it offers, ticked off and on (D460) — with the
                    // menu or without, so that everything ticked off can
                    // come back.
                    .context_menu(move |menu, _, cx| crate::gui::plus::chooser(menu, host, cx)),
            )
            .children(choose)
    }
}

/// The part of a group a drop would take, tinted: rounded and kept off the
/// body's edges.
fn zone_overlay(zone: Zone, color: gpui_kit::Hsla) -> impl IntoElement {
    let inset = rems_from_px(look::CONTENT_INSET / 2.);
    let base = div().absolute().rounded(rems_from_px(look::HOVER_RADIUS)).bg(color);
    match zone {
        Zone::Center => base.top(inset).bottom(inset).left(inset).right(inset),
        Zone::Edge(Side::Left) => base.top(inset).bottom(inset).left(inset).w(relative(0.5)),
        Zone::Edge(Side::Right) => base.top(inset).bottom(inset).right(inset).w(relative(0.5)),
        Zone::Edge(Side::Up) => base.left(inset).right(inset).top(inset).h(relative(0.5)),
        Zone::Edge(Side::Down) => base.left(inset).right(inset).bottom(inset).h(relative(0.5)),
    }
}
