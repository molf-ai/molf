//! A terminal tab: the copy of a session's screen and everything a person does
//! to it by hand — typing, selecting, scrolling, searching, following links.
//!
//! The copy is the only truth here (T2). There is no engine and no history in
//! this process: keys go out as events, scrolling and searching are calls, and
//! what comes back is always a screen.

use std::{cell::Cell, ops::Range, rc::Rc, sync::Arc};

use gpui::{
    App, Bounds, ClipboardItem, Context, EntityInputHandler, FocusHandle, Focusable, KeyDownEvent, KeyUpEvent,
    ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollDelta,
    ScrollWheelEvent, SharedString, Subscription, UTF16Selection, Window, div, prelude::*, px,
};
use gpui_component::{
    ActiveTheme as _, IconName, Sizable as _, WindowExt as _,
    dialog::DialogButtonProps,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent as FieldEvent, InputState},
};
use molf_client::Client;
use molf_proto::{
    Call, CallResult, InputEvent, KeyAction, Lifecycle, MouseButton as WireButton, MouseInput, MouseKind,
    ScreenDelta, ScreenReplica, ScrollTo, SearchDirection, SessionId, SessionInfo, SessionMeta,
};

use super::{
    element::{CursorShape, Geometry, Snapshot, TerminalElement},
    grid, keys,
    links::{self, Link},
    selection::{self, Granularity, Pos, Selection},
};
use molf_keymap::actions::terminal::*;

use crate::{
    gui::{control::control, daemon::Daemon, look::TerminalLook},
    t,
};

/// Rows a notch of the wheel moves, the way terminals do.
const WHEEL_ROWS: f32 = 3.0;

/// How often the daemon may send this terminal a screen (PR10): one frame.
const FRAME_MS: u32 = 16;

struct Search {
    field: gpui::Entity<InputState>,
    revision: u64,
    /// `None` until the daemon has answered for the current query.
    found: Option<bool>,
    current: Option<(u16, u16, u16)>,
    _subscription: Subscription,
}

pub enum TerminalEvent {
    /// The person typed into this terminal, which is looking at it (S10).
    Typed,
    /// The terminal got the keyboard: its session is being looked at (S10).
    Focused,
    /// Start the shell again in the folder that was missing (DM13).
    Retry,
    /// Start the shell in another folder (DM13).
    ChooseFolder,
    /// Something the daemon refused, as words for the status bar.
    Problem(String),
}

pub struct TerminalView {
    pub session: SessionId,
    pub info: SessionInfo,
    replica: ScreenReplica,
    attached: bool,
    attaching: bool,
    /// What the panel asked for; the replica may lag a frame behind (T3).
    grid: (u16, u16),
    geometry: Rc<Cell<Geometry>>,
    focus: FocusHandle,
    pub look: TerminalLook,
    selection: Option<Selection>,
    selecting: bool,
    /// Changes when absolute rows stop meaning what they meant (T6).
    history_revision: u64,
    mouse_mode: bool,
    hovered_link: Option<(u16, Link)>,
    link_modifier: bool,
    scroll_debt: f32,
    thumb_grab: Option<f32>,
    search: Option<Search>,
    /// A bell since this tab was last looked at: the dot on the tab (T10).
    pub bell: bool,
    /// The pane's frame flashes for a moment on a bell (T10).
    flash: bool,
    /// Whether this terminal has the keyboard, as its focus events said.
    has_focus: bool,
    /// Focus in and out of this terminal, in the window it is drawn in now;
    /// a tab carried to another window subscribes there anew.
    focus_events: Option<(gpui::AnyWindowHandle, [Subscription; 2])>,
    /// IME composition in progress: shown nowhere in history, sent nowhere
    /// until committed (T2).
    marked: Option<String>,
    connected: bool,
}

impl gpui::EventEmitter<TerminalEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TerminalView {
    pub fn new(info: SessionInfo, look: TerminalLook, cx: &mut Context<Self>) -> Self {
        Self {
            session: info.id,
            grid: (info.cols, info.rows),
            info,
            replica: ScreenReplica::default(),
            attached: false,
            attaching: false,
            geometry: Rc::new(Cell::new(Geometry::default())),
            focus: cx.focus_handle(),
            look,
            selection: None,
            selecting: false,
            history_revision: 0,
            mouse_mode: false,
            hovered_link: None,
            link_modifier: false,
            scroll_debt: 0.0,
            thumb_grab: None,
            search: None,
            bell: false,
            flash: false,
            has_focus: false,
            focus_events: None,
            marked: None,
            connected: true,
        }
    }

    fn client(&self, cx: &App) -> Option<Arc<Client>> {
        cx.global::<Daemon>().client()
    }

