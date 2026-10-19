//! One GPUI window drawing one model window (W1): the session list beside the
//! layout, splits with draggable borders, groups with their own strip of tabs,
//! drop zones. Gestures and commands become model calls through
//! [`shell::later`]; the view keeps only what a gesture needs while it lasts,
//! never a copy of the layout.
//!
//! Here the view, its focus and its frame; `actions` the commands, `drag`
//! a tab or row being dragged, `group` the splits and groups, `sidebar` the
//! session list on the window's material, `tab` one tab of a strip,
//! `top_bar` what the window says of itself and the island's foot, `ask`
//! `ssh`'s question, `side` the panels at the island's right.
//!
//! The window is drawn as a sidebar and an island (D289): the session list
//! straight on the window's material, the desktop blurred through it, and
//! everything else on one rounded island floating beside it. On macOS the
//! system's titlebar is transparent and its buttons sit at the top left, on
//! the sidebar or on the island's tab bar.

use std::rc::Rc;

use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
use gpui_kit::{
    AnyElement, App, Bounds, Context, Div, DragMoveEvent, ElementId, FocusHandle, Focusable, MouseButton, Pixels,
    Stateful, Subscription, TitlebarOptions, Window, WindowBounds, WindowOptions, div, prelude::*, relative,
};
use molf_layout::{Axis, Content, GroupId, Node, TabId, WindowId, Zone};

use super::{
    look::{self, Surfaces},
    preview::{Preview, PreviewEvent, PreviewPanel},
    sessions::SessionList,
    shell::{self, Dragged, Shell, ShellEvent},
};
use crate::gui::scale::rems_from_px;

mod actions;
mod ask;
mod drag;
mod group;
pub(in crate::gui) mod side;
mod sidebar;
mod tab;
mod top_bar;

/// The other windows a tab here can be sent to (P16 in the archive), by
/// number: worked out once a frame, shared by every tab's menu.
type Targets = Rc<[(u32, WindowId)]>;

/// Whether the session list of a window laid out as `root` stands on the
/// window's material — the sidebar — rather than in the island (D289):
/// what its items' fills lie over (D425).
pub(in crate::gui) fn list_on_material(root: &Node) -> bool {
    matches!(group::Shape::of(root, true), group::Shape::Sidebar { .. })
}

/// What a frame decides once for every group it draws (D287, D289).
pub(super) struct Frame {
    pub surfaces: Surfaces,
    pub chrome: look::Chrome,
    /// The island's group in its top left corner: its tab bar begins with
    /// the macOS buttons when `lights`, and the window's own leading items
    /// when `lead`.
    pub top_left: Option<GroupId>,
    /// The island's group in its top right corner: its tab bar ends with
    /// `+` and the window's trailing items.
    pub top_right: Option<GroupId>,
    /// The macOS buttons are over the island: no sidebar at the left to hold
    /// them, not in full screen, where the system hides them, and not under
    /// the line about this machine's daemon, which then takes them.
    pub lights: bool,
    /// No sidebar carries the window's leading items.
    pub lead: bool,
    /// More than one group on the island: the keyboard's tab has a ring.
    pub split: bool,
    /// More than one host's sessions in the window: tabs name theirs.
    pub hosts: bool,
    /// The keys of the palette and of a new terminal, as the keymap has them
    /// now: said beside the search pill and the empty island's first action.
    pub palette_key: Option<gpui_kit::SharedString>,
    pub new_terminal_key: Option<gpui_kit::SharedString>,
    /// The keys of a new agent, Codex and a new worktree (D318, D445,
    /// D315): beside the empty island's actions for them.
    pub new_agent_key: Option<gpui_kit::SharedString>,
    pub new_codex_key: Option<gpui_kit::SharedString>,
    pub new_worktree_key: Option<gpui_kit::SharedString>,
}

