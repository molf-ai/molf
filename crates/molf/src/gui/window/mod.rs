//! One GPUI window drawing one model window (W1): the session list beside the
//! layout, splits with draggable borders, groups with their own strip of tabs,
//! drop zones. Gestures and commands become model calls through
//! [`shell::later`]; the view keeps only what a gesture needs while it lasts,
//! never a copy of the layout.
//!
//! Here the view, its focus and its frame; `actions` the commands, `drag`
//! a tab or row being dragged, `group` the splits and groups, `tab` one tab
//! of a strip, `top_bar` what the window says of itself, `ask` `ssh`'s
//! question.
//!
//! The window is drawn as cards on a frame (D287): every group a rounded
//! card with a gap round it, over a frame the desktop may show through. On
//! macOS the system's titlebar is transparent and its buttons sit on the
//! strip of the card in the top left corner.

use std::rc::Rc;

use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
use gpui_kit::{
    App, Bounds, Context, Div, DragMoveEvent, ElementId, FocusHandle, Focusable, MouseButton, Pixels, Stateful,
    Subscription, TitlebarOptions, Window, WindowBounds, WindowOptions, div, prelude::*,
};
use molf_layout::{Axis, Content, GroupId, Node, TabId, WindowId, Zone};

use super::{
    look::{self, Surfaces},
    sessions::SessionList,
    shell::{self, Dragged, Shell, ShellEvent},
};
use crate::gui::scale::rems_from_px;
use crate::t;

mod actions;
mod ask;
mod drag;
mod group;
mod tab;
mod top_bar;

/// The other windows a tab here can be sent to (P16 in the archive), by
/// number: worked out once a frame, shared by every tab's menu.
type Targets = Rc<[(u32, WindowId)]>;

/// What a frame decides once for every group it draws (D287).
pub(super) struct Frame {
    pub surfaces: Surfaces,
    /// The group in the window's top left corner: its strip begins with the
    /// window's own items, after the macOS buttons when `lights`.
    pub top_left: Option<GroupId>,
    /// The group in the top right corner: its strip ends with the rest.
    pub top_right: Option<GroupId>,
    /// The macOS buttons are over the top-left strip: not in full screen,
    /// where the system hides them, and not under the status line, which
    /// then takes them.
    pub lights: bool,
    /// More than one group: the edge of the active one says it is.
    pub split: bool,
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
    /// The field of `ssh`'s question being asked here, by the question's
    /// id (D213).
    ask: Option<(u64, gpui_kit::Entity<gpui_kit::component::input::InputState>, Subscription)>,
    /// What the window last asked the desktop for, and at which zoom the
    /// macOS buttons were placed: a settings change is news only when one
    /// of them moved.
    backdrop: Option<(Surfaces, f32)>,
    /// The Changes panel at the right edge, while open (D300).
    changes: Option<gpui_kit::Entity<crate::gui::changes::ChangesPanel>>,
    _subscriptions: Vec<Subscription>,
}

impl WindowView {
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
            ShellEvent::FocusTerminal(_) | ShellEvent::PairingClosed { .. } => {}
        });
        let activation = cx.observe_window_activation(window, move |this, window, cx| {
            if window.is_window_active() {
                let id = this.id;
                shell::later(cx, move |shell, cx| {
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
            ask: None,
            backdrop: None,
            changes: None,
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

impl Render for WindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shell_entity = shell::shell(cx);
        let lights = cfg!(target_os = "macos") && !window.is_fullscreen();
        let (title, dragging, layout, status, other_build, surfaces) = {
            let shell = shell_entity.read(cx);
            let Some(model) = shell.model().window(self.id) else { return div().into_any_element() };
            // "flof", and with two or more windows "flof — N" (W8).
            let title = if shell.model().windows().len() > 1 {
                t!("window-title-numbered", n = model.number)
            } else {
                t!("window-title")
            };
            let targets: Targets =
                shell.model().windows().iter().filter(|w| w.id != self.id).map(|w| (w.number, w.id)).collect();
            let status = self.status(shell, lights, cx);
            let frame = Frame {
                surfaces: Surfaces::new(&shell.settings().window),
                top_left: corner(model.root(), false),
                top_right: corner(model.root(), true),
                lights: lights && status.is_none(),
                split: matches!(model.root(), Node::Split(_)),
            };
            let layout = self.node(model.root(), model.active_group(), shell, &targets, &frame, cx);
            let other_build = self.other_build(shell, cx);
            (title, shell.drag().is_some(), layout, status, other_build, frame.surfaces)
        };
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }

        let sheet = self.ask_sheet(window, cx);
        let theme = cx.theme();
        let gap = rems_from_px(look::GAP);
        let root = div()
            .id("root")
            .relative()
            .track_focus(&self.root_focus)
            .key_context(if dragging { "Workspace Dragging" } else { "Workspace" })
            .size_full()
            .flex()
            .flex_col()
            // The frame: cards stand on it with a gap round each (D287).
            .p(gap)
            .gap(gap)
            .bg(surfaces.frame(theme))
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
        // The gap above the cards moves the window, as a titlebar would.
        let top_edge = self.grip("grip-top", div().absolute().top_0().left_0().right_0().h(gap));
        let layout = div().min_w_0().h_full().flex().child(layout);
        let body = div().id("body").flex_1().min_h_0().flex().gap(gap);
        let body = match other_build {
            // The list keeps a column of its own at its edge, and the
            // question takes the place of the terminal (D223).
            Some((panel, list_right)) => {
                let list = layout.flex_none().w(rems_from_px(300.));
                if list_right { body.child(panel).child(list) } else { body.child(list).child(panel) }
            }
            None => body.child(layout.flex_1()).children(self.changes.clone()),
        };
        root.children(status).child(body).child(top_edge).children(sheet).into_any_element()
    }
}