    fn running(&self) -> bool {
        self.connected && self.info.lifecycle.is_running()
    }

    // ------------------------------------------------------------ from the daemon

    pub fn set_info(&mut self, info: SessionInfo, cx: &mut Context<Self>) {
        let restarted = info.incarnation != self.info.incarnation;
        self.info = info;
        if restarted {
            // Another process: what was selected and searched belonged to the
            // old one's rows.
            self.selection = None;
            self.mouse_mode = false;
            self.attached = false;
            self.attach(cx);
        }
        cx.notify();
    }

    pub fn set_look(&mut self, look: TerminalLook, cx: &mut Context<Self>) {
        self.look = look;
        cx.notify();
    }

    pub fn apply_meta(&mut self, meta: &SessionMeta, cx: &mut Context<Self>) {
        if meta.incarnation != 0 && meta.incarnation != self.info.incarnation {
            return;
        }
        if let Some(mouse) = meta.mouse {
            self.mouse_mode = mouse;
        }
        if let Some(revision) = meta.history_revision {
            self.history_changed(revision);
        }
        if meta.bell && self.look.visual_bell {
            // The dot on the tab is the shell's to set: it knows whether the
            // tab is being looked at (S10). The frame flashes either way.
            self.flash = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
                let _ = this.update(cx, |view, cx| {
                    view.flash = false;
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn history_changed(&mut self, revision: u64) {
        if revision != self.history_revision {
            self.history_revision = revision;
            // Rows shifted under the selection: copying now would copy other
            // text, so the selection goes rather than lie (T6).
            self.selection = None;
        }
    }

    /// Folds one delta in. A gap in generations means the copy is thrown away
    /// and a full screen is asked for — never patched by guesswork (T2).
    pub fn apply_delta(&mut self, delta: &ScreenDelta, cx: &mut Context<Self>) {
        if delta.incarnation != self.info.incarnation && delta.incarnation != 0 && !delta.full {
            return;
        }
        let before = self.replica.screen.rows.clone();
        if !self.replica.apply(delta) {
            self.attached = false;
            self.attach(cx);
            return;
        }
        self.history_changed(self.replica.screen.history_revision);
        self.drop_selection_if_touched(&before);
        cx.notify();
    }

    /// The selection survives deltas until a row it covers changes (T6).
    fn drop_selection_if_touched(&mut self, before: &[Vec<molf_proto::Span>]) {
        let Some(selection) = &self.selection else { return };
        let offset = self.replica.screen.scrollback.offset;
        let (first, last) = selection.rows();
        let touched = self.replica.screen.rows.iter().enumerate().any(|(index, row)| {
            let absolute = offset + index as u64;
            absolute >= first && absolute <= last && before.get(index) != Some(row)
        });
        if touched {
            self.selection = None;
        }
    }

    pub fn connection_changed(&mut self, connected: bool, cx: &mut Context<Self>) {
        self.connected = connected;
        self.attached = false;
        self.attaching = false;
        if connected {
            self.attach(cx);
        }
        cx.notify();
    }

    /// A session nobody prints into sends nothing at all, so the screen that
    /// comes back from `Attach` is drawn as it is, not waited upon (T2). The
    /// answer comes in order with the screens (`Shell::request`): a screen
    /// sent after it must not be overwritten by it.
    fn attach(&mut self, cx: &mut Context<Self>) {
        if self.attaching || !self.connected || self.client(cx).is_none() {
            return;
        }
        self.attaching = true;
        let (session, (cols, rows)) = (self.session, self.grid);
        // The theme first: the screen that answers `Attach` is then already
        // in its colours, which matters for a session a new daemon restored
        // without them (DM13).
        self.send_colors(cx);
        let view = cx.entity().downgrade();
        crate::gui::shell::later(cx, move |shell, cx| {
            let call = Call::Attach { session, cols, rows, interval_ms: Some(FRAME_MS), observer: false };
            shell.request(
                call,
                move |_, result, cx| {
                    let Some(view) = view.upgrade() else { return };
                    view.update(cx, |view, cx| view.attached_with(result, cx));
                },
                cx,
            );
        });
    }

    fn attached_with(&mut self, result: CallResult, cx: &mut Context<Self>) {
        self.attaching = false;
        if let CallResult::Screen { screen } = result {
            self.replica = ScreenReplica::default();
            self.replica.apply(&screen);
            self.history_changed(self.replica.screen.history_revision);
            self.attached = true;
            // The panel may have been resized while the call was out.
            if (self.info.cols, self.info.rows) != self.grid {
                self.resize(cx);
            }
        }
        cx.notify();
    }

    /// The theme belongs to whoever is watching (T12).
    pub fn send_colors(&self, cx: &App) {
        let Some(client) = self.client(cx) else { return };
        let colors = &self.look.colors;
        let _ = client.request(Call::SetColors {
            session: self.session,
            fg: colors.foreground,
            bg: colors.background,
            palette: Some(colors.palette.to_vec()),
        });
    }

    /// Called by the element with what fits into the panel (T3).
    pub fn fit(&mut self, cols: u16, rows: u16, cx: &mut Context<Self>) {
        if (cols, rows) == self.grid && (self.attached || self.attaching) {
            return;
        }
        self.grid = (cols, rows);
        if self.attached { self.resize(cx) } else { self.attach(cx) }
    }

    fn resize(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client(cx) else { return };
        let (cols, rows) = self.grid;
        self.info.cols = cols;
        self.info.rows = rows;
        let _ = client.request(Call::Resize { session: self.session, cols, rows });
    }

    /// Stop taking screens: the tab is hidden (DM8). Its first frame after
    /// being shown again attaches anew.
    pub fn detach(&mut self, cx: &App) {
        if !self.attached {
            return;
        }
        if let Some(client) = self.client(cx) {
            let _ = client.request(Call::Detach { session: self.session });
        }
        self.attached = false;
    }

    // ------------------------------------------------------------ typing

    fn send(&self, event: InputEvent, cx: &App) {
        if let Some(client) = self.client(cx).filter(|_| self.running()) {
            client.input(self.session, self.info.incarnation, event);
        }
    }

    /// Whatever no binding claimed goes to the pty — molf-first (K5) in one
    /// line: GPUI matches bindings before this handler is reached.
    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        // While the IME is composing, keys are the IME's.
        if self.marked.is_some() || !self.running() {
            return;
        }
        let action = if event.is_held { KeyAction::Repeat } else { KeyAction::Press };
        self.send(InputEvent::Key(keys::key_input(&event.keystroke, action)), cx);
        // A key into the terminal ends a selection (T6) and is "seen" (P36).
        self.selection = None;
        cx.emit(TerminalEvent::Typed);
        cx.stop_propagation();
        cx.notify();
    }

    fn on_key_up(&mut self, event: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.marked.is_none() && self.running() {
            self.send(InputEvent::Key(keys::key_input(&event.keystroke, KeyAction::Release)), cx);
        }
    }

    /// `terminal::SendKeystroke`: a key the keymap took, handed back (K5).
    fn on_send_keystroke(&mut self, action: &SendKeystroke, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = keys::parse(&action.0) {
            self.send(InputEvent::Key(key), cx);
            cx.emit(TerminalEvent::Typed);
        }
    }

    fn focus_changed(&mut self, focused: bool, cx: &mut Context<Self>) {
        if self.note_focus(focused, cx) {
            cx.notify();
        }
    }

    /// Whether the keyboard came or went: terminal focus reporting, for
    /// programs that asked (T4). Not the same thing as "seen" — that is the
    /// shell's call to make, from the layout (S10).
    fn note_focus(&mut self, focused: bool, cx: &mut Context<Self>) -> bool {
        if focused == self.has_focus {
            return false;
        }
        self.has_focus = focused;
        self.send(InputEvent::Focus { focused }, cx);
        if focused {
            cx.emit(TerminalEvent::Focused);
        }
        true
    }

    // ------------------------------------------------------------ clipboard

    fn on_copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let Some(selection) = self.selection.clone().filter(|s| !s.is_empty()) else { return };
        let screen = &self.replica.screen;
        let local = selection::text_from_screen(&selection, &screen.rows, screen.scrollback.offset, self.replica.cols);
        let client = self.client(cx).filter(|c| c.can("session.selection"));
        let Some(client) = client else {
            cx.write_to_clipboard(ClipboardItem::new_string(local));
            return;
        };
        // The daemon reads the rows themselves, so a soft-wrapped line comes
        // back as one line and rows above the viewport are included (T6).
        let (start, end) = selection.range();
        let reply = client.request(Call::ReadSelection {
            session: self.session,
            incarnation: self.info.incarnation,
            history_revision: self.history_revision,
            start: (start.row, start.col),
            end: (end.row, end.col),
        });
        cx.spawn(async move |this, cx| {
            let result = reply.await;
            let _ = this.update(cx, |_, cx| match result {
                Ok(CallResult::Text { text }) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
                // The history moved under the selection. Nothing is copied
                // rather than something else, and the person is told why.
                Ok(CallResult::Error(error)) => cx.emit(TerminalEvent::Problem(crate::errors::describe(&error))),
                _ => {}
            });
        })
        .detach();
    }

    fn on_paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else { return };
        self.paste_text(text, window, cx);
    }

    /// A paste with line breaks runs commands the moment it lands; with
    /// `terminal.confirm_multiline_paste` it asks first (T5). The address is
    /// taken now: switching tabs while the question is open does not
    /// redirect it, and a shell that was replaced meanwhile refuses it.
    pub fn paste_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if text.is_empty() || !self.running() {
            return;
        }
        let lines = text.trim_end_matches(['\n', '\r']).lines().count();
        if self.look.confirm_multiline_paste && lines > 1 {
            let (session, incarnation) = (self.session, self.info.incarnation);
            let view = cx.entity().downgrade();
            window.open_alert_dialog(cx, move |alert, _, _| {
                let (text, view) = (text.clone(), view.clone());
                alert
                    .confirm()
                    .title(SharedString::from(t!("paste-confirm-title")))
                    .description(SharedString::from(t!("paste-confirm-body", lines = lines)))
                    .button_props(DialogButtonProps::default().show_cancel(true).ok_text(t!("paste-confirm-ok")).cancel_text(t!("dialog-cancel")))
                    .on_ok(move |_, _, cx| {
                        if let Some(client) = cx.global::<Daemon>().client() {
                            client.input(session, incarnation, InputEvent::Paste { data: text.clone().into_bytes() });
                        }
                        if let Some(view) = view.upgrade() {
                            view.update(cx, |_, cx| cx.emit(TerminalEvent::Typed));
                        }
                        true
                    })
            });
            return;
        }
        self.send(InputEvent::Paste { data: text.into_bytes() }, cx);
        cx.emit(TerminalEvent::Typed);
    }

