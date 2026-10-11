//! One GPUI window drawing one model window (W1): the session list beside the
//! layout, splits with draggable borders, groups with their own strip of tabs,
//! drop zones. Gestures and commands become model calls through
//! [`shell::later`]; the view keeps only what a gesture needs while it lasts,
//! never a copy of the layout.

use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, Theme, WindowExt as _, h_flex, menu::ContextMenuExt as _,
};
use gpui_kit::{
    AnyElement, App, Context, DragMoveEvent, FocusHandle, Focusable, MouseButton, MouseUpEvent, Pixels, Point, Role,
    SharedString, Subscription, Window, div, prelude::*, px, relative,
};
use molf_keymap::actions::{
    appearance, daemon as daemon_actions, keymap as keymap_actions, sessions as sessions_actions,
    settings as settings_actions, workspace as ws_actions,
};
use molf_layout::{Axis, Content, GroupId, Node, Place, Side, SplitId, TabId, WindowId, Zone, drop_zone};
use molf_settings::gui::{Mode, Side as SidebarSide};

use super::{
    computer::line::LinkState,
    control::control_with_id,
    sessions::SessionList,
    shell::{self, Dragged, Shell, ShellEvent},
    table::HERE,
    voice,
};
use crate::gui::scale::{rems_from_px, scaled_px};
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
            .rounded(rems_from_px(4.))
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
        // A window that opens takes the keyboard where its model says.
        cx.defer_in(window, |this, window, cx| this.refocus(window, cx));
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
            _subscriptions: vec![observe, events, activation, bounds],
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
        if self.focus_before_drag.is_some() || window.has_active_dialog(cx) {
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

    fn new_terminal(&mut self, place: impl FnOnce(&molf_layout::Window) -> Place + 'static, cx: &mut Context<Self>) {
        self.act(cx, move |shell, id, cx| {
            let Some(window) = shell.model().window(id) else { return };
            let place = place(window);
            // On the computer of the tab in front, where the person is.
            let (computer, cwd) = (shell.computer_for(id), shell.cwd_for(id));
            shell.spawn_at(computer, cwd, place, cx);
        });
    }

    /// "New session on…": the connected computers to choose from, this
    /// one first; the session opens in this window's active group, in that
    /// computer's home.
    fn new_session_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        let choices: Vec<super::picker::Choice> = {
            let shell = shell::shell(cx);
            let shell = shell.read(cx);
            shell
                .computers()
                .into_iter()
                .filter(|c| shell.connected_to(*c))
                .map(|c| super::picker::Choice {
                    label: shell.computer_name(c),
                    detail: (c == HERE).then(|| t!("computer-this-machine")),
                    value: c.to_string(),
                })
                .collect()
        };
        super::picker::open(
            choices,
            t!("computer-pick-placeholder"),
            t!("computer-pick-none"),
            move |value, cx| {
                let Ok(computer) = value.parse() else { return };
                shell::later(cx, move |shell, cx| {
                    let home = shell.home_of(computer).map(std::path::Path::to_path_buf).unwrap_or_else(|| "/".into());
                    shell.spawn_at(computer, home, Place::Window(id), cx);
                });
            },
            window,
            cx,
        );
    }

    fn register_actions(
        &self,
        root: gpui_kit::Stateful<gpui_kit::Div>,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        root.on_action(
            cx.listener(|this, _: &ws_actions::NewTerminal, _, cx| this.new_terminal(|w| Place::Window(w.id), cx)),
        )
        .on_action(cx.listener(|this, _: &ws_actions::NewSessionOn, window, cx| this.new_session_on(window, cx)))
        .on_action(cx.listener(|_, _: &ws_actions::ConnectComputer, window, cx| {
            super::computer::add::open_add(None, window, cx)
        }))
        .on_action(
            cx.listener(|_, _: &ws_actions::DisconnectComputer, window, cx| super::picker_remove_computer(window, cx)),
        )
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
            this.act(cx, |shell, id, cx| {
                if let Some(tab) = shell.model().selected_tab(id) {
                    shell.close_tab(tab, cx);
                }
            })
        }))
        .on_action(cx.listener(|this, _: &molf_keymap::actions::sessions::TogglePin, _, cx| {
            this.act(cx, |shell, id, cx| {
                let model = shell.model();
                if let Some(session) = model.selected_tab(id).and_then(|t| model.tab(t)).and_then(|t| t.session()) {
                    shell.toggle_pin(session, cx);
                }
            })
        }))
        // Out into a window of its own, or — from a window whose only
        // terminal it is — back to where it came from (W11, W22).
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
                let target = ws.window_numbered(number).map(|w| w.id);
                if let (Some(target), Some(tab)) = (target, ws.selected_tab(id))
                    && target != id
                {
                    let _ = ws.move_tab(tab, Place::Window(target));
                }
            })
        }))
        .on_action(
            cx.listener(|this, _: &ws_actions::NextTab, _, cx| this.with_model(cx, |ws, id| drop(ws.cycle(id, 1)))),
        )
        .on_action(
            cx.listener(|this, _: &ws_actions::PreviousTab, _, cx| {
                this.with_model(cx, |ws, id| drop(ws.cycle(id, -1)))
            }),
        )
        .on_action(cx.listener(|this, _: &ws_actions::MoveTabLeft, _, cx| {
            this.act(cx, |shell, id, cx| shell.shift_tab(id, -1, cx))
        }))
        .on_action(cx.listener(|this, _: &ws_actions::MoveTabRight, _, cx| {
            this.act(cx, |shell, id, cx| shell.shift_tab(id, 1, cx))
        }))
        .on_action(cx.listener(|this, action: &ws_actions::ActivateTab, _, cx| {
            let n = action.0 as usize;
            this.with_model(cx, move |ws, id| drop(ws.activate_nth(id, n)))
        }))
        .on_action(cx.listener(|this, action: &sessions_actions::ShowNth, _, cx| {
            let n = action.0 as usize;
            this.act(cx, move |shell, id, cx| {
                let Some(session) = n.checked_sub(1).and_then(|i| shell.sessions().get(i).map(|(k, _)| *k)) else {
                    return;
                };
                shell.reveal(session, id, cx);
                // The keyboard goes where the session landed, which is another
                // window when it was open there.
                let there = shell.window_of_session(session).unwrap_or(id);
                shell.focus_terminal(there, cx);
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
                let edge = shell.list_edge();
                shell.apply(cx, |ws| ws.toggle_list(id, edge)).ok();
            })
        }))
        .on_action(cx.listener(|this, _: &ws_actions::FocusSidebar, _, cx| {
            // Into the list, showing it if it is hidden (W10, S2): its group
            // becomes the active one, and the keyboard follows the model there.
            this.act(cx, |shell, id, cx| {
                let edge = shell.list_edge();
                shell
                    .apply(cx, |ws| {
                        let tab = ws.show_list(id, edge)?;
                        ws.select(tab)
                    })
                    .ok();
            })
        }))
        .on_action(cx.listener(|this, _: &ws_actions::CommandPalette, window, cx| {
            super::palette::open(this.id, this.root_focus.clone(), window, cx)
        }))
        .on_action(
            cx.listener(|this, _: &ws_actions::SwitchSession, window, cx| super::switcher::open(this.id, window, cx)),
        )
        .on_action(cx.listener(|this, action: &appearance::SelectTheme, _, cx| {
            let name = action.name.clone();
            this.act(cx, move |shell, _, cx| shell.select_theme(&name, cx))
        }))
        .on_action(cx.listener(|this, _: &appearance::SelectModeSystem, _, cx| {
            this.act(cx, |shell, _, cx| shell.select_mode(Mode::System, cx))
        }))
        .on_action(cx.listener(|this, _: &appearance::SelectModeLight, _, cx| {
            this.act(cx, |shell, _, cx| shell.select_mode(Mode::Light, cx))
        }))
        .on_action(cx.listener(|this, _: &appearance::SelectModeDark, _, cx| {
            this.act(cx, |shell, _, cx| shell.select_mode(Mode::Dark, cx))
        }))
        // On the computer of the tab in front (plan/remote.md).
        .on_action(cx.listener(|this, _: &settings_actions::Open, _, cx| {
            let computer = shell::shell(cx).read(cx).computer_for(this.id);
            super::settings::open_on(None, Some(computer), cx)
        }))
        .on_action(cx.listener(|this, _: &settings_actions::OpenFile, _, cx| {
            this.act(cx, |shell, id, cx| shell.open_config_file(HERE, shell.dirs().settings_file(), id, cx))
        }))
        .on_action(cx.listener(|this, _: &keymap_actions::OpenFile, _, cx| {
            this.act(cx, |shell, id, cx| shell.open_config_file(HERE, shell.dirs().keymap_file(), id, cx))
        }))
        .on_action(cx.listener(|this, _: &daemon_actions::OpenFile, _, cx| {
            // The daemon of the tab in front: its machine's file.
            this.act(cx, |shell, id, cx| {
                let computer = shell.computer_for(id);
                let file = shell.machine_of(computer).daemon_file.as_path().to_path_buf();
                shell.open_config_file(computer, file, id, cx)
            })
        }))
        // The phones live on the settings window's Devices page (C13):
        // the list there, and the pairing dialog over it.
        .on_action(cx.listener(|_, _: &daemon_actions::PairPhone, _, cx| super::pairing::pair_phone(cx)))
        .on_action(cx.listener(|_, _: &daemon_actions::PairedDevices, _, cx| {
            super::settings::open(Some(super::settings::Section::Devices), cx)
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

    fn end_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Dragged> {
        self.hover = None;
        cx.notify();
        let dragged = shell::shell(cx).update(cx, |shell, _| shell.take_drag());
        // The drag took the focus to the root; it goes to whatever tab the
        // model selects now.
        if self.focus_before_drag.take().is_some() {
            self.refocus(window, cx);
        }
        dragged
    }

    fn cancel_drag(&mut self, _: &ws_actions::CancelDrag, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.focus_before_drag.clone();
        cx.stop_active_drag(window);
        self.end_drag(window, cx);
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
        let Some(drag) = self.end_drag(window, cx) else { return };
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
                        None => Place::NewWindow {
                            bounds: Some(molf_layout::Bounds { x: x - 60.0, y: y - 15.0, width, height }),
                        },
                    };
                    shell.drop_at(drag, place, cx);
                })
            });
        })
        .detach();
    }

    /// A tab let go over the list: the list takes every drop there (see
    /// `SessionList`), and hands a tab on to the group it stands in, with the
    /// zone the group already worked out.
    pub(super) fn drop_on_list(&mut self, drag: &Dragged, window: &mut Window, cx: &mut Context<Self>) {
        let group = shell::shell(cx).read(cx).model().window(self.id).and_then(|w| {
            let tab = w.list_tab()?;
            w.groups().find(|g| g.tabs().iter().any(|t| t.id == tab)).map(|g| g.id)
        });
        match group {
            Some(group) => self.drop_on_group(group, false, drag, window, cx),
            None => drop(self.end_drag(window, cx)),
        }
    }

    fn drop_on_group(
        &mut self,
        group: GroupId,
        shows_list: bool,
        drag: &Dragged,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A row let go over the list is the list's (D115); the list takes it
        // before the group does, and this is only the fallback.
        if shows_list && matches!(drag, Dragged::Session(_)) {
            self.end_drag(window, cx);
            return;
        }
        let zone = match self.hover {
            Some((g, zone)) if g == group => zone,
            _ => Zone::Center,
        };
        let dragged = *drag;
        self.end_drag(window, cx);
        let place = match zone {
            Zone::Center => Place::Group { group, index: None },
            Zone::Edge(side) => Place::Edge { group, side },
        };
        shell::later(cx, move |shell, cx| shell.drop_at(dragged, place, cx));
    }

    /// Let go in a gap of a strip: before the `index`-th tab, past the end
    /// after the last, or on the line between the sections (D123).
    fn drop_on_strip(
        &mut self,
        group: GroupId,
        index: usize,
        on_line: bool,
        drag: &Dragged,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dragged = *drag;
        self.end_drag(window, cx);
        shell::later(cx, move |shell, cx| shell.drop_in_strip(dragged, group, index, on_line, cx));
    }

    fn hover_group(
        &mut self,
        group: GroupId,
        shows_list: bool,
        event: &DragMoveEvent<Dragged>,
        cx: &mut Context<Self>,
    ) {
        let b = event.bounds;
        let p = event.event.position;
        // Over the list a row shows where it lands in the list, not a zone
        // of the layout: the top quarter of the list's group — its pinned
        // section — read as "split above" (D115).
        let own_row = shows_list && matches!(event.drag(cx), Dragged::Session(_));
        let next = if b.contains(&p) && !own_row {
            let local: Point<Pixels> = p - b.origin;
            Some((
                group,
                drop_zone(f32::from(b.size.width), f32::from(b.size.height), f32::from(local.x), f32::from(local.y)),
            ))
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
    //
    // The helpers take the shell and the theme by reference: the frame reads
    // the model where it is, with no copy of the window to get out of a
    // borrow.

    fn node(&self, node: &Node, active: GroupId, shell: &Shell, targets: &Targets, cx: &Context<Self>) -> AnyElement {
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

    #[allow(clippy::too_many_arguments)]
    fn tab(
        &self,
        group: GroupId,
        i: usize,
        tab: &molf_layout::Tab,
        selected: bool,
        active: bool,
        shell: &Shell,
        targets: &Targets,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme: &Theme = cx.theme();
        let tab_id = tab.id;
        let key = tab.session();
        let session = key.and_then(|s| shell.session(s));
        let label: SharedString = match tab.content {
            Content::SessionList => t!("sessions-title").into(),
            Content::Session(_) => session.map(|s| s.name.clone()).unwrap_or_default().into(),
        };
        // The agent's dot on the tab as in the list (W4, S8).
        let dot = session.and_then(|s| super::sessions::agent_dot(s, theme));
        // Where dictated text will go (V5): in the agent's place for the
        // few seconds it lasts.
        let dictating = shell
            .dictation()
            .filter(|dictation| key.is_some_and(|k| k == dictation.target.session))
            .map(|dictation| voice::target_dot(dictation, cx));
        let bell = key.is_some_and(|k| shell.bell(k));
        // A pinned session's tab only hides (D115), and says so: a dash, not
        // a cross.
        let pinned = key.zip(session).map(|(k, s)| (k, s.pinned));
        let hides = pinned.is_some_and(|(_, pinned)| pinned);
        let (close_icon, close_label) =
            if hides { (IconName::Minus, t!("tab-hide")) } else { (IconName::Close, t!("tab-close")) };
        let ghost = label.clone();
        let targets = targets.clone();
        let hover = theme.secondary_hover;
        control_with_id(("tab", tab_id.0), Role::Tab, label.clone())
            .debug_selector(move || format!("tab-{}", tab_id.0))
            .flex_none()
            .max_w(rems_from_px(220.))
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
            .border_color(if selected && active { theme.primary } else { gpui_kit::transparent_black() })
            .map(|tab| match dictating {
                Some(dictating) => tab.child(dictating),
                None => tab.children(dot),
            })
            .when(bell, |d| d.child(div().size(rems_from_px(7.)).rounded_full().bg(theme.warning)))
            .child(div().overflow_hidden().text_ellipsis().whitespace_nowrap().child(label))
            // Another computer's session says whose it is, after its name:
            // two sessions of one name on two machines are told apart
            // (D211). This machine's carry nothing.
            .children(key.filter(|k| k.computer != HERE).map(|k| {
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(SharedString::from(shell.computer_name(k.computer)))
            }))
            .child(
                control_with_id(("close", tab_id.0), Role::Button, close_label.clone())
                    .debug_selector(move || format!("close-{}", tab_id.0))
                    .p(rems_from_px(2.))
                    .rounded(rems_from_px(3.))
                    .text_color(theme.muted_foreground)
                    .hover(move |s| s.bg(hover))
                    .child(gpui_kit::component::Icon::new(close_icon).xsmall())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.act(cx, move |shell, _, cx| shell.close_tab(tab_id, cx));
                    })),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.with_model(cx, move |ws, _| drop(ws.select(tab_id)))))
            .on_drag(Dragged::Tab(tab_id), move |drag, _, _, cx| {
                // Kept where a release outside every window can find
                // it; this window is mid-update here, so the view
                // itself hears of the drag from its root (W6).
                let drag = *drag;
                shell::shell(cx).update(cx, |shell, _| shell.begin_drag(drag));
                let ghost = ghost.clone();
                cx.new(|_| DragGhost(ghost))
            })
            .drag_over::<Dragged>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(move |this, drag: &Dragged, window, cx| {
                cx.stop_propagation();
                this.drop_on_strip(group, i, false, drag, window, cx)
            }))
            .context_menu(move |menu, _, _| {
                use gpui_kit::component::menu::PopupMenuItem;
                let mut menu = menu;
                if let Some((session, pinned)) = pinned {
                    let label = if pinned { t!("session-unpin") } else { t!("session-pin") };
                    menu =
                        menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                            shell::later(cx, move |shell, cx| shell.toggle_pin(session, cx))
                        }))
                        .separator();
                }
                for (number, target) in targets.iter().copied() {
                    menu = menu.item(PopupMenuItem::new(t!("move-to-window", n = number)).on_click(move |_, _, cx| {
                        shell::later(cx, move |shell, cx| {
                            drop(shell.apply(cx, |ws| ws.move_tab(tab_id, Place::Window(target))))
                        })
                    }));
                }
                menu.item(
                    PopupMenuItem::new(close_label.clone())
                        .on_click(move |_, _, cx| shell::later(cx, move |shell, cx| shell.close_tab(tab_id, cx))),
                )
            })
            .into_any_element()
    }

    fn group(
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
                line.into_iter().chain(std::iter::once(self.tab(
                    gid,
                    i,
                    tab,
                    group.selected_index() == i,
                    active,
                    shell,
                    targets,
                    cx,
                )))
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
                                let computers: Vec<(super::table::Computer, String)> = shell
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
                                            let cwd = if computer == shell.computer_for(window) {
                                                shell.cwd_for(window)
                                            } else {
                                                shell
                                                    .home_of(computer)
                                                    .map(std::path::Path::to_path_buf)
                                                    .unwrap_or_else(|| "/".into())
                                            };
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

    /// The window's own strip above the layout: what is wrong with the
    /// configuration and with the daemon's files, and the way into the
    /// settings window (C3, C12, C13).
    fn top_bar(&self, shell: &Shell, cx: &App) -> AnyElement {
        use gpui_kit::component::{
            Sizable as _,
            button::{Button, ButtonVariants as _},
        };
        let theme = cx.theme();
        let problems: Vec<(SharedString, SharedString)> = shell
            .config_problems()
            .iter()
            .map(|problem| (super::problems::place(problem).into(), super::problems::message(&problem.kind).into()))
            // Every computer's, not only the one the settings window is
            // about: the list beside shows all their sessions (D211), and
            // a broken file of any of them is this window's business.
            // Another computer's place names it.
            .chain(shell.computers().into_iter().flat_map(|computer| {
                let host = (computer != HERE).then(|| shell.computer_name(computer));
                shell.daemon_problems_of(computer).iter().map(move |problem| {
                    let place = super::problems::daemon_place(problem);
                    let place = match &host {
                        Some(host) => t!("problem-place-on", host = host.as_str(), place = place),
                        None => place,
                    };
                    (place.into(), super::problems::daemon_message(problem).into())
                })
            }))
            .collect();
        let count = problems.len();
        let muted = theme.muted_foreground;
        // A place in a file reads best in the terminal's own face.
        let mono: SharedString = shell.settings().terminal.font_family.clone().into();
        let badge = (count > 0).then(|| {
            Button::new("config-problems")
                .debug_selector(|| "config-problems".into())
                .label(SharedString::from(t!("config-problems", count = count)))
                .danger()
                .xsmall()
                .on_click(move |_, window, cx| {
                    let problems = problems.clone();
                    let mono = mono.clone();
                    window.open_dialog(cx, move |dialog, window, _| {
                        dialog.title(SharedString::from(t!("config-problems-title"))).w(scaled_px(720., window)).child(
                            gpui_kit::component::v_flex().gap_1().children(problems.iter().map(|(place, message)| {
                                gpui_kit::component::h_flex()
                                    .gap_2()
                                    .items_start()
                                    .text_sm()
                                    .child(
                                        div()
                                            .flex_none()
                                            .font_family(mono.clone())
                                            .text_color(muted)
                                            .child(place.clone()),
                                    )
                                    .child(div().child(message.clone()))
                            })),
                        )
                    });
                })
        });
        // The theme menu that used to sit here went once the settings window
        // had an Appearance page: two places for one choice, and the palette
        // icon hid the way to everything else.
        let settings = Button::new("open-settings")
            .icon(IconName::Settings)
            .ghost()
            .xsmall()
            .accessibility_label(t!("cmd-settings-open"))
            .tooltip_with_action(t!("cmd-settings-open"), &settings_actions::Open, None)
            .on_click(|_, window, cx| window.dispatch_action(Box::new(settings_actions::Open), cx));
        let settings = div().flex_none().debug_selector(|| "open-settings".into()).child(settings);
        // The list has no key of its own to show it (W11), so without this
        // button a window whose list is folded — every moved-out window (W8)
        // — gives no hint that there is one.
        let side = shell.settings().sidebar.side;
        let toggle = Button::new("toggle-sidebar")
            .icon(match side {
                SidebarSide::Left => IconName::PanelLeft,
                SidebarSide::Right => IconName::PanelRight,
            })
            .ghost()
            .xsmall()
            .accessibility_label(t!("cmd-workspace-toggle-sidebar"))
            .tooltip_with_action(t!("cmd-workspace-toggle-sidebar"), &ws_actions::ToggleSidebar, None)
            .on_click(|_, window, cx| window.dispatch_action(Box::new(ws_actions::ToggleSidebar), cx));
        let (first, last) = match side {
            SidebarSide::Left => (Some(toggle), None),
            SidebarSide::Right => (None, Some(toggle)),
        };
        // With two windows or more each says which it is, as the list does.
        let model = shell.model();
        let badge_number = (model.windows().len() > 1).then(|| model.window(self.id).map(|w| w.number)).flatten();
        let window_badge = badge_number.map(|n| {
            div()
                .flex_none()
                .px(rems_from_px(6.))
                .rounded(rems_from_px(4.))
                .border_1()
                .border_color(theme.border)
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(SharedString::from(t!("window-badge", n = n)))
        });
        // The microphone is open, and every window says so (V5). Where the
        // target terminal is on screen, the pill in it says it; elsewhere a
        // small copy of the pill goes here.
        let dictation = shell
            .dictation()
            .filter(|dictation| !shows(model, self.id, dictation.target.session))
            .map(|dictation| voice::badge(dictation, cx));
        // A window with one terminal puts it back where it came from (W22).
        // Not `DetachTab`: that acts on the selected tab, and with the list
        // selected it would take the list out rather than the terminal back.
        let id = self.id;
        let reattach = model.reattach_target(id).map(|_| {
            Button::new("reattach")
                .icon(IconName::ArrowLeft)
                .ghost()
                .xsmall()
                .accessibility_label(t!("window-reattach"))
                .tooltip(t!("window-reattach"))
                .on_click(move |_, _, cx| {
                    shell::later(cx, move |shell, cx| shell.apply(cx, |ws| drop(ws.reattach(id))))
                })
        });
        h_flex()
            .w_full()
            .h(rems_from_px(28.))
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
            .children(dictation)
            .children(badge)
            .child(settings)
            .children(last)
            .into_any_element()
    }

    /// A daemon of another build here, with sessions, and this window has
    /// no terminal to show: the question in the terminal's place, not only
    /// at the foot of the list, since `molf DIR` from a hotkey otherwise
    /// opens a window with nothing in it (D223). With the list's edge.
    fn other_build(&self, shell: &Shell, cx: &App) -> Option<(AnyElement, bool)> {
        use gpui_kit::component::{
            button::{Button, ButtonVariants as _},
            v_flex,
        };
        let LinkState::Refused(super::computer::link::Refusal::OtherBuild { sessions, .. }) = shell.link_state() else {
            return None;
        };
        let window = shell.model().window(self.id)?;
        if window.groups().any(|group| group.tabs().iter().any(|tab| tab.session().is_some())) {
            return None;
        }
        let body = match *sessions {
            Some(count) => t!("daemon-other-build-body", count = count),
            None => t!("daemon-other-build-body-unknown"),
        };
        let theme = cx.theme();
        let panel = div()
            .debug_selector(|| "other-build".into())
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.background)
            .child(
                v_flex()
                    .w(rems_from_px(360.))
                    .gap_3()
                    .child(
                        div()
                            .text_base()
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .child(SharedString::from(t!("daemon-other-build-title"))),
                    )
                    .child(div().text_sm().text_color(theme.muted_foreground).child(SharedString::from(body)))
                    .child(
                        h_flex().child(
                            Button::new("other-build-restart")
                                .debug_selector(|| "other-build-restart".into())
                                .label(t!("computer-restart"))
                                .danger()
                                .small()
                                .on_click(|_, _, cx| {
                                    shell::later(cx, |shell, cx| shell.retry_computer(HERE, true, cx))
                                }),
                        ),
                    ),
            )
            .into_any_element();
        Some((panel, shell.list_edge() == molf_layout::ListEdge::Right))
    }

    /// What the window says when it has nothing to show, or no daemon.
    fn status(&self, shell: &Shell, cx: &App) -> Option<AnyElement> {
        let text = match shell.link_state() {
            LinkState::Connecting => t!("daemon-connecting"),
            LinkState::Reconnecting => t!("daemon-reconnecting"),
            LinkState::Failed(_) => t!("daemon-failed", log = shell.dirs().daemon_log().display().to_string()),
            LinkState::SeatTaken => t!("daemon-seat-taken"),
            LinkState::NoSessionList(reason) => t!("daemon-no-session-list", reason = reason.as_str()),
            // Only this machine's line is the window's to speak of, and of
            // it only what leaves the window nothing to show; a daemon of
            // another build here is a line at the foot of the list, as for
            // any computer (D211).
            LinkState::Connected
            | LinkState::Stopped
            | LinkState::Refused(_)
            | LinkState::SignInFailed(_)
            | LinkState::Installing { .. } => {
                return None;
            }
        };
        let theme = cx.theme();
        Some(
            h_flex()
                .w_full()
                .px_3()
                .py_1()
                .gap_3()
                .text_sm()
                .bg(theme.secondary)
                .text_color(theme.muted_foreground)
                .child(div().flex_1().child(text))
                .into_any_element(),
        )
    }
}

