//! The layout as drawn: splits with draggable borders, groups with their
//! own strip of tabs and the drop zones over their bodies.

use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, Theme};
use gpui_kit::{AnyElement, Context, DragMoveEvent, MouseButton, Window, div, prelude::*, px, relative};
use molf_keymap::actions::workspace as ws_actions;
use molf_layout::{Axis, Content, GroupId, Node, Place, Side, SplitId, Zone};

use super::{Frame, Targets, WindowView, tab::Strip};
use crate::gui::look::{self, Surfaces};
use crate::gui::scale::rems_from_px;
use crate::gui::shell::{self, Dragged, Shell};
use crate::t;

/// A border between two children of a split, being dragged.
#[derive(Clone, Copy)]
struct BorderDrag {
    split: SplitId,
    boundary: usize,
}

struct Nothing;

impl Render for Nothing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// The thinnest a group gets when a border is dragged.
const MIN_GROUP: f32 = 80.0;

impl WindowView {
    // ── Drawing ─────────────────────────────────────────────────────────
    //
    // The helpers take the shell and the theme by reference: the frame reads
    // the model where it is, with no copy of the window to get out of a
    // borrow.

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
                let hover = cx.theme().foreground.opacity(look::HOVER_ALPHA);
                let count = split.children.len();
                for (i, child) in split.children.iter().enumerate() {
                    let mut cell = div().min_w_0().min_h_0().overflow_hidden().flex().child(self.node(
                        &child.node,
                        active,
                        shell,
                        targets,
                        frame,
                        cx,
                    ));
                    // Grow by share from a zero basis: the borders take their
                    // pixels first and the rest is split exactly by ratio.
                    cell.style().flex_basis = Some(relative(0.).into());
                    cell.style().flex_grow = Some(child.ratio);
                    cell.style().flex_shrink = Some(1.);
                    container = container.child(cell);
                    if i + 1 < count {
                        let boundary = i;
                        // Named within its split, whose own id scopes it.
                        // The gap between two cards is the border: nothing
                        // drawn until the pointer is over it (D287).
                        let mut border = div()
                            .id(("border", i))
                            .flex_none()
                            .rounded_full()
                            .hover(move |style| style.bg(hover))
                            // Grabbing a border is not a reason to take the
                            // keyboard from the terminal.
                            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                            .on_drag(BorderDrag { split: id, boundary }, |_, _, _, cx| cx.new(|_| Nothing));
                        border = match axis {
                            Axis::Horizontal => border.w(rems_from_px(look::GAP)).h_full().cursor_col_resize(),
                            Axis::Vertical => border.h(rems_from_px(look::GAP)).w_full().cursor_row_resize(),
                        };
                        container = container.child(border);
                    }
                }
                container.into_any_element()
            }
        }
    }

    pub(super) fn group(
        &self,
        group: &molf_layout::Group,
        active: bool,
        shell: &Shell,
        targets: &Targets,
        frame: &Frame,
        cx: &Context<Self>,
    ) -> AnyElement {
        let gid = group.id;
        let tab_count = group.tabs().len();
        let theme: &Theme = cx.theme();
        let strip_of = Strip { group: gid, selected: group.selected_index(), active, shell, targets };
        // The corners of the window carry what the window says of itself
        // (D287), the top-left one after the macOS buttons.
        let top_left = frame.top_left == Some(gid);
        let lead = if top_left { self.lead(shell, cx) } else { Vec::new() };
        let trail = if frame.top_right == Some(gid) { self.trail(shell, cx) } else { Vec::new() };
        let lights = (top_left && frame.lights)
            .then(|| self.grip(("grip-lights", gid.0), div().flex_none().w(px(look::TRAFFIC_LIGHTS_SPACE)).h_full()));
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
                        .child(div().w(px(1.)).h(rems_from_px(look::STRIP_HEIGHT / 2.)).bg(theme.border))
                        .into_any_element()
                });
                line.into_iter().chain(std::iter::once(self.tab(&strip_of, i, tab, cx)))
            }))
            // Past the last tab the strip is chrome the window moves by.
            .child(self.grip(("grip-strip", gid.0), div().flex_1().min_w(rems_from_px(8.)).h_full()));
        let strip = div()
            .id(("strip", gid.0))
            .debug_selector(move || format!("strip-{}", gid.0))
            .h(rems_from_px(look::STRIP_HEIGHT))
            .flex_none()
            .mt(rems_from_px(look::STRIP_INSET))
            .mx(rems_from_px(look::STRIP_INSET))
            .px(rems_from_px(3.))
            .flex()
            .flex_row()
            .items_center()
            .gap(rems_from_px(2.))
            .rounded(rems_from_px(look::STRIP_RADIUS))
            .bg(theme.foreground.opacity(look::STRIP_ALPHA))
            .drag_over::<Dragged>(move |style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(move |this, drag: &Dragged, window, cx| {
                this.drop_on_strip(gid, tab_count, false, drag, window, cx)
            }))
            .children(lights)
            .children(lead)
            .child(tabs)
            // `+` above the list is a new terminal, as `NewTerminal` from
            // here (S2): it goes beside the list, not into its group.
            .when(group.tabs().iter().any(|t| t.is_list()), |strip| strip.child(self.new_terminal_buttons(gid, shell)))
            .children(trail);

        let shows_list = group.selected().is_some_and(|tab| tab.is_list());
        let content = match group.selected().map(|tab| tab.content) {
            // The card is the list's surface: nothing of its own under it.
            Some(Content::SessionList) => div().size_full().child(self.list.clone()).into_any_element(),
            Some(Content::Session(session)) => shell
                .view(session)
                .cloned()
                .map(|view| view.into_any_element())
                .unwrap_or_else(|| div().into_any_element()),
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
            .p(rems_from_px(look::CONTENT_INSET))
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
            .when_some(zone, |body, zone| body.child(zone_overlay(zone, overlay)));

        // A card (D287): the list's on the sidebar's colour, a terminal's on
        // the terminal's own background, which the terminal then leaves
        // unpainted. With several groups the active one's edge is the accent.
        let surface = if shows_list { theme.sidebar } else { theme.background };
        let edge = if frame.split && active {
            theme.primary.opacity(look::ACCENT_EDGE_ALPHA)
        } else {
            Surfaces::hairline(theme)
        };
        div()
            .id(("group", gid.0))
            .size_full()
            .flex()
            .flex_col()
            .rounded(rems_from_px(look::CARD_RADIUS))
            .border_1()
            .border_color(edge)
            .bg(frame.surfaces.card(surface, theme))
            .overflow_hidden()
            .child(strip)
            .child(body)
            .into_any_element()
    }

    /// `+` and, with more than one host, the arrow beside it for the
    /// others (D211); `+` itself goes where the tab in front is.
    fn new_terminal_buttons(&self, gid: GroupId, shell: &Shell) -> impl IntoElement + use<> {
        use gpui_kit::component::button::{Button, ButtonVariants as _};
        use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
        // More than one host: an arrow beside "+" for the
        // others (D211); "+" itself goes where the tab in front is.
        let choose = (shell.hosts().len() > 1).then(|| {
            let window = self.id;
            Button::new(("new-terminal-on", gid.0))
                .icon(IconName::ChevronDown)
                .ghost()
                .small()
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
        div()
            .flex_none()
            .h_full()
            .flex()
            .items_center()
            .child(
                Button::new(("new-terminal", gid.0))
                    .icon(IconName::Plus)
                    .ghost()
                    .small()
                    .accessibility_label(t!("sessions-new-terminal"))
                    .tooltip_with_action(t!("sessions-new-terminal"), &ws_actions::NewTerminal, None)
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(ws_actions::NewTerminal), cx)),
            )
            .children(choose)
    }
}

/// The part of a group a drop would take, tinted: rounded and kept off the
/// body's edges, as a square tint would square the card's lower corners.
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