    fn primary_from_selection(&self, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if self.look.primary_selection
            && let Some(selection) = self.selection.as_ref().filter(|s| !s.is_empty())
        {
            let screen = &self.replica.screen;
            let text = selection::text_from_screen(selection, &screen.rows, screen.scrollback.offset, self.replica.cols);
            cx.write_to_primary(ClipboardItem::new_string(text));
        }
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        let _ = cx;
    }

    // ------------------------------------------------------------ the mouse

    fn cell(&self, position: gpui::Point<Pixels>) -> (u16, u16) {
        let rows = self.replica.screen.rows.len() as u16;
        self.geometry.get().cell_at(position, self.replica.cols.max(self.grid.0), rows.max(1))
    }

    fn position(&self, position: gpui::Point<Pixels>) -> Pos {
        let (col, row) = self.cell(position);
        Pos { row: self.replica.screen.scrollback.offset + row as u64, col }
    }

    fn row_at(&self, pos: Pos) -> Option<&[molf_proto::Span]> {
        let offset = self.replica.screen.scrollback.offset;
        pos.row.checked_sub(offset).and_then(|index| self.replica.screen.rows.get(index as usize)).map(Vec::as_slice)
    }

    /// Whether this click belongs to the program: it asked for the mouse, and
    /// the person is not holding shift to keep it (T5).
    fn for_program(&self, shift: bool) -> bool {
        self.mouse_mode && !shift && self.running()
    }

