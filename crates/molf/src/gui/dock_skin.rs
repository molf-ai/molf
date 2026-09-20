//! molf's own tab strip over the library's dock (W19, D32).
//!
//! The dock keeps the split tree, the three docks, resizing and the drop
//! zones; this draws the strip of tabs of a group. The library's strip keeps
//! its close button in the group's header, where it slides away under narrow
//! tabs, and knows nothing of a project's colour or an agent's state. Here
//! every tab has its own close button (which closes the tab, never the
//! session — D23), a project dot, an agent dot, and the name from the ladder.
//!
//! Frames and drop indicators use the library skin. Markdown preview paints
//! without the content cache to preserve native text selection (I14).

use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};

use gpui::{
    AnyElement, App, Axis, Bounds, Context, Div, Entity, Global, Hsla, Pixels, Render, SharedString, Stateful, Window,
    canvas, div, prelude::*, px,
};
use gpui_component::{
    ActiveTheme as _, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    dock::{
        DockArea, DockAreaRenderer, DockContext, DockSkin, DragPanel, DropIndicator, NodeId, PanelId, PanelState,
        TabGroupContext, TabGroupRenderer, TilesRenderer,
    },
    h_flex,
};
use molf_keymap::registry::actions::workspace::{NewTerminal, SplitDown, SplitRight};

use crate::{gui::control::control, t};

pub const TAB_BAR_HEIGHT: Pixels = px(30.);

/// What the state dot of a tab says (P21). The colour alone is never the
/// signal: waiting is also a ring, done is also filled (UX2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentDot {
    Present,
    Working,
    Waiting,
    Done,
    Unknown,
}

#[derive(Clone)]
pub struct TabInfo {
    pub label: SharedString,
    pub tooltip: Option<SharedString>,
    /// The project's colour; a free session and a viewer outside a project
    /// have none (P3).
    pub color: Option<Hsla>,
    /// Shown only where there is an agent (W20).
    pub agent: Option<AgentDot>,
    pub bell: bool,
    /// Missing, exited, disconnected: the label is dimmed.
    pub dimmed: bool,
}

type Describe = Rc<dyn Fn(&App) -> Option<TabInfo>>;

/// How the strip finds out what to draw for a panel. The dock hands a renderer
/// an opaque panel; what it shows is ours to know, by id.
#[derive(Default)]
pub struct TabRegistry {
    tabs: HashMap<u64, Describe>,
}

impl Global for TabRegistry {}

impl TabRegistry {
    pub fn register(cx: &mut App, panel: PanelId, describe: impl Fn(&App) -> Option<TabInfo> + 'static) {
        cx.default_global::<TabRegistry>().tabs.insert(panel.as_u64(), Rc::new(describe));
    }

    pub fn forget(cx: &mut App, panel: PanelId) {
        cx.default_global::<TabRegistry>().tabs.remove(&panel.as_u64());
    }

    fn describe(cx: &App, panel: PanelId) -> Option<TabInfo> {
        let describe = cx.try_global::<TabRegistry>()?.tabs.get(&panel.as_u64())?.clone();
        describe(cx)
    }
}

/// Where each tab group sits in the window, recorded while painting. The dock
/// offers no "groups with their bounds", and focusing a pane by geometry (W24)
/// needs exactly that.
pub type GroupBounds = Rc<RefCell<HashMap<NodeId, Bounds<Pixels>>>>;

pub struct MolfSkin {
    library: Rc<DockSkin>,
    tabs: Rc<MolfTabs>,
}

impl MolfSkin {
    /// Builds a dock area wearing this skin.
    pub fn dock_area(id: impl Into<SharedString>, window: &mut Window, cx: &mut App) -> (Entity<DockArea>, GroupBounds) {
        let bounds: GroupBounds = Default::default();
        let recorded = bounds.clone();
        let area = cx.new(|cx: &mut Context<DockArea>| {
            let library = DockSkin::new(cx);
            let tabs = Rc::new(MolfTabs { library: library.tab_group_renderer(), bounds: recorded, dock: cx.weak_entity() });
            DockArea::new(id, Some(1), window, cx).with_renderer(Rc::new(MolfSkin { library, tabs }))
        });
        (area, bounds)
    }
}

impl DockAreaRenderer for MolfSkin {
    fn frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.library.frame(window, cx)
    }

    fn split_frame(&self, node: NodeId, axis: Axis, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.library.split_frame(node, axis, window, cx)
    }

    fn center_frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.library.center_frame(window, cx)
    }

    fn render_dock(&self, dock: &DockContext, content: AnyElement, window: &mut Window, cx: &mut App) -> AnyElement {
        self.library.render_dock(dock, content, window, cx)
    }

    fn build_placeholder(&self, state: &PanelState, window: &mut Window, cx: &mut App) -> Option<Arc<dyn gpui_component::dock::BasePanelView>> {
        self.library.build_placeholder(state, window, cx)
    }

    fn tab_group_renderer(&self) -> Rc<dyn TabGroupRenderer> {
        self.tabs.clone()
    }

    fn tiles_renderer(&self) -> Rc<dyn TilesRenderer> {
        self.library.tiles_renderer()
    }
}

