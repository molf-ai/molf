//! One GPUI window drawing one model window (W1): the session list beside the
//! layout, splits with draggable borders, groups with their own strip of tabs,
//! drop zones. Gestures and commands become model calls through
//! [`shell::later`]; the view keeps only what a gesture needs while it lasts,
//! never a copy of the layout.
//!
//! Here the view, its focus and its frame; `actions` the commands, `drag`
//! a tab or row being dragged, `group` the splits and groups, `tab` one tab
//! of a strip, `top_bar` the strip above the layout and the empty area, `ask`
//! `ssh`'s question, `viewer` a picture opened from a terminal.

use std::rc::Rc;

use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
use gpui_kit::{
    App, Context, DragMoveEvent, FocusHandle, Focusable, MouseButton, Subscription, Window, div, prelude::*,
};
use molf_layout::{Content, GroupId, TabId, WindowId, Zone};

use super::{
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
pub(super) mod top_bar;
mod viewer;

/// The other windows a tab here can be sent to (P16 in the archive), by
/// number: worked out once a frame, shared by every tab's menu.
type Targets = Rc<[(u32, WindowId)]>;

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
    /// The Activity list is open from this window's button (D342).
    activity_open: bool,
    /// The picture opened over this window (D365), while it is.
    viewer: Option<viewer::Viewer>,
    _subscriptions: Vec<Subscription>,
}

impl WindowView {
    pub fn new(id: WindowId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let shell = shell::shell(cx);
        let observe = cx.observe(&shell, |_, _, cx| cx.notify());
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
                    // Raising a window is being here (D300).
                    shell.person_here(cx);
                    if shell.model().active_window() != id {
                        let _ = shell.apply(cx, |ws| ws.set_active_window(id));
                    } else {
                        // Back to a window already active: what is on view
                        // there is being looked at again (S10).
                        shell.mark_seen_if_looked_at(cx);
                    }
                });
            } else {
                // Nothing of it is in front of the person any more: news in
                // the session it showed is a note, and a reconnect does not
                // take it for seen.
                shell::later(cx, |shell, cx| shell.mark_seen_if_looked_at(cx));
            }
        });
        let bounds = cx.observe_window_bounds(window, |this, window, cx| Self::record_bounds(this.id, window, cx));
        // The root takes the keyboard on any click it sees — one on the
        // top bar among them. Under an open picture that would leave its
        // keys dead: `Escape` on the root closes nothing.
        let root_focus = cx.focus_handle();
        let viewer_focus = cx.on_focus(&root_focus, window, |this, window, cx| {
            this.keep_viewer_focused(window, cx);
        });
        // A window nobody can see takes no screens either (T2a): minimized,
        // fully covered or on a sleeping display, as the platform reports it.
        let visibility = window.observe_window_visibility(move |_, window, cx| {
            let visible = window.is_visible();
            shell::later(cx, move |shell, cx| shell.set_window_visible(id, visible, cx));
        });
        // Where it opened counts too: without a move, bounds are never
        // reported, and the next start would put the window anywhere.
        Self::record_bounds(id, window, cx);
        window.on_window_should_close(cx, move |_, cx| {
            Self::request_close(id, cx);
            false
        });
        // A window that opens takes the keyboard where its model says.
        cx.defer_in(window, |this, window, cx| this.refocus(window, cx));
        Self {
            id,
            focused: None,
            hover: None,
            focus_before_drag: None,
            root_focus,
            list: {
                let view = cx.weak_entity();
                cx.new(|cx| SessionList::new(id, view, cx))
            },
            to_terminal: false,
            title: String::new(),
            ask: None,
            activity_open: false,
            viewer: None,
            _subscriptions: vec![observe, events, activation, bounds, visibility, viewer_focus],
        }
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
        // And so does a picture opened over the window (D365): its keys
        // are its own until it closes.
        if self.keep_viewer_focused(window, cx) {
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
        let me = cx.entity().downgrade();
        let (title, dragging, layout, top_bar, other_build) = {
            let shell = shell_entity.read(cx);
            let Some(model) = shell.model().window(self.id) else { return div().into_any_element() };
            // "molf", and with two or more windows "molf — N" (W8).
            let title = if shell.model().windows().len() > 1 {
                t!("window-title-numbered", n = model.number)
            } else {
                t!("window-title")
            };
            let targets: Targets =
                shell.model().windows().iter().filter(|w| w.id != self.id).map(|w| (w.number, w.id)).collect();
            let layout = self.node(model.root(), model.active_group(), shell, &targets, cx);
            let other_build = self.empty_area(shell, cx);
            (title, shell.drag().is_some(), layout, self.top_bar(shell, me, cx), other_build)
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
            .bg(theme.background)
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
        let layout = div().min_w_0().h_full().flex().child(layout);
        let body = div().id("body").flex_1().min_h_0().flex();
        let body = match other_build {
            // The list keeps a column of its own at its edge, and what this
            // machine's daemon has to say takes the terminal's place (DM20).
            Some((panel, list_right)) => {
                let list = layout.flex_none().w(rems_from_px(300.));
                if list_right { body.child(panel).child(list) } else { body.child(list).child(panel) }
            }
            None => body.child(layout.flex_1()),
        };
        let root = root.child(top_bar).child(body).children(sheet);
        // Beside the root, not in it: while a picture has the keyboard the
        // window's commands are out of its way.
        let viewer = self.viewer_layer(window, cx);
        div().relative().size_full().child(root).children(viewer).into_any_element()
    }
}

impl WindowView {
    /// The Activity list opened or closed: by its button, a click past it,
    /// a button of its rows, or `activity::Toggle`.
    pub fn set_activity_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.activity_open != open {
            self.activity_open = open;
            cx.notify();
        }
    }
}