    fn report_mouse(&self, kind: MouseKind, button: WireButton, modifiers: &gpui::Modifiers, position: gpui::Point<Pixels>, cx: &App) {
        let geometry = self.geometry.get();
        let (x, y) = geometry.local(position);
        self.send(
            InputEvent::Mouse(MouseInput {
                kind,
                button,
                mods: keys::modifiers(modifiers),
                x,
                y,
                cell_width: f32::from(geometry.cell_width),
                cell_height: f32::from(geometry.line_height),
            }),
            cx,
        );
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let button = match event.button {
            MouseButton::Left => WireButton::Left,
            MouseButton::Middle => WireButton::Middle,
            MouseButton::Right => WireButton::Right,
            _ => return,
        };
        if self.for_program(event.modifiers.shift) {
            return self.report_mouse(MouseKind::Press, button, &event.modifiers, event.position, cx);
        }
        match event.button {
            MouseButton::Left => {
                let (col, row) = self.cell(event.position);
                // With the modifier, a click on a link opens it; without, a
                // click is a selection (T9).
                if event.modifiers.secondary()
                    && let Some(link) = self.replica.screen.rows.get(row as usize).and_then(|r| links::link_at(r, col))
                {
                    cx.open_url(&link.url);
                    return;
                }
                let at = self.position(event.position);
                let cols = self.replica.cols.max(self.grid.0);
                if event.modifiers.shift
                    && let Some(selection) = self.selection.as_mut()
                {
                    let row = pos_row(&self.replica, at);
                    selection.extend(at, row.as_deref(), cols);
                } else {
                    let granularity = match event.click_count {
                        2 => Granularity::Word,
                        n if n >= 3 => Granularity::Line,
                        _ => Granularity::Cell,
                    };
                    self.selection = Some(Selection::start(at, granularity, self.row_at(at), cols));
                }
                self.selecting = true;
                cx.notify();
            }
            MouseButton::Middle => {
                #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                if self.look.primary_selection
                    && let Some(text) = cx.read_from_primary().and_then(|item| item.text())
                {
                    self.paste_text(text, window, cx);
                }
            }
            _ => {}
        }
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.for_program(event.modifiers.shift) {
            let button = match event.pressed_button {
                Some(MouseButton::Left) => WireButton::Left,
                Some(MouseButton::Middle) => WireButton::Middle,
                Some(MouseButton::Right) => WireButton::Right,
                _ => WireButton::None,
            };
            return self.report_mouse(MouseKind::Motion, button, &event.modifiers, event.position, cx);
        }
        if self.selecting && event.pressed_button == Some(MouseButton::Left) {
            let at = self.position(event.position);
            let cols = self.replica.cols.max(self.grid.0);
            let row = pos_row(&self.replica, at);
            if let Some(selection) = self.selection.as_mut() {
                selection.extend(at, row.as_deref(), cols);
            }
            cx.notify();
            return;
        }
        self.hover(event.position, event.modifiers.secondary(), cx);
    }

