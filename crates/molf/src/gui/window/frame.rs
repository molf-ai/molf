//! The window around the layout, as the macOS design draws it (D170): the
//! list docked at an edge as a floating sidebar, a toolbar that names the
//! session in focus, one strip with the focused group's tabs, and a header
//! over each pane when there are several. The layout model is the same as
//! ever (W1): only the drawing changed.

use gpui::{
    AnyElement, Context, DragMoveEvent, FontWeight, Hsla, MouseButton, SharedString, Stateful, div, prelude::*, px,
    relative,
};
use gpui_component::{ActiveTheme as _, Icon, tooltip::Tooltip};
use molf_keymap::actions::{voice as voice_actions, workspace as ws_actions};
use molf_layout::{Axis, Child, Content, Group, Node, Split};

use super::{BorderDrag, Dragged, MIN_GROUP, Nothing, Targets, WindowView};
use crate::{
    gui::{
        chrome::{Chrome, chrome},
        shell::{self, Shell},
        status, voice,
    },
    t,
};

const TOOLBAR: f32 = 52.0;
const STRIP: f32 = 28.0;
const PANE_HEADER: f32 = 24.0;
const INSET: f32 = 8.0;
const SIDEBAR_TOP: f32 = 44.0;
/// Room the traffic lights take at the left of a toolbar that has no
/// sidebar under them.
const TRAFFIC_LIGHTS: f32 = 84.0;

/// The list docked at an edge: the root split across the window, with the
/// list alone in a group at one of its ends.
fn docked(root: &Node) -> Option<(&Split, usize)> {
    let Node::Split(split) = root else { return None };
    if split.axis != Axis::Horizontal || split.children.len() < 2 {
        return None;
    }
    let alone = |child: &Child| matches!(&child.node, Node::Group(g) if g.tabs().len() == 1 && g.tabs()[0].is_list());
    let last = split.children.len() - 1;
    if alone(&split.children[0]) {
        Some((split, 0))
    } else if alone(&split.children[last]) {
        Some((split, last))
    } else {
        None
    }
}

fn groups(node: &Node) -> usize {
    match node {
        Node::Group(_) => 1,
        Node::Split(split) => split.children.iter().map(|child| groups(&child.node)).sum(),
    }
}

/// The group whose tabs the window strip shows: the one with the keyboard,
/// unless that is the docked list — then the terminals' group it came from.
fn strip_group(w: &molf_layout::Window) -> Option<&Group> {
    let active = w.active();
    if active.tabs().iter().any(|tab| !tab.is_list()) {
        return Some(active);
    }
    w.groups().find(|group| group.tabs().iter().any(|tab| !tab.is_list()))
}

impl WindowView {
    pub(super) fn frame(
        &self,
        w: &molf_layout::Window,
        shell: &Shell,
        targets: &Targets,
        traffic_lights: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let active = w.active_group();
        match docked(w.root()) {
            Some((split, list)) => {
                let headers = groups(w.root()) > 2;
                let rest: Vec<usize> = (0..split.children.len()).filter(|i| *i != list).collect();
                let content = self.children_row(split, &rest, active, headers, shell, targets, cx);
                let left = list == 0;
                let main = self.main(w, content, traffic_lights && !left, false, shell, targets, cx);
                let mut main_cell = div().flex().min_w_0().h_full().child(main);
                main_cell.style().flex_basis = Some(relative(0.).into());
                main_cell.style().flex_grow = Some(rest.iter().map(|i| split.children[*i].ratio).sum());
                main_cell.style().flex_shrink = Some(1.);
                let Node::Group(list_group) = &split.children[list].node else {
                    unreachable!("docked checks for a group")
                };
                let mut sidebar =
                    div().flex().min_w_0().h_full().child(self.sidebar(list_group, left, traffic_lights, cx));
                sidebar.style().flex_basis = Some(relative(0.).into());
                sidebar.style().flex_grow = Some(split.children[list].ratio);
                sidebar.style().flex_shrink = Some(1.);
                let handle = self.sidebar_handle(split.id, if left { 0 } else { list - 1 });
                let row = self.resizing(div().id("frame").size_full().flex().flex_row(), split.id, Axis::Horizontal);
                if left {
                    row.child(sidebar).child(handle).child(main_cell).into_any_element()
                } else {
                    row.child(main_cell).child(handle).child(sidebar).into_any_element()
                }
            }
            None => {
                let headers = groups(w.root()) > 1;
                let content = self.node(w.root(), active, headers, shell, targets, cx);
                self.main(w, content, traffic_lights, w.list_tab().is_none(), shell, targets, cx)
            }
        }
    }

