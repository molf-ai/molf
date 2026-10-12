//! The layout as drawn: splits with draggable borders, groups with their
//! own strip of tabs and the drop zones over their bodies.

use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, Theme};
use gpui_kit::{AnyElement, Context, DragMoveEvent, MouseButton, Window, div, prelude::*, px, relative};
use molf_keymap::actions::workspace as ws_actions;
use molf_layout::{Axis, Content, GroupId, Node, Place, Side, SplitId, Zone};

use super::{Targets, WindowView, tab::Strip};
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
const BORDER: f32 = 4.0;
const STRIP: f32 = 30.0;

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
        cx: &Context<Self>,
    ) -> AnyElement {
        match node {
            Node::Group(group) => self.group(group, group.id == active, shell, targets, cx),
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
                let border_color = cx.theme().border;
                let count = split.children.len();
                for (i, child) in split.children.iter().enumerate() {
                    let mut cell = div().min_w_0().min_h_0().overflow_hidden().flex().child(self.node(
                        &child.node,
                        active,
                        shell,
                        targets,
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
                        let mut border = div()
                            .id(("border", i))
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

    pub(super) fn group(
        &self,
        group: &molf_layout::Group,
        active: bool,
        shell: &Shell,
        targets: &Targets,
        cx: &Context<Self>,
    ) -> AnyElement {
        let gid = group.id;
        let tab_count = group.tabs().len();
        let theme: &Theme = cx.theme();
        let strip_of = Strip { group: gid, selected: group.selected_index(), active, shell, targets };
        let strip = div()
            .id(("strip", gid.0))
            .debug_selector(move || format!("strip-{}", gid.0))
            .h(rems_from_px(STRIP))
            .flex_none()
            .flex()
            .flex_row()
            .overflow_x_hidden()
            .bg(theme.tab_bar)
            .border_b_1()
            .border_color(theme.border)
            .drag_over::<Dragged>(move |style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(move |this, drag: &Dragged, window, cx| {
                this.drop_on_strip(gid, tab_count, false, drag, window, cx)
            }))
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
                        .drag_over::<Dragged>(|style, _, _, cx| style.bg(cx.theme().drop_target))
                        .on_drop(cx.listener(move |this, drag: &Dragged, window, cx| {
                            cx.stop_propagation();
                            this.drop_on_strip(gid, i, true, drag, window, cx)
                        }))
                        .child(div().w(px(1.)).h(rems_from_px(STRIP / 2.)).bg(theme.border))
                        .into_any_element()
                });
                line.into_iter().chain(std::iter::once(self.tab(&strip_of, i, tab, cx)))
            }))
            // `+` above the list is a new terminal, as `NewTerminal` from
            // here (S2): it goes beside the list, not into its group.
            .when(group.tabs().iter().any(|t| t.is_list()), |strip| {
                use gpui_kit::component::button::{Button, ButtonVariants as _};
                use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
                // More than one computer: an arrow beside "+" for the
                // others (D211); "+" itself goes where the tab in front is.
                let choose = (shell.computers().len() > 1).then(|| {
                    let window = self.id;
                    Button::new(("new-terminal-on", gid.0))
                        .icon(IconName::ChevronDown)
                        .ghost()
                        .xsmall()
                        .accessibility_label(t!("new-terminal-choose"))
                        .dropdown_menu(move |menu, _, cx| {
                            let (front, computers) = {
                                let shell = shell::shell(cx);
                                let shell = shell.read(cx);
                                let front = shell.computer_for(window);
                                let computers: Vec<(crate::gui::table::Computer, String)> = shell
                                    .computers()
                                    .into_iter()
                                    .filter(|c| shell.connected_to(*c))
                                    .map(|c| (c, shell.computer_name(c)))
                                    .collect();
                                (front, computers)
                            };
                            let mut menu = menu.label(t!("new-terminal-on"));
                            for (computer, name) in computers {
                                menu = menu.item(PopupMenuItem::new(name).checked(computer == front).on_click(
                                    move |_, _, cx| {
                                        shell::later(cx, move |shell, cx| {
                                            let (computer, cwd) = shell.new_terminal_at(window, Some(computer));
                                            shell.spawn_at(computer, cwd, Place::Window(window), cx);
                                        })
                                    },
                                ));
                            }
                            menu.separator().item(
                                PopupMenuItem::new(t!("cmd-workspace-connect-computer"))
                                    .action(Box::new(ws_actions::ConnectComputer)),
                            )
                        })
                });
                strip.child(div().flex_1()).child(
                    div()
                        .h_full()
                        .flex()
                        .items_center()
                        .px_1()
                        .child(
                            Button::new(("new-terminal", gid.0))
                                .icon(IconName::Plus)
                                .ghost()
                                .xsmall()
                                .accessibility_label(t!("sessions-new-terminal"))
                                .tooltip_with_action(t!("sessions-new-terminal"), &ws_actions::NewTerminal, None)
                                .on_click(|_, window, cx| {
                                    window.dispatch_action(Box::new(ws_actions::NewTerminal), cx)
                                }),
                        )
                        .children(choose),
                )
            });

        let content = match group.selected().map(|tab| tab.content) {
            Some(Content::SessionList) => {
                div().size_full().bg(theme.sidebar).child(self.list.clone()).into_any_element()
            }
            Some(Content::Session(session)) => shell
                .view(session)
                .cloned()
                .map(|view| view.into_any_element())
                .unwrap_or_else(|| div().into_any_element()),
            None => div().into_any_element(),
        };
        let zone = self.hover.filter(|(g, _)| *g == gid).map(|(_, z)| z);
        let overlay = theme.drop_target;
        let shows_list = group.selected().is_some_and(|tab| tab.is_list());
        let body = div()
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
}

/// The part of a group a drop would take, tinted.
fn zone_overlay(zone: Zone, color: gpui_kit::Hsla) -> impl IntoElement {
    let base = div().absolute().bg(color);
    match zone {
        Zone::Center => base.inset_0(),
        Zone::Edge(Side::Left) => base.top_0().bottom_0().left_0().w(relative(0.5)),
        Zone::Edge(Side::Right) => base.top_0().bottom_0().right_0().w(relative(0.5)),
        Zone::Edge(Side::Up) => base.left_0().right_0().top_0().h(relative(0.5)),
        Zone::Edge(Side::Down) => base.left_0().right_0().bottom_0().h(relative(0.5)),
    }
}