    fn hover(&mut self, position: gpui::Point<Pixels>, modifier: bool, cx: &mut Context<Self>) {
        self.link_modifier = modifier;
        let (col, row) = self.cell(position);
        let link = modifier
            .then(|| self.replica.screen.rows.get(row as usize).and_then(|r| links::link_at(r, col)))
            .flatten()
            .map(|link| (row, link));
        if link != self.hovered_link {
            self.hovered_link = link;
            cx.notify();
        }
    }

    fn on_modifiers_changed(&mut self, event: &ModifiersChangedEvent, window: &mut Window, cx: &mut Context<Self>) {
        let position = window.mouse_position();
        self.hover(position, event.modifiers.secondary(), cx);
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.for_program(event.modifiers.shift) {
            let button = match event.button {
                MouseButton::Left => WireButton::Left,
                MouseButton::Middle => WireButton::Middle,
                MouseButton::Right => WireButton::Right,
                _ => return,
            };
            return self.report_mouse(MouseKind::Release, button, &event.modifiers, event.position, cx);
        }
        if self.selecting {
            self.selecting = false;
            if self.selection.as_ref().is_some_and(Selection::is_empty) {
                self.selection = None;
            }
            self.primary_from_selection(cx);
            cx.notify();
        }
    }

    /// The wheel moves the daemon's viewport (T7). A trackpad's fractions are
    /// kept until they add up to a row rather than rounded away.
    fn on_scroll(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let line_height = f32::from(self.geometry.get().line_height).max(1.0);
        let rows = match event.delta {
            ScrollDelta::Lines(delta) => delta.y * WHEEL_ROWS,
            ScrollDelta::Pixels(delta) => f32::from(delta.y) / line_height,
        };
        if self.for_program(event.modifiers.shift) {
            let button = if rows > 0.0 { WireButton::WheelUp } else { WireButton::WheelDown };
            return self.report_mouse(MouseKind::Press, button, &event.modifiers, event.position, cx);
        }
        self.scroll_debt += rows;
        let whole = self.scroll_debt.trunc();
        if whole == 0.0 {
            return;
        }
        self.scroll_debt -= whole;
        // Wheel up is positive; up in history is negative rows.
        self.scroll_to(ScrollTo::By { rows: -(whole as i32) }, cx);
    }

    pub fn scroll_to(&mut self, to: ScrollTo, cx: &mut Context<Self>) {
        if let Some(client) = self.client(cx).filter(|_| self.connected) {
            let _ = client.request(Call::Scroll { session: self.session, to });
        }
    }

    fn page(&self) -> i32 {
        (self.grid.1 as i32 - 1).max(1)
    }

    fn on_scroll_page_up(&mut self, _: &ScrollPageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.scroll_to(ScrollTo::By { rows: -self.page() }, cx);
    }
    fn on_scroll_page_down(&mut self, _: &ScrollPageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.scroll_to(ScrollTo::By { rows: self.page() }, cx);
    }
    fn on_scroll_to_top(&mut self, _: &ScrollToTop, _: &mut Window, cx: &mut Context<Self>) {
        self.scroll_to(ScrollTo::Top, cx);
    }
    fn on_scroll_to_bottom(&mut self, _: &ScrollToBottom, _: &mut Window, cx: &mut Context<Self>) {
        self.scroll_to(ScrollTo::Bottom, cx);
    }

    // ------------------------------------------------------------ the scrollbar