    /// A split's border dragged anywhere over `container`: the border goes
    /// where the pointer is, as a share of the container.
    pub(super) fn resizing(
        &self,
        container: Stateful<gpui::Div>,
        id: molf_layout::SplitId,
        axis: Axis,
    ) -> Stateful<gpui::Div> {
        container.on_drag_move(move |event: &DragMoveEvent<BorderDrag>, _, cx| {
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
            // The border goes where the pointer is, not by a delta from the
            // ratios drawn last frame: those are stale after the first step.
            shell::later(cx, move |shell, cx| {
                drop(shell.apply(cx, |ws| ws.set_boundary(id, drag.boundary, target, min)))
            });
        })
    }

    /// Some children of a split side by side, each by its share, with the
    /// borders between them numbered as the split numbers them.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn children_row(
        &self,
        split: &Split,
        children: &[usize],
        active: molf_layout::GroupId,
        headers: bool,
        shell: &Shell,
        targets: &Targets,
        cx: &Context<Self>,
    ) -> AnyElement {
        let c = chrome(cx);
        // Shares of the whole split, made shares of these children: flex
        // leaves space unfilled when the grow factors sum to less than one.
        let total: f32 = children.iter().map(|i| split.children[*i].ratio).sum::<f32>().max(f32::EPSILON);
        let mut row = div().size_full().flex().min_w_0().min_h_0();
        row = match split.axis {
            Axis::Horizontal => row.flex_row(),
            Axis::Vertical => row.flex_col(),
        };
        for (n, &i) in children.iter().enumerate() {
            let child = &split.children[i];
            let mut cell = div().min_w_0().min_h_0().overflow_hidden().flex().child(self.node(
                &child.node,
                active,
                headers,
                shell,
                targets,
                cx,
            ));
            // Grow by share from a zero basis: the borders take their pixels
            // first and the rest is split exactly by ratio.
            cell.style().flex_basis = Some(relative(0.).into());
            cell.style().flex_grow = Some(child.ratio / total);
            cell.style().flex_shrink = Some(1.);
            row = row.child(cell);
            if n + 1 < children.len() {
                row = row.child(border(split.id, i, split.axis, c.divider));
            }
        }
        row.into_any_element()
    }

    /// The toolbar, the strip and the panes, right of a sidebar or alone.
    #[allow(clippy::too_many_arguments)]
    fn main(
        &self,
        w: &molf_layout::Window,
        content: AnyElement,
        traffic_lights: bool,
        list_hidden: bool,
        shell: &Shell,
        targets: &Targets,
        cx: &Context<Self>,
    ) -> AnyElement {
        let c = chrome(cx);
        let strip = strip_group(w);
        let left = if docked(w.root()).is_some_and(|(_, list)| list == 0) { 0.0 } else { INSET };
        let right = if docked(w.root()).is_some_and(|(_, list)| list != 0) { 0.0 } else { INSET };
        div()
            .size_full()
            .flex()
            .flex_col()
            .min_w_0()
            .child(self.toolbar(w, traffic_lights, list_hidden, left, shell, cx))
            .children(strip.map(|group| {
                div().flex_none().pl(px(left)).pr(px(right)).child(self.window_strip(
                    group,
                    group.id == w.active_group(),
                    shell,
                    targets,
                    cx,
                ))
            }))
            .children(self.status(shell, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .pl(px(left))
                    .pr(px(right))
                    .pb(px(INSET))
                    .pt(px(INSET))
                    .flex()
                    .child(div().size_full().flex().rounded(px(10.)).overflow_hidden().bg(c.divider).child(content)),
            )
            .into_any_element()
    }

    /// Title and subtitle of the session in focus, and what the window can
    /// do to it. The toolbar is where the window is dragged by.
    fn toolbar(
        &self,
        w: &molf_layout::Window,
        traffic_lights: bool,
        list_hidden: bool,
        left: f32,
        shell: &Shell,
        cx: &Context<Self>,
    ) -> AnyElement {
        let c = chrome(cx);
        let focused = strip_group(w).and_then(|group| group.selected()).and_then(|tab| match tab.content {
            Content::Session(session) => shell.session(shell::wire_id(session)),
            Content::SessionList => None,
        });
        let home = shell.dirs().home.as_deref();
        let (title, subtitle): (SharedString, SharedString) = match focused {
            Some(info) => (info.name.clone().into(), status::line(info, home).into()),
            None => (t!("window-title").into(), SharedString::default()),
        };
        let pad = 14.0 - left.min(14.0) + if traffic_lights { TRAFFIC_LIGHTS } else { 0.0 };
        let recording = shell.dictation().is_some();
        let dictation_elsewhere = shell
            .dictation()
            .filter(|dictation| !super::shows(shell.model(), self.id, dictation.target.session))
            .map(|dictation| voice::badge(dictation, cx));
        let id = self.id;
        let reattach = shell.model().reattach_target(id).map(|_| {
            icon_button("reattach", "molf/sidebar.svg", c, cx)
                .tooltip(|window, cx| Tooltip::new(t!("window-reattach")).build(window, cx))
                .on_click(move |_, _, cx| {
                    shell::later(cx, move |shell, cx| shell.apply(cx, |ws| drop(ws.reattach(id))))
                })
        });
        let problems = shell.config_problems().len() + shell.daemon_problems().len();
        let badge = (problems > 0).then(|| self.problems_badge(shell, cx));
        let bar = div()
            .id("toolbar")
            .h(px(TOOLBAR))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(10.))
            .pl(px(pad))
            .pr(px(4. + if docked(w.root()).is_some_and(|(_, list)| list != 0) { 0.0 } else { INSET }))
            .children(list_hidden.then(|| {
                icon_button("show-sidebar", "molf/sidebar.svg", c, cx)
                    .tooltip(|window, cx| {
                        Tooltip::new(t!("cmd-workspace-toggle-sidebar"))
                            .action(&ws_actions::ToggleSidebar, None)
                            .build(window, cx)
                    })
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(ws_actions::ToggleSidebar), cx))
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(13.))
                            .line_height(px(16.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(c.text)
                            .truncate()
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .line_height(px(14.))
                            .text_color(c.secondary)
                            .truncate()
                            .child(subtitle),
                    ),
            )
            .children(badge)
            .children(reattach)
            .children(dictation_elsewhere)
            .child(
                div()
                    .h(px(32.))
                    .px(px(4.))
                    .flex()
                    .items_center()
                    .rounded(px(16.))
                    .bg(c.capsule)
                    .border_1()
                    .border_color(c.capsule_edge)
                    .child(
                        capsule_button("split-right", "molf/split-right.svg", c, cx)
                            .tooltip(|window, cx| {
                                Tooltip::new(t!("cmd-workspace-split-right"))
                                    .action(&ws_actions::SplitRight, None)
                                    .build(window, cx)
                            })
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(ws_actions::SplitRight), cx)),
                    )
                    .child(
                        capsule_button("split-down", "molf/split-down.svg", c, cx)
                            .tooltip(|window, cx| {
                                Tooltip::new(t!("cmd-workspace-split-down"))
                                    .action(&ws_actions::SplitDown, None)
                                    .build(window, cx)
                            })
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(ws_actions::SplitDown), cx)),
                    ),
            )
            .children(shell.voice_enabled().then(|| {
                round_button("dictate", "molf/mic.svg", c, cx)
                    .when(recording, |button| button.bg(c.recording).text_color(c.on_selection))
                    .tooltip(|window, cx| {
                        Tooltip::new(t!("cmd-voice-dictate")).action(&voice_actions::Dictate, None).build(window, cx)
                    })
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(voice_actions::Dictate), cx))
            }))
            .child(
                round_button("new-terminal", "molf/plus.svg", c, cx)
                    .tooltip(|window, cx| {
                        Tooltip::new(t!("cmd-workspace-new-terminal"))
                            .action(&ws_actions::NewTerminal, None)
                            .build(window, cx)
                    })
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(ws_actions::NewTerminal), cx)),
            );
        self.window_drag(bar, cx).into_any_element()
    }

    /// Pressed and moved, the window follows; pressed twice, it zooms, as
    /// a title bar does. AppKit leaves the dragging to the app here
    /// (`app_owns_titlebar_drag`), so a click is never delayed.
    pub(super) fn window_drag(&self, area: Stateful<gpui::Div>, cx: &Context<Self>) -> Stateful<gpui::Div> {
        area.on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, _| this.should_move = true))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.should_move = false))
            .on_mouse_down_out(cx.listener(|this, _, _, _| this.should_move = false))
            .on_mouse_move(cx.listener(|this, _, window, _| {
                if std::mem::take(&mut this.should_move) {
                    window.start_window_move();
                }
            }))
            .on_click(|event, window, _| {
                if event.click_count() == 2 {
                    window.titlebar_double_click();
                }
            })
    }

    /// The list docked at an edge, floating over the window's background
    /// with the traffic lights on top of it, as in macOS 26. Its top bar is
    /// the list's tab: dragged, the list goes where a tab would (D84); the
    /// window itself moves by the toolbar.
    fn sidebar(&self, group: &Group, left: bool, traffic_lights: bool, cx: &Context<Self>) -> AnyElement {
        let c = chrome(cx);
        let gid = group.id;
        let tab = group.tabs()[0].id;
        let shows_list = true;
        let ghost: SharedString = t!("sessions-title").into();
        let top = div()
            .id(("sidebar-top", tab.0))
            .debug_selector(move || format!("tab-{}", tab.0))
            .h(px(SIDEBAR_TOP))
            .flex_none()
            .flex()
            .items_center()
            .px(px(6.))
            .when(left && traffic_lights, |top| top.pl(px(TRAFFIC_LIGHTS)))
            .child(div().flex_1())
            .child(
                icon_button("hide-sidebar", "molf/sidebar.svg", c, cx)
                    .tooltip(|window, cx| {
                        Tooltip::new(t!("cmd-workspace-toggle-sidebar"))
                            .action(&ws_actions::ToggleSidebar, None)
                            .build(window, cx)
                    })
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(ws_actions::ToggleSidebar), cx)),
            )
            .on_drag(Dragged::Tab(tab), move |drag, _, _, cx| {
                let drag = *drag;
                shell::shell(cx).update(cx, |shell, _| shell.begin_drag(drag));
                let ghost = ghost.clone();
                cx.new(|_| super::DragGhost(ghost))
            });
        let zone = self.hover.filter(|(g, _)| *g == gid).map(|(_, z)| z);
        let overlay = cx.theme().drop_target;
        let body = div()
            .id(("body", gid.0))
            .debug_selector(move || format!("body-{}", gid.0))
            .relative()
            .flex_1()
            .min_h_0()
            .child(self.list.clone())
            .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<Dragged>, _, cx| {
                this.hover_group(gid, shows_list, event, cx)
            }))
            .on_drop(cx.listener(move |this, drag: &Dragged, window, cx| {
                this.drop_on_group(gid, shows_list, drag, window, cx)
            }))
            .when_some(zone, |body, zone| body.child(super::zone_overlay(zone, overlay)));
        div()
            .size_full()
            .py(px(INSET))
            .when(left, |d| d.pl(px(INSET)))
            .when(!left, |d| d.pr(px(INSET)))
            .child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .px(px(INSET))
                    .rounded(px(14.))
                    .bg(c.sidebar)
                    .border_1()
                    .border_color(c.sidebar_edge)
                    .child(top)
                    .child(body),
            )
            .into_any_element()
    }

    /// The gap between the sidebar and the rest, which is also its border.
    fn sidebar_handle(&self, split: molf_layout::SplitId, boundary: usize) -> AnyElement {
        div()
            .id(("sidebar-handle", boundary))
            .flex_none()
            .w(px(INSET))
            .h_full()
            .cursor_col_resize()
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_drag(BorderDrag { split, boundary }, |_, _, _, cx| cx.new(|_| Nothing))
            .into_any_element()
    }

    /// The focused group's tabs across the window, the way Terminal and
    /// Finder show theirs.
    fn window_strip(
        &self,
        group: &Group,
        active: bool,
        shell: &Shell,
        targets: &Targets,
        cx: &Context<Self>,
    ) -> AnyElement {
        let c = chrome(cx);
        let gid = group.id;
        let count = group.tabs().len();
        let pinned = |tab: &molf_layout::Tab| {
            tab.session().and_then(|s| shell.session(shell::wire_id(s))).is_some_and(|s| s.pinned)
        };
        div()
            .id(("strip", gid.0))
            .debug_selector(move || format!("strip-{}", gid.0))
            .h(px(STRIP))
            .flex()
            .flex_row()
            .rounded(px(8.))
            .overflow_hidden()
            .bg(c.strip)
            .drag_over::<Dragged>(move |style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(move |this, drag: &Dragged, window, cx| {
                this.drop_on_strip(gid, count, false, drag, window, cx)
            }))
            .children(group.tabs().iter().enumerate().flat_map(|(i, tab)| {
                // A line where the pinned sessions' tabs end and the others
                // begin (D115); dropped on the line, a tab is pinned and last
                // among them (D123).
                let boundary = i > 0 && !pinned(tab) && tab.session().is_some() && pinned(&group.tabs()[i - 1]);
                let line = boundary.then(|| {
                    div()
                        .id(("line", gid.0))
                        .debug_selector(move || format!("line-{}", gid.0))
                        .flex_none()
                        .w(px(5.))
                        .mx(px(-2.))
                        .h_full()
                        .flex()
                        .justify_center()
                        .child(div().w(px(1.)).h_full().bg(c.tab_selected))
                        .drag_over::<Dragged>(|style, _, _, cx| style.bg(cx.theme().drop_target))
                        .on_drop(cx.listener(move |this, drag: &Dragged, window, cx| {
                            cx.stop_propagation();
                            this.drop_on_strip(gid, i, true, drag, window, cx)
                        }))
                        .into_any_element()
                });
                let divided = i > 0 && !boundary;
                line.into_iter().chain(std::iter::once(self.tab(
                    gid,
                    i,
                    divided,
                    tab,
                    group.selected_index() == i,
                    active,
                    shell,
                    targets,
                    cx,
                )))
            }))
            .into_any_element()
    }

    /// The pane's own name above it when the window shows several: the
    /// session it shows and what it is doing; the one with the keyboard is
    /// the brighter.
    pub(super) fn pane_header(&self, group: &Group, focused: bool, shell: &Shell, cx: &Context<Self>) -> AnyElement {
        let c = chrome(cx);
        let gid = group.id;
        let home = shell.dirs().home.as_deref();
        let tab = group.selected();
        let session = tab.and_then(|tab| tab.session()).and_then(|s| shell.session(shell::wire_id(s)));
        let (name, detail, dot): (SharedString, SharedString, bool) = match (tab.map(|t| t.content), session) {
            (Some(Content::SessionList), _) => (t!("sessions-title").into(), SharedString::default(), false),
            (_, Some(info)) => (info.name.clone().into(), status::line(info, home).into(), status::needs_you(info)),
            _ => (SharedString::default(), SharedString::default(), false),
        };
        let ghost = name.clone();
        div()
            .id(("pane-header", gid.0))
            .debug_selector(move || format!("pane-header-{}", gid.0))
            .h(px(PANE_HEADER))
            .flex_none()
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(7.))
            .bg(if focused { c.pane_header_focused } else { c.pane_header })
            .text_size(px(11.))
            .text_color(if focused { c.text } else { c.secondary })
            .children(dot.then(|| div().size(px(7.)).flex_none().rounded_full().bg(c.dot)))
            .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(name))
            .child(div().min_w_0().truncate().text_color(c.secondary).child(detail))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| this.with_model(cx, move |ws, _| drop(ws.focus_group(gid)))),
            )
            .when_some(tab.map(|tab| tab.id), |header, tab_id| {
                header.on_drag(Dragged::Tab(tab_id), move |drag, _, _, cx| {
                    let drag = *drag;
                    shell::shell(cx).update(cx, |shell, _| shell.begin_drag(drag));
                    let ghost = ghost.clone();
                    cx.new(|_| super::DragGhost(ghost))
                })
            })
            .into_any_element()
    }
}