/// Whether `window` has `session` on screen: the selected tab of one of its
/// groups, not merely one of its tabs.
fn shows(model: &molf_layout::Workspace, window: WindowId, session: super::table::Key) -> bool {
    model
        .window(window)
        .is_some_and(|w| w.groups().any(|group| group.selected().and_then(|tab| tab.session()) == Some(session)))
}

/// How long a drop outside the window waits to hear which of our windows
/// the pointer entered: the enter follows the release within a round trip to
/// the compositor; nothing heard by then means no window of ours is there.
const HOVER_CHECKS: u32 = 10;
const HOVER_CHECK_EVERY: std::time::Duration = std::time::Duration::from_millis(20);

/// The one of our windows, other than `except`, that the pointer is over.
fn hovered_window(except: WindowId, cx: &mut App) -> Option<WindowId> {
    let shell = shell::shell(cx);
    let candidates: Vec<(WindowId, gpui_kit::AnyWindowHandle)> = {
        let shell = shell.read(cx);
        shell
            .model()
            .windows()
            .iter()
            .filter(|w| w.id != except)
            .filter_map(|w| Some((w.id, shell.handle(w.id)?)))
            .collect()
    };
    candidates
        .into_iter()
        .find_map(|(id, handle)| handle.update(cx, |_, window, _| window.is_window_hovered()).ok()?.then_some(id))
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

impl Focusable for WindowView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.root_focus.clone()
    }
}