    fn thumb(&self) -> Option<(f32, f32)> {
        let bar = self.replica.screen.scrollback;
        if bar.total == 0 || bar.len >= bar.total {
            return None;
        }
        let total = bar.total as f32;
        Some((bar.offset as f32 / total, (bar.len as f32 / total).max(0.04)))
    }

    fn drag_thumb(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let geometry = self.geometry.get();
        let height = f32::from(geometry.size.height).max(1.0);
        let Some((_, length)) = self.thumb() else { return };
        let grab = self.thumb_grab.unwrap_or(0.5);
        let fraction = ((f32::from(y - geometry.origin.y) / height) - grab * length).clamp(0.0, 1.0 - length);
        let bar = self.replica.screen.scrollback;
        let row = (fraction / (1.0 - length).max(f32::EPSILON) * (bar.total - bar.len) as f32).round() as u64;
        self.scroll_to(ScrollTo::Row { row }, cx);
    }

    // ------------------------------------------------------------ search (T8)

    fn on_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_none() {
            let field = cx.new(|cx| InputState::new(window, cx).placeholder(t!("search-placeholder")));
            let subscription = cx.subscribe_in(&field, window, |this, _, event: &FieldEvent, _, cx| match event {
                FieldEvent::Change => this.search_changed(cx),
                _ => {}
            });
            self.search = Some(Search { field, revision: 0, found: None, current: None, _subscription: subscription });
        }
        if let Some(search) = &self.search {
            let handle = search.field.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
        cx.notify();
    }

    fn query(&self, cx: &App) -> String {
        self.search.as_ref().map(|s| s.field.read(cx).value().to_string()).unwrap_or_default()
    }

    fn search_changed(&mut self, cx: &mut Context<Self>) {
        self.search_step(SearchDirection::Backward, cx);
    }

    fn search_step(&mut self, direction: SearchDirection, cx: &mut Context<Self>) {
        let query = self.query(cx);
        let Some(search) = self.search.as_mut() else { return };
        search.revision += 1;
        search.current = None;
        if query.is_empty() {
            search.found = None;
            cx.notify();
            return;
        }
        let revision = search.revision;
        let Some(client) = self.client(cx) else { return };
        let reply = client.request(Call::Search {
            session: self.session,
            incarnation: self.info.incarnation,
            query,
            query_revision: revision,
            direction,
        });
        cx.spawn(async move |this, cx| {
            let result = reply.await;
            let _ = this.update(cx, |view, cx| {
                let Some(search) = view.search.as_mut() else { return };
                // An answer to a query that has been replaced since scrolls
                // nothing and highlights nothing (T8).
                let Ok(CallResult::Match { query_revision, found }) = result else { return };
                if query_revision != search.revision {
                    return;
                }
                search.found = Some(found.is_some());
                search.current = found.map(|m| (m.row, m.col, m.len));
                cx.notify();
            });
        })
        .detach();
    }

    fn on_find_next(&mut self, _: &FindNext, _: &mut Window, cx: &mut Context<Self>) {
        self.search_step(SearchDirection::Forward, cx);
    }
    fn on_find_previous(&mut self, _: &FindPrevious, _: &mut Window, cx: &mut Context<Self>) {
        self.search_step(SearchDirection::Backward, cx);
    }