/// A border between two panes: a line of one pixel, grabbed by a few more.
fn border(split: molf_layout::SplitId, boundary: usize, axis: Axis, color: Hsla) -> AnyElement {
    let grip = div()
        .id(("border", boundary))
        .absolute()
        // Grabbing a border is not a reason to take the keyboard from the
        // terminal.
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_drag(BorderDrag { split, boundary }, |_, _, _, cx| cx.new(|_| Nothing));
    let grip = match axis {
        Axis::Horizontal => grip.top_0().bottom_0().left(px(-3.)).w(px(7.)).cursor_col_resize(),
        Axis::Vertical => grip.left_0().right_0().top(px(-3.)).h(px(7.)).cursor_row_resize(),
    };
    let line = div().flex_none().relative().bg(color).child(grip);
    match axis {
        Axis::Horizontal => line.w(px(1.)).h_full(),
        Axis::Vertical => line.h(px(1.)).w_full(),
    }
    .into_any_element()
}

fn icon(path: &'static str, size: f32, color: Hsla) -> Icon {
    Icon::empty().path(path).size(px(size)).text_color(color)
}

/// A bare icon, as the sidebar's toggle.
fn icon_button(id: &'static str, path: &'static str, c: &Chrome, _: &Context<WindowView>) -> Stateful<gpui::Div> {
    let hover = c.hover;
    div()
        .id(id)
        .size(px(28.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .hover(move |s| s.bg(hover))
        .child(icon(path, 17., c.secondary))
}

/// One of the buttons inside a capsule.
fn capsule_button(id: &'static str, path: &'static str, c: &Chrome, _: &Context<WindowView>) -> Stateful<gpui::Div> {
    let hover = c.hover;
    div()
        .id(id)
        .w(px(32.))
        .h(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(14.))
        .hover(move |s| s.bg(hover))
        .child(icon(path, 17., c.text))
}

/// A capsule with one button: the microphone, the new terminal.
fn round_button(id: &'static str, path: &'static str, c: &Chrome, _: &Context<WindowView>) -> Stateful<gpui::Div> {
    let hover = c.control;
    div()
        .id(id)
        .w(px(36.))
        .h(px(32.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(16.))
        .bg(c.capsule)
        .border_1()
        .border_color(c.capsule_edge)
        .text_color(c.text)
        .hover(move |s| s.bg(hover))
        .child(Icon::empty().path(path).size(px(17.)))
}