/// The first keystroke bound to `action`, as macOS writes it (`⇧⌘P`) or as
/// the others do (`Ctrl+Shift+P`).
fn key_of(action: &dyn gpui_kit::Action, window: &Window) -> Option<gpui_kit::SharedString> {
    use gpui_kit::AsKeystroke as _;
    let binding = window.highest_precedence_binding_for_action(action)?;
    let key = binding.keystrokes().first()?;
    Some(gpui_kit::component::kbd::Kbd::format(key.as_keystroke()).into())
}
/// The group in a top corner of the tree: the first child of every split
/// down, but the last of a row for the right corner.
fn corner(node: &Node, right: bool) -> Option<GroupId> {
    match node {
        Node::Group(group) => Some(group.id),
        Node::Split(split) => {
            let child = match (split.axis, right) {
                (Axis::Horizontal, true) => split.children.last(),
                _ => split.children.first(),
            };
            corner(&child?.node, right)
        }
    }
}

/// Options of a terminal window (D287). On macOS the system's titlebar is
/// transparent with its buttons on the top-left strip, and the window moves
/// by what molf draws: AppKit, left to drag the titlebar itself, would take
/// a tab dragged in the top strip for the window, and since macOS 27 holds
/// every click there back to tell it from a double click.
pub fn options(bounds: Bounds<Pixels>, surfaces: Surfaces, zoom: f32) -> WindowOptions {
    let macos = cfg!(target_os = "macos");
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        app_id: Some("molf".to_string()),
        titlebar: Some(TitlebarOptions {
            title: None,
            appears_transparent: macos,
            traffic_light_position: macos.then(|| look::traffic_lights(zoom)),
        }),
        app_owns_titlebar_drag: macos,
        window_background: surfaces.backdrop(),
        ..Default::default()
    }
}

/// What a window of ours shows behind it, brought in line with the settings
/// (D287): the backdrop it asks the desktop for, and the widget library's
/// root, which paints the theme's background opaque under everything unless
/// told otherwise. The view paints the frame itself.
pub fn apply_backdrop(surfaces: Surfaces, window: &mut Window, cx: &mut App) {
    window.set_background_appearance(surfaces.backdrop());
    gpui_kit::base::Root::update(window, cx, |root, _, cx| {
        root.style().background = Some(gpui_kit::transparent_black().into());
        cx.notify();
    });
}

pub struct WindowView {
    pub id: WindowId,
    /// The tab the keyboard was last put into: another tab coming to the
    /// front takes the keyboard even from the list.
    focused: Option<TabId>,
    /// The group and zone a dragged tab is over (W5), shown until release.
    hover: Option<(GroupId, Zone)>,
    /// Where focus was when a drag began: `Escape` puts it back (D76).
    focus_before_drag: Option<FocusHandle>,
    root_focus: FocusHandle,
    list: gpui_kit::Entity<SessionList>,
    /// The next focus pass goes to the terminal even out of the list: the
    /// person showed a session from it, or left it with Escape.
    to_terminal: bool,
    /// Set only when it changes: the title is the desktop's, and setting it
    /// is a round trip to the compositor.
    title: String,
    /// A modal may outlive a workspace switch; its return focus can then
    /// point into a parked tree. Reconcile when it closes, too.
    dialog_open: bool,
    /// The field of `ssh`'s question being asked here, by the question's
    /// id (D213).
    ask: Option<(u64, gpui_kit::Entity<gpui_kit::component::input::InputState>, Subscription)>,
    /// What the window last asked the desktop for, and at which zoom the
    /// macOS buttons were placed: a settings change is news only when one
    /// of them moved.
    backdrop: Option<(Surfaces, f32)>,
    /// The Changes panel at the right edge, while open (D300).
    changes: Option<gpui_kit::Entity<crate::gui::changes::ChangesPanel>>,
    /// A Markdown file a terminal named, at the right edge, while open
    /// (D449); its Close is heard here.
    preview: Option<(gpui_kit::Entity<PreviewPanel>, Subscription)>,
    _subscriptions: Vec<Subscription>,
}