struct MolfTabs {
    dock: gpui::WeakEntity<DockArea>,
    library: Rc<dyn TabGroupRenderer>,
    bounds: GroupBounds,
}

struct DragPreview {
    label: SharedString,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(cx.theme().radius)
            .bg(cx.theme().popover)
            .border_1()
            .border_color(cx.theme().border)
            .text_sm()
            .text_color(cx.theme().popover_foreground)
            .child(self.label.clone())
    }
}

impl TabGroupRenderer for MolfTabs {
    fn frame(&self, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        let (bounds, node) = (self.bounds.clone(), group.node());
        self.library.frame(group, window, cx).child(
            // Draws nothing; it is here to learn where the group ended up.
            canvas(move |area, _, _| drop(bounds.borrow_mut().insert(node, area)), |_, _, _, _| {})
                .absolute()
                .size_full(),
        )
    }

    fn content_frame(&self, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.library.content_frame(group, window, cx)
    }

    fn render_active_panel(&self, panel: gpui::AnyView, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> AnyElement {
        let live_paint = panel.clone().downcast::<super::tabs::TabPanel>().ok().is_some_and(|panel| panel.read(cx).requires_live_paint(cx));
        if !live_paint { return self.library.render_active_panel(panel, group, window, cx); }
        // In the live dock integration, cached replay clears preview selection
        // between frames. The standalone widget does not reproduce it (I14).
        if group.is_collapsed() { return gpui::Empty.into_any_element(); }
        div().id("tab-content").overflow_y_scroll().overflow_x_hidden().flex_1().child(div().absolute().size_full().child(panel)).into_any_element()
    }

    fn render_drop_indicator(&self, indicator: DropIndicator, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        self.library.render_drop_indicator(indicator, window, cx)
    }

    fn render_empty(&self, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        self.library.render_empty(group, window, cx)
    }

    fn render_tab_bar(&self, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> AnyElement {
        let described: Vec<(usize, PanelId, Option<TabInfo>, &'static str)> = group
            .panels()
            .iter()
            .enumerate()
            .filter(|(_, panel)| panel.visible(cx))
            .map(|(ix, panel)| {
                let id = panel.panel_id(cx);
                (ix, id, TabRegistry::describe(cx, id), panel.panel_name(cx))
            })
            .collect();
        // A group made only of panels we do not describe is a dock's own —
        // Projects, Files, Source Control — and keeps the library's strip.
        if described.iter().all(|(_, _, info, _)| info.is_none()) {
            // A side dock may become empty: its panel can move to another dock.
            // The library's single-panel title has neither a merge target nor
            // a drag source when it is the last panel on that side.
            let strip = self.library.render_tab_bar(group, window, cx);
            return div()
                .id("tool-panel-strip")
                .child(strip)
                .when(!group.is_locked() && described.len() == 1, |strip| {
                    let (ix, _, _, name) = &described[0];
                    let label = SharedString::from(match *name {
                        "Git" => t!("panel-git"),
                        "Projects" => t!("panel-projects"),
                        _ => t!("panel-files"),
                    });
                    strip.when_some(group.drag_panel(*ix, cx), |strip, drag| {
                        strip.on_drag(drag, move |_, _, _, cx| {
                            cx.new(|_| DragPreview { label: label.clone() })
                        })
                    })
                })
                .when(group.is_droppable(), |strip| {
                    let group = group.clone();
                    let dock = self.dock.clone();
                    strip.on_drop(move |drag: &DragPanel, window, cx| {
                        drop_and_focus(&group, &dock, drag, None, window, cx);
                    })
                })
                .into_any_element();
        }

        let theme = cx.theme();
        let (bar, border, muted, active_bg, active_fg, hover, warning, success) = (
            theme.tab_bar,
            theme.border,
            theme.muted_foreground,
            theme.tab_active,
            theme.tab_active_foreground,
            theme.list_hover,
            theme.warning,
            theme.success,
        );

        let tabs = described.into_iter().map(|(ix, panel, info, name)| {
            let selected = ix == group.active_ix();
            let info = info.unwrap_or(TabInfo {
                label: SharedString::from(name),
                tooltip: None,
                color: None,
                agent: None,
                bell: false,
                dimmed: false,
            });
            let label = info.label.clone();
            let dot = info.agent.map(|agent| {
                let color = info.color.unwrap_or(muted);
                let shape = div().w(px(7.)).h(px(7.)).rounded_full().flex_none();
                match agent {
                    AgentDot::Waiting => shape.border_2().border_color(warning),
                    AgentDot::Done => shape.bg(success),
                    AgentDot::Working => shape.bg(color),
                    AgentDot::Present => shape.border_1().border_color(color),
                    AgentDot::Unknown => shape.border_1().border_color(muted),
                }
            });
            control(gpui::Role::Tab, label.clone())
                .id(("molf-tab", panel.as_u64() as usize))
                .group("tab")
                .h_full()
                .px(px(10.))
                .gap(px(6.))
                .flex()
                .flex_none()
                .items_center()
                .text_sm()
                .border_r_1()
                .border_color(border)
                .cursor_pointer()
                .aria_selected(selected)
                .map(|tab| match selected {
                    true => tab.bg(active_bg).text_color(active_fg),
                    false => tab.text_color(muted).hover(|s| s.bg(hover)),
                })
                .when_some(info.color, |tab, color| {
                    tab.child(div().w(px(7.)).h(px(7.)).rounded(px(2.)).bg(color).flex_none())
                })
                .child(
                    div()
                        .max_w(px(220.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .when(info.dimmed, |l| l.opacity(0.6))
                        .child(label.clone()),
                )
                .children(dot)
                .when(info.bell, |tab| tab.child(div().w(px(5.)).h(px(5.)).rounded_full().bg(warning).flex_none()))
                .child(
                    Button::new(("close-tab", panel.as_u64() as usize))
                        .icon(IconName::Close)
                        .ghost()
                        .xsmall()
                        .tooltip(t!("tab-close"))
                        // Always there for the active tab, on hover for the
                        // others: a strip of crosses is noise, a cross that
                        // appears where the pointer is is not.
                        .when(!selected, |b| b.invisible().group_hover("tab", |s| s.visible()))
                        .on_click({
                            let group = group.clone();
                            move |_, window, cx| {
                                // Not a tab click: the tab would select itself first.
                                cx.stop_propagation();
                                group.close(panel, window, cx);
                            }
                        }),
                )
                .on_click({
                    let group = group.clone();
                    move |_, window, cx| group.select_tab(ix, window, cx)
                })
                .when_some(group.drag_panel(ix, cx), |tab, drag| {
                    let label = label.clone();
                    tab.on_drag(drag, move |_, _, _, cx| cx.new(|_| DragPreview { label: label.clone() }))
                })
                // Dropping a tab on a tab puts it before that tab (W5).
                .when(group.is_droppable(), |tab| {
                    let group = group.clone();
                    let dock = self.dock.clone();
                    tab.drag_over::<DragPanel>(move |style, _, _, _| style.bg(hover)).on_drop(move |drag: &DragPanel, window, cx| {
                        drop_and_focus(&group, &dock, drag, Some(ix), window, cx);
                    })
                })
        });

        let strip = h_flex().id("molf-tab-strip").flex_1().min_w_0().h_full().overflow_x_scroll().children(tabs);
        let strip = if group.is_droppable() {
            let group = group.clone();
            // Dropped past the last tab: appended.
            let dock = self.dock.clone();
            strip.on_drop(move |drag: &DragPanel, window, cx| drop_and_focus(&group, &dock, drag, None, window, cx))
        } else {
            strip
        };

        h_flex()
            .h(TAB_BAR_HEIGHT)
            .w_full()
            .flex_none()
            .bg(bar)
            .border_b_1()
            .border_color(border)
            .child(strip)
            .child(
                h_flex()
                    .flex_none()
                    .px(px(4.))
                    .gap(px(2.))
                    .child(
                        Button::new("new-terminal")
                            .icon(IconName::Plus)
                            .ghost()
                            .xsmall()
                            .tooltip_with_action(t!("cmd-workspace-new-terminal"), &NewTerminal, None)
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(NewTerminal), cx)),
                    )
                    .child(
                        Button::new("split-right")
                            .icon(IconName::PanelRight)
                            .ghost()
                            .xsmall()
                            .tooltip_with_action(t!("cmd-workspace-split-right"), &SplitRight, None)
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(SplitRight), cx)),
                    )
                    .child(
                        Button::new("split-down")
                            .icon(IconName::PanelBottom)
                            .ghost()
                            .xsmall()
                            .tooltip_with_action(t!("cmd-workspace-split-down"), &SplitDown, None)
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(SplitDown), cx)),
                    ),
            )
            .into_any_element()
    }
}

/// Selecting a dropped tab does not itself move keyboard focus. The root's
/// mouse-up handler may not run when the drop target consumes the event.
fn drop_and_focus(group: &TabGroupContext, dock: &gpui::WeakEntity<DockArea>, drag: &DragPanel, ix: Option<usize>, window: &mut Window, cx: &mut App) {
    group.drop_panel(drag.clone(), ix, true, window, cx);
    let (dock, id) = (dock.clone(), drag.panel());
    window.defer(cx, move |window, cx| {
        if let Some(dock) = dock.upgrade() {
            if let Some(panel) = dock.read(cx).panel(id) {
                window.focus(&panel.focus_handle(cx), cx);
            }
        }
    });
}