    fn on_close_search(&mut self, _: &CloseSearch, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.take().is_some() {
            if let Some(client) = self.client(cx) {
                let _ = client.request(Call::SearchClose { session: self.session });
            }
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// Every occurrence of the query in the visible rows, found on the copy.
    fn visible_matches(&self, cx: &App) -> Vec<(u16, u16, u16)> {
        let query = self.query(cx).to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        let needle: Vec<char> = query.chars().collect();
        let mut out = Vec::new();
        for (row_index, row) in self.replica.screen.rows.iter().enumerate() {
            let cells = grid::cells(row);
            let lowered: Vec<char> = cells.iter().map(|c| c.ch.to_lowercase().next().unwrap_or(c.ch)).collect();
            let mut at = 0;
            while at + needle.len() <= lowered.len() {
                if lowered[at..at + needle.len()] == needle[..] {
                    let (first, last) = (&cells[at], &cells[at + needle.len() - 1]);
                    out.push((row_index as u16, first.col, last.col + last.width as u16 - first.col));
                    at += needle.len();
                } else {
                    at += 1;
                }
            }
        }
        out
    }

    fn snapshot(&self, window: &Window, cx: &App) -> Snapshot {
        let screen = &self.replica.screen;
        let theme = cx.theme();
        let setting = match self.look.cursor.as_str() {
            "bar" => CursorShape::Bar,
            "underline" => CursorShape::Underline,
            _ => CursorShape::Block,
        };
        Snapshot {
            rows: screen.rows.clone(),
            cursor: screen.cursor.filter(|_| self.running() && screen.scrollback.at_bottom()),
            cursor_shape: CursorShape::resolve(screen.cursor_shape, setting),
            fg: screen.fg,
            bg: screen.bg,
            offset: screen.scrollback.offset,
            cols: self.replica.cols,
            selection: self.selection.clone(),
            matches: self.visible_matches(cx),
            current_match: self.search.as_ref().and_then(|s| s.current),
            hovered_link: self.hovered_link.clone(),
            font_family: SharedString::from(self.look.font_family.clone()),
            font_size: self.look.font_size,
            focused: self.focus.is_focused(window) && window.is_window_active(),
            selection_color: theme.selection,
            match_color: theme.warning.opacity(0.35),
            current_match_color: theme.warning.opacity(0.7),
        }
    }
}

fn pos_row(replica: &ScreenReplica, at: Pos) -> Option<Vec<molf_proto::Span>> {
    at.row.checked_sub(replica.screen.scrollback.offset).and_then(|i| replica.screen.rows.get(i as usize)).cloned()
}

/// IME (T4): composition lives here and nowhere else; committed text goes out
/// once, as text, never doubled by the physical key that produced it.
impl EntityInputHandler for TerminalView {
    fn text_for_range(&mut self, _: Range<usize>, _: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        None
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: 0..0, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|text| 0..text.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        if !text.is_empty() {
            self.send(InputEvent::Text { text: text.to_string() }, cx);
            cx.emit(TerminalEvent::Typed);
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(&mut self, _: Option<Range<usize>>, new_text: &str, _: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = (!new_text.is_empty()).then(|| new_text.to_string());
        cx.notify();
    }

    fn bounds_for_range(&mut self, _: Range<usize>, element_bounds: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        // Where the IME's candidate window goes: at the cursor.
        let geometry = self.geometry.get();
        let (x, y) = self.replica.screen.cursor.unwrap_or((0, 0));
        Some(Bounds::new(
            gpui::point(
                element_bounds.origin.x + geometry.cell_width * x as f32,
                element_bounds.origin.y + geometry.line_height * y as f32,
            ),
            gpui::size(geometry.cell_width, geometry.line_height),
        ))
    }

    fn character_index_for_point(&mut self, _: gpui::Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let handle = window.window_handle();
        if self.focus_events.as_ref().is_none_or(|(w, _)| *w != handle) {
            let focus_in = cx.on_focus_in(&self.focus, window, |this, _, cx| this.focus_changed(true, cx));
            let focus_out = cx.on_focus_out(&self.focus, window, |this, _, _, cx| this.focus_changed(false, cx));
            self.focus_events = Some((handle, [focus_in, focus_out]));
        }
        // A tab shown for the first time gets the keyboard before its first
        // frame, and so before the subscriptions above exist: the state is
        // read here as well, not only heard about.
        self.note_focus(self.focus.is_focused(window), cx);
        let theme = cx.theme();
        let (muted, border, bar_color, warning) = (theme.muted_foreground, theme.border, theme.scrollbar_thumb, theme.warning);
        let snapshot = self.snapshot(window, cx);
        let thumb = self.thumb();
        let geometry = self.geometry.clone();
        let element = TerminalElement::new(cx.entity(), self.focus.clone(), snapshot, geometry);

        // The rows as text, for the accessibility tree: a screen reader and a
        // live test see what is on screen, not an empty pane (TS5).
        let spoken: String = self
            .replica
            .screen
            .rows
            .iter()
            .map(|row| grid::text(row).trim_end().to_string())
            .collect::<Vec<_>>()
            .join("\n");

        let search_bar = self.search.as_ref().map(|search| {
            let status = match search.found {
                Some(false) => Some(t!("search-no-match")),
                _ => None,
            };
            h_flex()
                .key_context("SearchBar")
                .on_action(cx.listener(Self::on_find_next))
                .on_action(cx.listener(Self::on_find_previous))
                .on_action(cx.listener(Self::on_close_search))
                .w_full()
                .gap(px(6.))
                .p(px(4.))
                .border_b_1()
                .border_color(border)
                .items_center()
                .child(div().flex_1().child(Input::new(&search.field).small()))
                .when_some(status, |el, text| el.child(div().text_xs().text_color(muted).child(SharedString::from(text))))
                .child(
                    Button::new("search-close")
                        .icon(IconName::Close)
                        .ghost()
                        .xsmall()
                        .tooltip(t!("search-close"))
                        .on_click(cx.listener(|this, _, window, cx| this.on_close_search(&CloseSearch, window, cx))),
                )
        });

        // Codes to sentences here, where the words are chosen (L5 in the
        // archive); the daemon sends states, not text.
        let overlay = match (&self.info.lifecycle, self.connected) {
            (_, false) => Some((t!("session-not-connected"), false)),
            (Lifecycle::MissingCwd, _) => Some((t!("session-folder-unavailable", path = self.info.cwd.display()), true)),
            (Lifecycle::Failed { .. }, _) => Some((t!("session-failed"), false)),
            _ => None,
        };
        let history_lost = self.info.history_lost && self.info.lifecycle.is_running();

        div()
            .size_full()
            .flex()
            .flex_col()
            .border_1()
            .border_color(if self.flash { warning } else { gpui::transparent_black() })
            .children(search_bar)
            .when(history_lost, |el| {
                // Said, not hidden: what was on this screen went with the
                // daemon that held it (DM13).
                el.child(div().px(px(8.)).py(px(2.)).text_xs().text_color(muted).child(SharedString::from(t!("session-history-lost"))))
            })
            .child(
                control(gpui::Role::Terminal, t!("terminal-screen"))
                    .key_context("Terminal")
                    .track_focus(&self.focus)
                    .aria_value(spoken)
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .on_key_down(cx.listener(Self::on_key_down))
                    .on_key_up(cx.listener(Self::on_key_up))
                    .on_modifiers_changed(cx.listener(Self::on_modifiers_changed))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
                    .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down))
                    .on_mouse_move(cx.listener(Self::on_mouse_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_mouse_up))
                    .on_mouse_up(MouseButton::Right, cx.listener(Self::on_mouse_up))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .on_scroll_wheel(cx.listener(Self::on_scroll))
                    .on_action(cx.listener(Self::on_send_keystroke))
                    .on_action(cx.listener(Self::on_copy))
                    .on_action(cx.listener(Self::on_paste))
                    .on_action(cx.listener(Self::on_find))
                    .on_action(cx.listener(Self::on_find_next))
                    .on_action(cx.listener(Self::on_find_previous))
                    .on_action(cx.listener(Self::on_close_search))
                    .on_action(cx.listener(Self::on_scroll_page_up))
                    .on_action(cx.listener(Self::on_scroll_page_down))
                    .on_action(cx.listener(Self::on_scroll_to_top))
                    .on_action(cx.listener(Self::on_scroll_to_bottom))
                    .child(element)
                    .when_some(thumb, |el, (start, length)| {
                        // The bar's position and length come from the delta;
                        // dragging it is a call, like every other scroll (T7).
                        el.child(
                            div()
                                .id("scrollbar")
                                .absolute()
                                .top_0()
                                .right_0()
                                .bottom_0()
                                .w(px(10.))
                                .on_mouse_down(MouseButton::Left, cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                    let geometry = this.geometry.get();
                                    let height = f32::from(geometry.size.height).max(1.0);
                                    let at = f32::from(event.position.y - geometry.origin.y) / height;
                                    let inside = at >= start && at <= start + length;
                                    this.thumb_grab = Some(if inside { (at - start) / length } else { 0.5 });
                                    this.drag_thumb(event.position.y, cx);
                                    cx.stop_propagation();
                                }))
                                .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                                    if this.thumb_grab.is_some() && event.pressed_button == Some(MouseButton::Left) {
                                        this.drag_thumb(event.position.y, cx);
                                        cx.stop_propagation();
                                    }
                                }))
                                .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.thumb_grab = None))
                                .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.thumb_grab = None))
                                .child(
                                    div()
                                        .absolute()
                                        .right(px(2.))
                                        .w(px(6.))
                                        .top(gpui::relative(start))
                                        .h(gpui::relative(length))
                                        .rounded(px(3.))
                                        .bg(bar_color),
                                ),
                        )
                    }),
            )
            .when_some(overlay, |el, (text, missing)| {
                let connected = self.connected;
                el.child(
                    h_flex()
                        .w_full()
                        .gap(px(8.))
                        .px(px(8.))
                        .py(px(4.))
                        .border_t_1()
                        .border_color(border)
                        .items_center()
                        .text_sm()
                        .text_color(muted)
                        .child(SharedString::from(text))
                        .when(connected && !self.info.lifecycle.is_running(), |el| {
                            el.child(
                                Button::new("retry")
                                    .label(t!("session-retry"))
                                    .small()
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(TerminalEvent::Retry))),
                            )
                        })
                        .when(connected && missing, |el| {
                            el.child(
                                Button::new("choose-folder")
                                    .label(t!("session-choose-folder"))
                                    .small()
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(TerminalEvent::ChooseFolder))),
                            )
                        }),
                )
            })
    }
}