impl WindowView {
    /// The window's session list, for the tests to reach what only its
    /// menus do.
    #[cfg(test)]
    pub(crate) fn list(&self) -> &gpui_kit::Entity<SessionList> {
        &self.list
    }

    /// The Markdown preview, while open.
    #[cfg(test)]
    pub(crate) fn preview(&self) -> Option<&gpui_kit::Entity<PreviewPanel>> {
        self.preview.as_ref().map(|(panel, _)| panel)
    }

    /// A file asked for this window (D449): into the preview, opened for
    /// it if it is closed. A file read again never comes here: it goes to
    /// the panel that asked (`PreviewPanel::reload`).
    fn show_preview(&mut self, shown: Preview, cx: &mut Context<Self>) {
        match &self.preview {
            Some((panel, _)) => panel.update(cx, |panel, cx| panel.show(shown, cx)),
            None => {
                let panel = cx.new(|_| PreviewPanel::new(shown));
                let close = cx.subscribe(&panel, |this, _, event: &PreviewEvent, cx| match event {
                    PreviewEvent::Close => {
                        this.preview = None;
                        let id = this.id;
                        shell::later(cx, move |shell, _| shell.preview_closed(id));
                        cx.notify();
                    }
                });
                self.preview = Some((panel, close));
                cx.notify();
            }
        }
    }

    /// A panel's left edge dragged to `left` of the island's right, the
    /// island `island` wide (`side::dragged`).
    fn drag_side(&mut self, which: side::Edge, island: f32, left: f32, cx: &mut Context<Self>) {
        let preview = self.preview.as_ref().map(|(panel, _)| panel.clone());
        let wanted = [
            preview.as_ref().map(|panel| panel.read(cx).width()),
            self.changes.as_ref().map(|panel| panel.read(cx).width()),
        ];
        let [preview_width, changes_width] = side::dragged(which, wanted, island, left);
        if let (Some(panel), Some(width)) = (preview, preview_width) {
            panel.update(cx, |panel, cx| panel.set_width(width, cx));
        }
        if let (Some(panel), Some(width)) = (self.changes.clone(), changes_width) {
            panel.update(cx, |panel, cx| panel.set_width(width, cx));
        }
    }