impl Render for WindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shell_entity = shell::shell(cx);
        let (title, dragging, layout, status, top_bar, other_build) = {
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
            let other_build = self.other_build(shell, cx);
            (title, shell.drag().is_some(), layout, self.status(shell, cx), self.top_bar(shell, cx), other_build)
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
            // The list keeps a column of its own at its edge, and the
            // question takes the place of the terminal (D223).
            Some((panel, list_right)) => {
                let list = layout.flex_none().w(rems_from_px(300.));
                if list_right { body.child(panel).child(list) } else { body.child(list).child(panel) }
            }
            None => body.child(layout.flex_1()),
        };
        root.child(top_bar).children(status).child(body).children(sheet).into_any_element()
    }
}

impl WindowView {
    /// `ssh`'s question, in the window in front, as a sheet under the top
    /// bar (D213): the known ones in words of ours, anything else as `ssh`
    /// put it. Enter answers, Escape and Cancel say no.
    fn ask_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        use crate::askpass::Asked;
        use gpui_kit::component::{
            Sizable as _,
            button::{Button, ButtonVariants as _},
            input::{Input, InputEvent, InputState},
            v_flex,
        };
        let (id, computer, asked) = {
            let shell = shell::shell(cx);
            let shell = shell.read(cx);
            let pending = shell.ask().filter(|_| shell.model().active_window() == self.id);
            match pending {
                Some(p) => (p.id, p.computer.clone(), p.asked.clone()),
                None => {
                    self.ask = None;
                    return None;
                }
            }
        };
        if self.ask.as_ref().is_none_or(|(asked, _, _)| *asked != id) {
            let input = cx.new(|cx| InputState::new(window, cx).masked(asked.secret()));
            let subscription = cx.subscribe_in(&input, window, move |this, input, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    let answer = input.read(cx).value().to_string();
                    this.answer_ask(id, Some(answer), window, cx);
                }
            });
            let handle = input.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
            self.ask = Some((id, input, subscription));
        }
        let input = self.ask.as_ref().map(|(_, input, _)| input.clone())?;
        let (title, detail): (String, Option<String>) = match &asked {
            Asked::Passphrase { key } => (t!("ask-passphrase", key = key.as_str()), None),
            Asked::Password { account } => (t!("ask-password", account = account.as_str()), None),
            Asked::NewHost { host, fingerprint } => {
                (t!("ask-new-host", host = host.as_str()), Some(fingerprint.clone()))
            }
            Asked::Other { question, .. } => (t!("ask-other"), Some(question.clone())),
        };
        let trust = asked.trust();
        let theme = cx.theme();
        let sheet = v_flex()
            .id("ask-sheet")
            .debug_selector(|| "ask-sheet".into())
            .absolute()
            .top(rems_from_px(28.))
            .left_0()
            .right_0()
            .flex()
            .items_center()
            .child(
                v_flex()
                    .w(rems_from_px(440.))
                    .p_5()
                    .gap_3()
                    .bg(theme.popover)
                    .border_1()
                    .border_t_0()
                    .border_color(theme.border)
                    .rounded_b(rems_from_px(10.))
                    .shadow_lg()
                    .on_action(cx.listener(move |this, _: &gpui_kit::component::input::Escape, window, cx| {
                        this.answer_ask(id, None, window, cx)
                    }))
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div().text_xs().text_color(theme.muted_foreground).child(SharedString::from(computer)),
                            )
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                    .child(SharedString::from(title)),
                            )
                            .children(detail.map(|detail| {
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .font_family(theme.mono_font_family.clone())
                                    .child(SharedString::from(detail))
                            })),
                    )
                    .when(!trust, |sheet| sheet.child(Input::new(&input)))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(SharedString::from(t!("ask-not-kept"))),
                            )
                            .child(
                                Button::new("ask-cancel")
                                    .debug_selector(|| "ask-cancel".into())
                                    .label(t!("dialog-cancel"))
                                    .ghost()
                                    .small()
                                    .on_click(
                                        cx.listener(move |this, _, window, cx| this.answer_ask(id, None, window, cx)),
                                    ),
                            )
                            .child(
                                Button::new("ask-ok")
                                    .debug_selector(|| "ask-ok".into())
                                    .label(if trust { t!("ask-trust") } else { t!("ask-connect") })
                                    .primary()
                                    .small()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let answer = if trust {
                                            "yes".to_string()
                                        } else {
                                            this.ask
                                                .as_ref()
                                                .map(|(_, input, _)| input.read(cx).value().to_string())
                                                .unwrap_or_default()
                                        };
                                        this.answer_ask(id, Some(answer), window, cx)
                                    })),
                            ),
                    ),
            );
        Some(sheet.into_any_element())
    }

    fn answer_ask(&mut self, id: u64, answer: Option<String>, _: &mut Window, cx: &mut Context<Self>) {
        self.ask = None;
        let here = self.id;
        shell::later(cx, move |shell, cx| {
            shell.answer_ask(id, answer, cx);
            shell.focus_terminal(here, cx);
        });
        cx.notify();
    }
}