    pub fn new(id: WindowId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let shell = shell::shell(cx);
        let observe = cx.observe_in(&shell, window, |this: &mut Self, _, window, cx| {
            this.follow_backdrop(window, cx);
            cx.notify();
        });
        // The keyboard follows the model when the layout changes — a click
        // on a strip or a border must not leave it on the root, which takes
        // focus on any click it sees — and not on news that leaves the layout
        // as it was: a session's folder changing must not pull focus out of a
        // search field.
        let events = cx.subscribe_in(&shell, window, |this, _, event: &ShellEvent, window, cx| match event {
            ShellEvent::LayoutChanged => this.refocus(window, cx),
            ShellEvent::FocusTerminal(id) if *id == this.id => {
                this.to_terminal = true;
                this.refocus(window, cx);
            }
            ShellEvent::Preview(id, shown) if *id == this.id => this.show_preview(shown.clone(), cx),
            ShellEvent::FocusTerminal(_) | ShellEvent::PairingClosed { .. } | ShellEvent::Preview(..) => {}
        });
        let activation = cx.observe_window_activation(window, move |this, window, cx| {
            if window.is_window_active() {
                // Back from the browser or the editor: the file shown may
                // have changed meanwhile (D449). Quietly — a file gone keeps
                // what is shown.
                if let Some(panel) = this.preview.as_ref().map(|(panel, _)| panel.clone()) {
                    panel.update(cx, |panel, cx| panel.reload(true, cx));
                }
                let id = this.id;
                shell::later(cx, move |shell, cx| {
                    shell.worktrees_on_return(cx);
                    if shell.model().active_window() != id {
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
        // A window that opens takes the keyboard where its model says. Its
        // backdrop is followed from here on: the library's root, which it
        // touches, exists only once this view does.
        cx.defer_in(window, |this, window, cx| {
            this.follow_backdrop(window, cx);
            this.refocus(window, cx);
        });
        Self {
            id,
            focused: None,
            hover: None,
            focus_before_drag: None,
            root_focus: cx.focus_handle(),
            list: {
                let view = cx.weak_entity();
                cx.new(|cx| SessionList::new(id, view, cx))
            },
            to_terminal: false,
            title: String::new(),
            dialog_open: false,
            ask: None,
            backdrop: None,
            changes: None,
            preview: None,
            _subscriptions: vec![observe, events, activation, bounds],
        }
    }

    /// `window.opacity`, `window.blur` and the zoom, live (D287): the
    /// backdrop, and the macOS buttons kept centred on a strip that grows
    /// with the zoom.
    fn follow_backdrop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (surfaces, zoom) = {
            let shell = shell::shell(cx);
            let settings = shell.read(cx).settings();
            (Surfaces::new(&settings.window), settings.appearance.zoom.get())
        };
        if self.backdrop == Some((surfaces, zoom)) {
            return;
        }
        self.backdrop = Some((surfaces, zoom));
        apply_backdrop(surfaces, window, cx);
        #[cfg(target_os = "macos")]
        window.set_traffic_light_position(look::traffic_lights(zoom));
    }

    /// Empty chrome the window moves by (D287) — the room of the macOS
    /// buttons, a strip past its tabs, the top edge. The press itself hands
    /// the move to the system (`performWindowDragWithEvent:` wants the
    /// mouse-down event), and the second press of a double click does what
    /// the desktop's titlebar double click does — Tauri's drag regions on
    /// macOS work the same way. Starting on the first move instead, as GPUI
    /// Kit's title bar does, would hand AppKit a drag event it is not
    /// documented to take. Elsewhere the system's titlebar is still there,
    /// and this is a plain element.
    fn grip(&self, id: impl Into<ElementId>, element: Div) -> Stateful<Div> {
        let element = element.id(id);
        if !cfg!(target_os = "macos") {
            return element;
        }
        element.on_mouse_down(MouseButton::Left, |event, window, _| {
            if event.click_count >= 2 {
                window.titlebar_double_click();
            } else {
                window.start_window_move();
            }
        })
    }

    /// The window's close button. The model decides: another window alive —
    /// this one's tabs are hidden and reconcile closes it; the last one — the
    /// window process ends with the layout kept (W9). A window already gone
    /// is no reason to quit: a second click on a closing window's button
    /// arrives after the first has closed it.
    pub fn request_close(id: WindowId, cx: &mut App) {
        shell::later(cx, move |shell, cx| {
            if let Err(molf_layout::Error::LastWindow) = shell.apply(cx, |ws| ws.close_window(id)) {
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
        shell::later(cx, move |shell, cx| shell.set_bounds(id, bounds, cx));
    }

    /// The keyboard to where the model says: the selected tab of the active
    /// group. Never while a drag holds it (the drag's end comes back here),
    /// and never out of a dialog — the palette, the switcher, a question —
    /// which gives the keyboard back to where it was when it closes.
    fn refocus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // An open question of `ssh` keeps the keyboard as a dialog does:
        // news from the daemon meanwhile must not send a passphrase being
        // typed into a shell (seen on Windows, where the list's rows
        // change while the question is up).
        if self.focus_before_drag.is_some() || window.has_active_dialog(cx) || self.ask.is_some() {
            return;
        }
        let shell = shell::shell(cx);
        let shell = shell.read(cx);
        if shell.drag().is_some() {
            return;
        }
        let Some(model) = shell.model().window(self.id) else { return };
        let target = model.active().selected().map(|t| (t.id, t.content));
        let list_open = model.list_tab().is_some();
        // Another tab came to the front — a new terminal, one shown from the
        // list: the keyboard goes to it even from the list.
        let another = target.map(|t| t.0) != self.focused;
        self.focused = target.map(|t| t.0);
        let to_terminal = std::mem::take(&mut self.to_terminal);
        let terminal = match target {
            Some((_, Content::Session(session))) => shell.view(session).map(|view| view.focus_handle(cx)),
            _ => None,
        };
        let list_focused = self.list.read(cx).has_focus(window, cx);
        match terminal {
            // The list keeps the keyboard it was given — news from the daemon
            // does not take it away — and so does whatever inside the
            // terminal has it (its search field), unless the person asked
            // for the terminal or brought another tab up.
            Some(handle) => {
                if to_terminal || another || !(list_focused || handle.contains_focused(window, cx)) {
                    window.focus(&handle, cx);
                }
            }
            // The list is the selected tab of the active group, or the
            // window is empty (W9): the list takes the keyboard, as a
            // terminal would.
            None if list_open => {
                if another || !list_focused {
                    self.list.update(cx, |list, cx| list.focus_list(window, cx));
                }
            }
            // Even "nowhere": a hidden terminal must not keep it (archive,
            // windows.md).
            None => window.focus(&self.root_focus, cx),
        }
    }

    // ── Commands ────────────────────────────────────────────────────────

    fn act(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut Shell, WindowId, &mut Context<Shell>) + 'static) {
        let id = self.id;
        shell::later(cx, move |shell, cx| f(shell, id, cx));
    }

    fn with_model(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut molf_layout::Workspace, WindowId) + 'static) {
        self.act(cx, move |shell, id, cx| shell.apply(cx, |ws| f(ws, id)));
    }
}

impl Focusable for WindowView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.root_focus.clone()
    }
}

impl WindowView {
    /// The window under its banner (D289): the sidebar and the island, or
    /// the island alone.
    #[allow(clippy::too_many_arguments, reason = "the frame's context, passed down as `node` passes it")]
    fn body(
        &self,
        shape: &group::Shape,
        model: &molf_layout::Window,
        sidebar_lights: bool,
        shell: &Shell,
        targets: &Targets,
        frame: &Frame,
        cx: &Context<Self>,
    ) -> AnyElement {
        let inset = rems_from_px(look::ISLAND_INSET);
        let active = model.active_group();
        // However narrow the window, the list keeps room for its names
        // (D333): the island gives way first.
        let sidebar_min = rems_from_px(SIDEBAR_MIN);
        // The island's cell, its gap kept on every side the sidebar is not.
        let island = |content: AnyElement, left: Option<bool>| {
            div()
                .size_full()
                .py(inset)
                .when(left != Some(true), |cell| cell.pl(inset))
                .when(left != Some(false), |cell| cell.pr(inset))
                .child(self.island(content, shell, frame, cx))
                .into_any_element()
        };
        // A cell of the window's row, its share of the width.
        let cell = |share: f32, content: AnyElement| {
            let mut cell = div().min_w_0().h_full().flex().child(content);
            cell.style().flex_basis = Some(relative(0.).into());
            cell.style().flex_grow = Some(share);
            cell.style().flex_shrink = Some(1.);
            cell
        };
        match *shape {
            group::Shape::Island => {
                let content = match model.root() {
                    Node::Group(group) if group.tabs().is_empty() => self.empty_island(shell, frame, cx),
                    root => self.node(root, active, shell, targets, frame, cx),
                };
                island(content, None)
            }
            // The list alone: the sidebar at the width it keeps, an empty
            // island beside it — never the list across the window.
            group::Shape::Sidebar { group, row: None, left } => {
                let share = model.list_share.clamp(0.05, 0.9);
                let sidebar = cell(share, self.sidebar(group, sidebar_lights, shell, frame, cx)).min_w(sidebar_min);
                let rest = cell(1. - share, island(self.empty_island(shell, frame, cx), Some(left)));
                let gap = div().flex_none().w(inset);
                let row = div().size_full().flex().flex_row();
                if left { row.child(sidebar).child(gap).child(rest) } else { row.child(rest).child(gap).child(sidebar) }
                    .into_any_element()
            }
            group::Shape::Sidebar { group, row: Some((split, at)), left } => {
                let id = split.id;
                let boundary = if left { 0 } else { at - 1 };
                let list_share = split.children[at].ratio;
                let children = shape.island_children().unwrap_or_default();
                let content = match children.as_slice() {
                    [(_, only)] => self.node(&only.node, active, shell, targets, frame, cx),
                    _ => self.island_row(split, &children, active, shell, targets, frame, cx),
                };
                // The gap between the sidebar and the island is the row's
                // border: dragged, the sidebar follows the pointer.
                let handle = div()
                    .id(("border", boundary))
                    .flex_none()
                    .w(inset)
                    .h_full()
                    .cursor_col_resize()
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .on_drag(group::BorderDrag { split: id, boundary }, |_, _, _, cx| cx.new(|_| Blank));
                let sidebar =
                    cell(list_share, self.sidebar(group, sidebar_lights, shell, frame, cx)).min_w(sidebar_min);
                let rest = cell(1. - list_share, island(content, Some(left)));
                let row = div().id(("split", id.0)).size_full().flex().flex_row().on_drag_move(cx.listener(
                    move |_, event: &DragMoveEvent<group::BorderDrag>, _, cx| {
                        let drag = *event.drag(cx);
                        if drag.split != id || drag.boundary != boundary {
                            return;
                        }
                        let extent = f32::from(event.bounds.size.width);
                        if extent <= 0.0 {
                            return;
                        }
                        let target = f32::from(event.event.position.x - event.bounds.origin.x) / extent;
                        let min = SIDEBAR_MIN / extent;
                        shell::later(cx, move |shell, cx| {
                            drop(shell.apply(cx, |ws| ws.set_boundary(id, boundary, target, min)))
                        });
                    },
                ));
                if left {
                    row.child(sidebar).child(handle).child(rest)
                } else {
                    row.child(rest).child(handle).child(sidebar)
                }
                .into_any_element()
            }
        }
    }

    /// The island (D289): one rounded surface over the material, more
    /// opaque than it, with a hairline edge and the window's one shadow;
    /// the groups in it, and its foot line.
    fn island(&self, content: AnyElement, shell: &Shell, frame: &Frame, cx: &Context<Self>) -> AnyElement {
        div()
            .id("island")
            .debug_selector(|| "island".into())
            .size_full()
            .flex()
            .flex_col()
            .rounded(rems_from_px(look::ISLAND_RADIUS))
            .border_1()
            .border_color(frame.chrome.edge)
            .bg(frame.surfaces.island(&frame.chrome))
            .shadow(look::island_shadow())
            .overflow_hidden()
            // The preview and the Changes panel, while open, at the
            // island's right (D300, D449), in a box of their own that keeps
            // to its share (`side`). The groups give them room (D436): they
            // are as wide as the island, and without a box that may shrink
            // they pushed the panels past the island's edge, out of sight.
            .child(
                div()
                    .id("island-row")
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .flex()
                    .on_drag_move(cx.listener(|this, event: &DragMoveEvent<side::Edge>, _, cx| {
                        let which = *event.drag(cx);
                        let left = f32::from(event.bounds.right() - event.event.position.x);
                        this.drag_side(which, f32::from(event.bounds.size.width), left, cx);
                    }))
                    .child(div().flex_1().min_w_0().h_full().overflow_hidden().child(content))
                    .children(side::panels(
                        self.preview.as_ref().map(|(panel, _)| panel.clone().into_any_element()),
                        self.changes.clone().map(IntoElement::into_any_element),
                    )),
            )
            .children(self.island_foot(shell, frame, cx))
            .into_any_element()
    }
}

/// The narrowest the sidebar gets, dragged or in a narrow window (D333):
/// a project's name and a session's title keep about ten characters
/// beside their marks. 160 left "n…" beside a count.
const SIDEBAR_MIN: f32 = 200.0;

/// What a dragged border shows under the cursor: nothing.
struct Blank;

impl Render for Blank {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl Render for WindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dialog_open = window.has_active_dialog(cx);
        if self.dialog_open && !dialog_open {
            cx.defer_in(window, |this, window, cx| this.refocus(window, cx));
        }
        self.dialog_open = dialog_open;
        let shell_entity = shell::shell(cx);
        let lights = cfg!(target_os = "macos") && !window.is_fullscreen();
        let palette_key = key_of(&molf_keymap::actions::workspace::CommandPalette, window);
        let new_terminal_key = key_of(&molf_keymap::actions::workspace::NewTerminal, window);
        let new_agent_key = key_of(&molf_keymap::actions::workspace::NewAgent, window);
        let new_codex_key = key_of(&molf_keymap::actions::workspace::NewCodex, window);
        let new_worktree_key = key_of(&molf_keymap::actions::workspace::NewWorktree, window);
        let (title, dragging, body, banner, surfaces) = {
            let shell = shell_entity.read(cx);
            let Some(model) = shell.model().window(self.id) else { return div().into_any_element() };
            let title = top_bar::window_title(shell, self.id);
            let targets: Targets =
                shell.model().windows().iter().filter(|w| w.id != self.id).map(|w| (w.number, w.id)).collect();
            let banner = self.status(shell, lights, cx);
            let lights = lights && banner.is_none();
            let shape = group::Shape::of(model.root(), model.list_edge() == molf_layout::ListEdge::Left);
            let (sidebar, sidebar_left) = match shape {
                group::Shape::Sidebar { group, left, .. } => (Some(group.id), left),
                group::Shape::Island => (None, false),
            };
            // The island's own tree: its corners carry the window's items.
            let (top_left, top_right) = match (&shape, shape.island_children()) {
                (_, Some(children)) => (
                    children.first().and_then(|(_, c)| corner(&c.node, false)),
                    children.last().and_then(|(_, c)| corner(&c.node, true)),
                ),
                (group::Shape::Sidebar { .. }, None) => (None, None),
                (group::Shape::Island, None) => (corner(model.root(), false), corner(model.root(), true)),
            };
            let island_groups = model.groups().filter(|g| Some(g.id) != sidebar).count();
            let mut hosts = model.tabs().filter_map(|t| t.session()).map(|k| k.host);
            let first = hosts.next();
            let frame = Frame {
                surfaces: Surfaces::new(&shell.settings().window),
                chrome: look::Chrome::of(cx.theme()),
                top_left,
                top_right,
                lights: lights && !sidebar_left,
                lead: sidebar.is_none(),
                split: island_groups > 1,
                hosts: first.is_some_and(|first| hosts.any(|host| host != first)),
                palette_key,
                new_terminal_key,
                new_agent_key,
                new_codex_key,
                new_worktree_key,
            };
            let body = self.body(&shape, model, lights && sidebar_left, shell, &targets, &frame, cx);
            (title, shell.drag().is_some(), body, banner, frame.surfaces)
        };
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }

        let sheet = self.ask_sheet(window, cx);
        let theme = cx.theme();
        let root = div()
            .id("root")
            .relative()
            .track_focus(&self.root_focus)
            .key_context(if dragging { "Workspace Dragging" } else { "Workspace" })
            .size_full()
            .flex()
            .flex_col()
            // The window's material: the sidebar stands straight on it, the
            // island floats over it (D289).
            .bg(surfaces.frame(&look::Chrome::of(theme)))
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            // The window that started a drag hears every move and the
            // release, wherever they happen (W7).
            .on_drag_move(cx.listener(|this, _: &DragMoveEvent<Dragged>, window, cx| this.begin_drag(window, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::drop_outside))
            // A release inside the window but on no target ends the gesture.
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.end_drag(window, cx);
                }),
            );
        let root = self.register_actions(root, cx);
        // The gap above the island moves the window, as a titlebar would.
        let top_edge = self.grip(
            "grip-top",
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(rems_from_px(look::ISLAND_INSET))
                .bg(gpui_kit::transparent_black()),
        );
        let body = div().id("body").flex_1().min_h_0().flex().child(body);
        root.children(banner).child(body).child(top_edge).children(sheet).into_any_element()
    }
}
