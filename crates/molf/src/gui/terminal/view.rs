//! A terminal tab: the copy of a session's screen and everything a person does
//! to it by hand — typing, selecting, scrolling, searching, following links.
//!
//! The copy is the only truth here (T2). There is no engine and no history in
//! this process: keys go out as events, scrolling and searching are calls, and
//! what comes back is always a screen. What the copy means — its columns,
//! words, links and matches — is answered by `molf_proto::screen`, the same
//! for every client; this file turns events into those questions and the
//! answers into a frame.

use std::{
    cell::{Cell as SharedCell, RefCell},
    ops::Range,
    rc::Rc,
    sync::Arc,
};

use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::DialogButtonProps,
    h_flex,
    input::{Input, InputEvent as FieldEvent, InputState},
};
use gpui_kit::{
    App, Bounds, ClipboardItem, Context, EntityInputHandler, FocusHandle, Focusable, KeyDownEvent, KeyUpEvent,
    ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollDelta,
    ScrollWheelEvent, SharedString, Subscription, UTF16Selection, Window, div, prelude::*,
};
use molf_client::{
    Client, ScreenReplica, Scroller, View as ScrollView, grid,
    links::{self, Link},
    overscan,
    search::{self, Match},
    selection::{self, Granularity, Selection, Side},
};
use molf_proto::{
    Call, CallResult, Cell, Cursor, InputEvent, KeyAction, Lifecycle, Line, MouseButton as WireButton, MouseInput,
    MouseKind, Pos, ScreenDelta, ScrollTo, SearchDirection, SessionId, SessionInfo, SessionMeta,
};

use super::{
    element::{Geometry, RowCache, Snapshot, TerminalElement},
    keys,
};
use molf_keymap::actions::{terminal::*, voice as voice_actions};

use crate::{
    gui::{
        computer::{
            link::ClientSlot,
            status::{Action, Status},
        },
        control::control,
        look::TerminalLook,
        scale::rems_from_px,
        shell,
        table::{Computer, Key, key},
        voice,
    },
    t,
};

/// Rows a notch of the wheel moves, the way terminals do.
const WHEEL_ROWS: f32 = 3.0;

/// How long the wheel is quiet before the picture comes to rest on a whole
/// row: longer than the gap between two events of one swipe, momentum
/// included, and short enough not to be seen waiting.
const SETTLE: std::time::Duration = std::time::Duration::from_millis(150);

struct Search {
    field: gpui_kit::Entity<InputState>,
    revision: u64,
    /// `None` until the daemon has answered for the current query.
    found: Option<bool>,
    /// By absolute row, so it stays on its text while the view scrolls.
    current: Option<Match>,
    _subscription: Subscription,
}

/// The visible matches of one query on one screen: found once per delta,
/// not once per frame.
struct Matches {
    query: String,
    screen: u64,
    found: Rc<[Match]>,
}

pub enum TerminalEvent {
    /// The person typed into this terminal, which is looking at it (S10).
    Typed,
    /// Do what the session's computer's status offers now — try again,
    /// start — not wait for the next retry (D211). Never a restart: that
    /// closes every session there, and is asked on the computer's page.
    Reconnect,
    /// Something the daemon refused, as words for the status bar.
    Problem(String),
}

/// How long a panel's size must hold before the daemon hears of it.
const RESIZE_SETTLES: std::time::Duration = std::time::Duration::from_millis(120);

pub struct TerminalView {
    /// Whose daemon the session is on: the line its calls go down.
    computer: Computer,
    /// That line's client, read at every send (`ClientSlot`).
    client: ClientSlot,
    session: SessionId,
    info: SessionInfo,
    replica: ScreenReplica,
    /// Moves with every screen the copy takes in; what is derived from the
    /// screen is kept against it. The replica's generation cannot serve: it
    /// starts again at every attach.
    screen: u64,
    attached: bool,
    attaching: bool,
    /// What the panel asked for; the replica may lag a frame behind (T3).
    grid: (u16, u16),
    geometry: Rc<SharedCell<Geometry>>,
    rows: Rc<RefCell<RowCache>>,
    focus: FocusHandle,
    look: TerminalLook,
    selection: Option<Selection>,
    selecting: bool,
    /// Changes when absolute rows stop meaning what they meant (T6).
    history_revision: u64,
    /// By absolute row.
    hovered_link: Option<(u64, Link)>,
    /// The picture under the trackpad, ahead of the daemon's viewport by
    /// any fraction of a row (T7), and where it was last drawn from.
    scroller: Scroller,
    at: ScrollView,
    /// Brings the picture to rest on a whole row once the wheel is quiet.
    settle: Option<gpui_kit::Task<()>>,
    /// The `Resize` for a panel still changing size, sent once it stops.
    resize_later: Option<gpui_kit::Task<()>>,
    /// Wheel travel not yet worth a notch for a program: a trackpad reports
    /// fractions, and rounding each one away loses slow scrolls entirely.
    wheel_debt: f32,
    thumb_grab: Option<f32>,
    search: Option<Search>,
    matches: Option<Matches>,
    /// The rows as text runs of the accessibility tree (TS5): built per
    /// screen, and only copied into the tree that GPUI rebuilds each frame.
    spoken: Rc<[gpui_kit::accesskit::Node]>,
    /// The pane's frame flashes for a moment on a bell (T10).
    flash: bool,
    /// Whether this terminal has the keyboard, as its focus events said.
    has_focus: bool,
    /// Focus in and out of this terminal, in the window it is drawn in now;
    /// a tab carried to another window subscribes there anew.
    focus_events: Option<(gpui_kit::AnyWindowHandle, [Subscription; 2])>,
    /// IME composition in progress: shown nowhere in history, sent nowhere
    /// until committed (T2).
    marked: Option<String>,
    connected: bool,
}

impl gpui_kit::EventEmitter<TerminalEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The wire's name for a button a person can press on a terminal. The wheel
/// is not here: it arrives as scroll events, not as a button.
fn wire_button(button: MouseButton) -> Option<WireButton> {
    match button {
        MouseButton::Left => Some(WireButton::Left),
        MouseButton::Middle => Some(WireButton::Middle),
        MouseButton::Right => Some(WireButton::Right),
        _ => None,
    }
}

/// Whole steps out of travel that arrives in fractions; the rest is kept for
/// the next event. Zero travel is zero steps, in either direction.
fn take_whole(debt: &mut f32, travel: f32) -> i32 {
    *debt += travel;
    let whole = debt.trunc();
    *debt -= whole;
    whole as i32
}

/// One row of the screen as an accessibility text run. A row that ends a
/// line carries the line break, counted as one character (AccessKit's rule
/// for a hard break). The lengths are what AccessKit indexes by; word starts
/// are left out — optional, and a `u8` each, which a row wider than 255
/// columns would overflow.
fn text_run(text: &str, line_break: bool) -> gpui_kit::accesskit::Node {
    let mut run = gpui_kit::accesskit::Node::new(gpui_kit::Role::TextRun);
    let mut value = String::with_capacity(text.len() + 1);
    value.push_str(text);
    if line_break {
        value.push('\n');
    }
    run.set_character_lengths(value.chars().map(|c| c.len_utf8() as u8).collect::<Vec<_>>());
    run.set_value(value);
    run
}

impl TerminalView {
    pub fn new(
        computer: Computer,
        client: ClientSlot,
        info: SessionInfo,
        look: TerminalLook,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            computer,
            client,
            session: info.id,
            grid: (info.cols, info.rows),
            info,
            replica: ScreenReplica::default(),
            screen: 0,
            attached: false,
            attaching: false,
            geometry: Rc::new(SharedCell::new(Geometry::default())),
            rows: Rc::default(),
            focus: cx.focus_handle(),
            look,
            selection: None,
            selecting: false,
            history_revision: 0,
            hovered_link: None,
            scroller: Scroller::new(),
            at: ScrollView { top: 0, fraction: 0.0 },
            settle: None,
            resize_later: None,
            wheel_debt: 0.0,
            thumb_grab: None,
            search: None,
            matches: None,
            spoken: Rc::new([]),
            flash: false,
            has_focus: false,
            focus_events: None,
            marked: None,
            connected: true,
        }
    }

    fn client(&self, _: &App) -> Option<Arc<Client>> {
        self.client.get()
    }

    /// The session and the process behind this view right now: what a
    /// result that took its time checks before landing (V2).
    pub fn address(&self) -> (Key, u32) {
        (key(self.computer, self.session), self.info.incarnation)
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
            self.attached = false;
            self.attach(cx);
        }
        cx.notify();
    }

    pub fn set_look(&mut self, look: TerminalLook, cx: &mut Context<Self>) {
        self.look = look;
        cx.notify();
    }

    /// A bell flashes the frame; the dot on a tab nobody is looking at is the
    /// shell's to keep, as only it knows who looks (S10, T10).
    pub fn apply_meta(&mut self, meta: &SessionMeta, cx: &mut Context<Self>) {
        if meta.incarnation != 0 && meta.incarnation != self.info.incarnation {
            return;
        }
        if meta.bell && self.look.visual_bell {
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
        let offset = self.replica.screen.scrollback.offset;
        let Ok(changes) = self.replica.apply(delta) else {
            self.attached = false;
            self.attach(cx);
            return;
        };
        self.history_changed(self.replica.screen.history_revision);
        // The selection survives deltas until a row it covers changes (T6):
        // rows that only moved keep their absolute number and their text.
        if let Some(selection) = &self.selection {
            let (first, last) = selection.rows();
            if changes.touches(first, last) {
                self.selection = None;
            }
        }
        // The pointer is over another row now, or the row under it holds
        // other text: the underline and the target would both be stale.
        let moved = self.replica.screen.scrollback.offset != offset;
        if self.hovered_link.as_ref().is_some_and(|(row, _)| moved || changes.touches(*row, *row)) {
            self.hovered_link = None;
        }
        self.screen_changed();
        cx.notify();
    }

    fn screen_changed(&mut self) {
        self.screen += 1;
        let rows = &self.replica.screen.rows;
        self.spoken =
            rows.iter().enumerate().map(|(i, row)| text_run(grid::text(row).trim_end(), i + 1 < rows.len())).collect();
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
    ///
    /// No interval is asked for: the daemon's pump already paces screens at
    /// one frame, and a second throttle here would only add up to a frame of
    /// latency behind it.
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
        let computer = self.computer;
        crate::gui::shell::later(cx, move |shell, _| {
            let call =
                Call::Attach { session, cols, rows, interval_ms: None, observer: false, overscan: overscan(rows) };
            shell.request(computer, call, move |_, result, cx| {
                let Some(view) = view.upgrade() else { return };
                view.update(cx, |view, cx| view.attached_with(result, cx));
            });
        });
    }

    fn attached_with(&mut self, result: CallResult, cx: &mut Context<Self>) {
        self.attaching = false;
        if let CallResult::Screen { screen } = result {
            self.replica = ScreenReplica { overscan: overscan(self.grid.1), ..ScreenReplica::default() };
            self.scroller.release();
            // A full screen always applies to an empty copy.
            let _ = self.replica.apply(&screen);
            self.history_changed(self.replica.screen.history_revision);
            self.screen_changed();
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
        client.send(Call::SetColors {
            session: self.session,
            fg: colors.foreground,
            bg: colors.background,
            palette: Some(colors.palette),
        });
    }

    /// Called by the element with what fits into the panel (T3).
    pub fn fit(&mut self, cols: u16, rows: u16, cx: &mut Context<Self>) {
        if (cols, rows) == self.grid && (self.attached || self.attaching) {
            return;
        }
        self.grid = (cols, rows);
        if !self.attached {
            return self.attach(cx);
        }
        // Once the size has settled, not on every step of a drag: each
        // change of width makes an agent's TUI redraw, and the frame it
        // drew at the old width stays behind in the history — a dragged
        // split edge used to leave a stack of them (research/remote-ssh §4).
        // Meanwhile the frame of the old size is drawn as it is (T3).
        self.resize_later = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RESIZE_SETTLES).await;
            let _ = this.update(cx, |view, cx| {
                if (view.info.cols, view.info.rows) != view.grid {
                    view.resize(cx);
                }
            });
        }));
    }

    fn resize(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client(cx) else { return };
        let (cols, rows) = self.grid;
        self.info.cols = cols;
        self.info.rows = rows;
        // The full screen that answers comes with the new rows around it.
        self.replica.overscan = overscan(rows);
        client.send(Call::Resize { session: self.session, cols, rows, overscan: overscan(rows) });
    }

    /// Stop taking screens: the tab is hidden (DM8). Its first frame after
    /// being shown again attaches anew.
    pub fn detach(&mut self, cx: &App) {
        if !self.attached {
            return;
        }
        if let Some(client) = self.client(cx) {
            client.send(Call::Detach { session: self.session });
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
        true
    }

    // ------------------------------------------------------------ clipboard

    fn selected_on_screen(&self, selection: &Selection) -> String {
        let screen = &self.replica.screen;
        selection::text_from_screen(selection, &screen.rows, screen.scrollback.offset, screen.cols)
    }

    fn on_copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        self.copy_selection(cx);
    }

    /// The selection into the clipboard: `Copy`, and the end of a selection
    /// with `terminal.copy_on_select`.
    fn copy_selection(&mut self, cx: &mut Context<Self>) {
        let Some(selection) = self.selection.clone().filter(|s| !s.is_empty()) else { return };
        let client = self.client(cx);
        let Some(client) = client else {
            cx.write_to_clipboard(ClipboardItem::new_string(self.selected_on_screen(&selection)));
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
    /// Dictated text comes in this way too (V4).
    pub(in crate::gui) fn paste_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if text.is_empty() || !self.running() {
            return;
        }
        let lines = text.trim_end_matches(['\n', '\r']).lines().count();
        if self.look.confirm_multiline_paste && lines > 1 {
            let (client, session, incarnation) = (self.client.clone(), self.session, self.info.incarnation);
            let view = cx.entity().downgrade();
            window.open_alert_dialog(cx, move |alert, _, _| {
                let (text, view, client) = (text.clone(), view.clone(), client.clone());
                alert
                    .confirm()
                    .title(SharedString::from(t!("paste-confirm-title")))
                    .description(SharedString::from(t!("paste-confirm-body", lines = lines)))
                    .button_props(
                        DialogButtonProps::default()
                            .show_cancel(true)
                            .ok_text(t!("paste-confirm-ok"))
                            .cancel_text(t!("dialog-cancel")),
                    )
                    .on_ok(move |_, _, cx| {
                        if let Some(client) = client.get() {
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

    /// `voice::Dictate` (V1). A stop is a stop from whichever terminal it is
    /// pressed in; a start needs a process here to type into.
    fn on_dictate(&mut self, _: &voice_actions::Dictate, _: &mut Window, cx: &mut Context<Self>) {
        let target = self.running().then(|| voice::Target {
            session: key(self.computer, self.session),
            incarnation: self.info.incarnation,
            view: cx.weak_entity(),
        });
        shell::later(cx, move |shell, cx| match target {
            Some(target) => shell.toggle_dictation(target, cx),
            None => shell.stop_dictation(cx),
        });
    }

    fn on_cancel_dictation(&mut self, _: &voice_actions::Cancel, _: &mut Window, cx: &mut Context<Self>) {
        shell::later(cx, |shell, cx| shell.cancel_dictation(cx));
    }

    fn primary_from_selection(&self, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if self.look.primary_selection
            && let Some(selection) = self.selection.as_ref().filter(|s| !s.is_empty())
        {
            cx.write_to_primary(ClipboardItem::new_string(self.selected_on_screen(selection)));
        }
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        let _ = cx;
    }

    // ------------------------------------------------------------ the mouse

    fn cols(&self) -> u16 {
        self.replica.screen.cols.max(self.grid.0)
    }

    /// The cell under a window position, in rows of the picture as it is
    /// drawn: from `at.top`, shifted up by the part of it scrolled past.
    fn cell(&self, mut position: gpui_kit::Point<Pixels>) -> Cell {
        let rows = self.replica.screen.rows.len() as u16;
        let geometry = self.geometry.get();
        position.y += geometry.line_height * self.at.fraction;
        geometry.cell_at(position, self.cols(), rows.max(1))
    }

    fn position(&self, position: gpui_kit::Point<Pixels>) -> Pos {
        let cell = self.cell(position);
        Pos { row: self.at.top + cell.row as u64, col: cell.col }
    }

    /// The cell under a window position and the half of it the pointer is
    /// over: what a selection needs to end at the nearest edge.
    fn pointer(&self, position: gpui_kit::Point<Pixels>) -> (Pos, Side) {
        let cell = self.cell(position);
        let at = Pos { row: self.at.top + cell.row as u64, col: cell.col };
        (at, self.geometry.get().side_at(position, cell))
    }

    fn row_at(&self, pos: Pos) -> Option<&Line> {
        self.replica.line_at(pos.row)
    }

    fn link_at(&self, position: gpui_kit::Point<Pixels>, cx: &App) -> Option<(u64, Link)> {
        let at = self.position(position);
        let here = molf_platform::host::name();
        let link = links::link_at(self.row_at(at)?, at.col, here)?;
        self.opens_here(&link.url, cx).then_some((at.row, link))
    }

    /// Whether a link of this session opens on this machine. A `file://`
    /// address is a file of the session's machine: opened here only when
    /// that machine is this one, since a daemon elsewhere writes paths of
    /// its own disk, and whatever lies at the same path here is something
    /// else (T8, spec/remote.md RM7). The session's own computer, never
    /// the one the settings window happens to be about.
    pub fn opens_here(&self, url: &str, cx: &App) -> bool {
        let file = url.get(..7).is_some_and(|scheme| scheme.eq_ignore_ascii_case("file://"));
        !file || crate::gui::shell::shell(cx).read(cx).machine_of(self.computer).host == molf_platform::host::name()
    }

    /// Whether this click belongs to the program: it asked for the mouse, and
    /// the person is not holding shift to keep it (T5).
    fn for_program(&self, shift: bool) -> bool {
        self.replica.screen.mouse && !shift && self.running()
    }

    fn report_mouse(
        &self,
        kind: MouseKind,
        button: WireButton,
        modifiers: &gpui_kit::Modifiers,
        position: gpui_kit::Point<Pixels>,
        cx: &App,
    ) {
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
        let Some(button) = wire_button(event.button) else { return };
        if self.for_program(event.modifiers.shift) {
            return self.report_mouse(MouseKind::Press, button, &event.modifiers, event.position, cx);
        }
        match event.button {
            MouseButton::Left => {
                // With the modifier, a click on a link opens it; without, a
                // click is a selection (T8). Only what `links` allows is a
                // link at all.
                if event.modifiers.secondary()
                    && let Some((_, link)) = self.link_at(event.position, cx)
                {
                    cx.open_url(&link.url);
                    return;
                }
                let (at, side) = self.pointer(event.position);
                let cols = self.cols();
                let row = self.row_at(at).cloned();
                if event.modifiers.shift
                    && let Some(selection) = self.selection.as_mut()
                {
                    selection.extend(at, side, row.as_deref(), cols);
                } else {
                    let granularity = match event.click_count {
                        2 => Granularity::Word,
                        n if n >= 3 => Granularity::Line,
                        _ => Granularity::Cell,
                    };
                    self.selection = Some(Selection::start(at, side, granularity, row.as_deref(), cols));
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
            let button = event.pressed_button.and_then(wire_button).unwrap_or(WireButton::None);
            return self.report_mouse(MouseKind::Motion, button, &event.modifiers, event.position, cx);
        }
        if self.selecting && event.pressed_button == Some(MouseButton::Left) {
            let (at, side) = self.pointer(event.position);
            let cols = self.cols();
            let row = self.row_at(at).cloned();
            if let Some(selection) = self.selection.as_mut() {
                selection.extend(at, side, row.as_deref(), cols);
            }
            cx.notify();
            return;
        }
        self.hover(event.position, event.modifiers.secondary(), cx);
    }

    fn hover(&mut self, position: gpui_kit::Point<Pixels>, modifier: bool, cx: &mut Context<Self>) {
        let link = modifier.then(|| self.link_at(position, cx)).flatten();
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
            let Some(button) = wire_button(event.button) else { return };
            return self.report_mouse(MouseKind::Release, button, &event.modifiers, event.position, cx);
        }
        if self.selecting {
            self.selecting = false;
            if self.selection.as_ref().is_some_and(Selection::is_empty) {
                self.selection = None;
            }
            self.primary_from_selection(cx);
            if self.look.copy_on_select {
                self.copy_selection(cx);
            }
            cx.notify();
        }
    }

    /// The wheel moves the picture (T7), or, while a program has the mouse,
    /// goes to it as wheel buttons. The picture moves by what the trackpad
    /// reports, fractions of a row included, over the rows held around the
    /// viewport, and the daemon's viewport follows it a whole row at a
    /// time; a sideways swipe moves nothing.
    fn on_scroll(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let line_height = f32::from(self.geometry.get().line_height).max(1.0);
        // A notch of a wheel is a line; a trackpad's pixels are worth a notch
        // per row they cover.
        let (notches, rows) = match event.delta {
            ScrollDelta::Lines(delta) => (delta.y, delta.y * WHEEL_ROWS),
            ScrollDelta::Pixels(delta) => (f32::from(delta.y) / line_height, f32::from(delta.y) / line_height),
        };
        if self.for_program(event.modifiers.shift) {
            let whole = take_whole(&mut self.wheel_debt, notches);
            // Up is positive here, and WheelUp for the program.
            let button = if whole > 0 { WireButton::WheelUp } else { WireButton::WheelDown };
            for _ in 0..whole.unsigned_abs() {
                self.report_mouse(MouseKind::Press, button, &event.modifiers, event.position, cx);
            }
            return;
        }
        if rows == 0.0 {
            return;
        }
        // Wheel up is positive; up in history is negative rows.
        let (_, ask) = self.scroller.by(&self.replica, -f64::from(rows));
        self.ask(ask, cx);
        cx.notify();
        // Neither a wheel nor every platform's trackpad says when it has
        // stopped, momentum included; a pause long enough to be one does.
        self.settle = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let _ = this.update(cx, |view, cx| {
                let (_, ask) = view.scroller.settle(&view.replica);
                view.ask(ask, cx);
                cx.notify();
            });
        }));
    }

    fn ask(&self, ask: Option<ScrollTo>, cx: &App) {
        if let (Some(to), Some(client)) = (ask, self.client(cx).filter(|_| self.connected)) {
            client.send(Call::Scroll { session: self.session, to });
        }
    }

    /// A move of the viewport on purpose — a page, the ends, the scrollbar
    /// — is the daemon's to make, and the picture follows it.
    fn scroll_to(&mut self, to: ScrollTo, cx: &mut Context<Self>) {
        self.scroller.release();
        self.settle = None;
        if let Some(client) = self.client(cx).filter(|_| self.connected) {
            client.send(Call::Scroll { session: self.session, to });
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

    // ------------------------------------------------------------ search (T7)

    fn on_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_none() {
            let field = cx.new(|cx| InputState::new(window, cx).placeholder(t!("search-placeholder")));
            let subscription = cx.subscribe_in(&field, window, |this, _, event: &FieldEvent, _, cx| {
                if let FieldEvent::Change = event {
                    this.search_changed(cx);
                }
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

    /// The answer is taken in its place among the screens (`Shell::request`),
    /// and the daemon queues the screen it scrolled to ahead of it: by the
    /// time the match arrives, the copy shows the rows it speaks of, and its
    /// viewport row becomes an absolute one against the right offset.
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
        self.scroller.release();
        let call = Call::Search {
            session: self.session,
            incarnation: self.info.incarnation,
            query,
            query_revision: revision,
            direction,
        };
        let view = cx.entity().downgrade();
        let computer = self.computer;
        crate::gui::shell::later(cx, move |shell, _| {
            shell.request(computer, call, move |_, result, cx| {
                let Some(view) = view.upgrade() else { return };
                view.update(cx, |view, cx| view.found(result, cx));
            });
        });
    }

    fn found(&mut self, result: CallResult, cx: &mut Context<Self>) {
        let offset = self.replica.screen.scrollback.offset;
        let Some(search) = self.search.as_mut() else { return };
        // An answer to a query that has been replaced since scrolls nothing
        // and highlights nothing (T7).
        let CallResult::Match { query_revision, found } = result else { return };
        if query_revision != search.revision {
            return;
        }
        search.found = Some(found.is_some());
        search.current = found.map(|m| Match { row: offset + m.row as u64, col: m.col, len: m.len });
        cx.notify();
    }

    fn on_find_next(&mut self, _: &FindNext, _: &mut Window, cx: &mut Context<Self>) {
        self.search_step(SearchDirection::Forward, cx);
    }
    fn on_find_previous(&mut self, _: &FindPrevious, _: &mut Window, cx: &mut Context<Self>) {
        self.search_step(SearchDirection::Backward, cx);
    }

    fn on_close_search(&mut self, _: &CloseSearch, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.take().is_some() {
            self.matches = None;
            if let Some(client) = self.client(cx) {
                client.send(Call::SearchClose { session: self.session });
            }
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// Every occurrence of the query on the visible rows, found once per
    /// query and screen.
    fn visible_matches(&mut self, cx: &App) -> Rc<[Match]> {
        let query = self.query(cx);
        if query.is_empty() {
            return Rc::from([]);
        }
        if let Some(cached) = self.matches.as_ref().filter(|m| m.query == query && m.screen == self.screen) {
            return cached.found.clone();
        }
        let screen = &self.replica.screen;
        let found: Rc<[Match]> = search::visible_matches(&screen.rows, screen.scrollback.offset, &query).into();
        self.matches = Some(Matches { query, screen: self.screen, found: found.clone() });
        found
    }

    fn snapshot(&mut self, window: &Window, cx: &App) -> Snapshot {
        let matches = self.visible_matches(cx);
        self.at = self.scroller.view(&self.replica);
        let at = self.at;
        let screen = &self.replica.screen;
        let theme = cx.theme();
        let cursor = match screen.cursor {
            Cursor::Shown { at: cell, shape, .. } if self.running() && screen.scrollback.at_bottom() => {
                // In rows of the picture, which starts at `at.top`.
                let row = (screen.scrollback.offset + cell.row as u64).checked_sub(at.top);
                // The program's DECSCUSR wins; without one, the setting (T13).
                row.map(|row| (Cell { col: cell.col, row: row as u16 }, shape.unwrap_or(self.look.cursor)))
            }
            _ => None,
        };
        // One row more than the screen: the picture shifted by a fraction
        // shows part of the next one at the bottom.
        let empty: Line = Arc::from([]);
        let rows = (0..=screen.rows.len() as u64)
            .map(|i| self.replica.line_at(at.top + i).cloned().unwrap_or_else(|| empty.clone()))
            .collect();
        // Until the first screen lands the copy is empty and its colours are
        // zeros: a new tab flashed black for the length of a round trip. The
        // look's colours are the ones `attach` sends ahead of the screen, so
        // the first screen arrives painted in exactly them.
        let (fg, bg) = if screen.rows.is_empty() {
            (self.look.colors.foreground, self.look.colors.background)
        } else {
            (screen.fg, screen.bg)
        };
        Snapshot {
            rows,
            shift: at.fraction,
            cursor,
            fg,
            bg,
            offset: at.top,
            cols: screen.cols,
            grid: self.grid,
            fitted: self.attached || self.attaching,
            selection: self.selection.clone(),
            matches,
            current_match: self.search.as_ref().and_then(|s| s.current),
            hovered_link: self.hovered_link.clone(),
            font_family: self.look.font_family.clone(),
            font_size: self.look.font_size,
            focused: self.focus.is_focused(window) && window.is_window_active(),
            cursor_color: None,
            selection_color: theme.selection,
            match_color: theme.warning.opacity(0.35),
            current_match_color: theme.warning.opacity(0.7),
        }
    }
}

/// IME (T4): composition lives here and nowhere else; committed text goes out
/// once, as text, never doubled by the physical key that produced it.
impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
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

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        new_text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = (!new_text.is_empty()).then(|| new_text.to_string());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // Where the IME's candidate window goes: at the cursor.
        let geometry = self.geometry.get();
        let at = self.replica.screen.cursor.at().unwrap_or_default();
        Some(Bounds::new(
            gpui_kit::point(
                element_bounds.origin.x + geometry.cell_width * at.col as f32,
                element_bounds.origin.y + geometry.line_height * at.row as f32,
            ),
            gpui_kit::size(geometry.cell_width, geometry.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _: gpui_kit::Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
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
        let (muted, border, bar_color, warning, popover, popover_text) = (
            theme.muted_foreground,
            theme.border,
            theme.scrollbar_thumb,
            theme.warning,
            theme.popover,
            theme.popover_foreground,
        );
        let mut snapshot = self.snapshot(window, cx);
        // Where dictated text will go, while there is some (V5): the pill,
        // and the cursor in the recording colour.
        let (recording, pill) = {
            let me = cx.entity_id();
            let dictation = shell::shell(cx).read(cx).dictation();
            let here = dictation.filter(|dictation| dictation.is_for(me));
            snapshot.cursor_color = here.and_then(|dictation| voice::cursor_color(dictation, cx));
            (
                dictation.is_some_and(|dictation| dictation.is_recording()),
                here.map(|dictation| voice::pill(dictation, cx)),
            )
        };
        let thumb = self.thumb();
        let element =
            TerminalElement::new(cx.entity(), self.focus.clone(), snapshot, self.geometry.clone(), self.rows.clone());
        // Where a link really goes, shown while it is hovered: the text over
        // an OSC 8 link is the program's to choose and may say anything.
        let target = self.hovered_link.as_ref().map(|(_, link)| SharedString::from(link.url.clone()));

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
                .gap(rems_from_px(6.))
                .p(rems_from_px(4.))
                .border_b_1()
                .border_color(border)
                .items_center()
                .child(div().flex_1().child(Input::new(&search.field).small()))
                .when_some(status, |el, text| {
                    el.child(div().text_xs().text_color(muted).child(SharedString::from(text)))
                })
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
        // archive); the daemon sends states, not text. Another computer
        // without a line says what its state says everywhere (D236) —
        // "molf can't reach …", "molf was stopped on …" — with its action:
        // the person may not want to wait for the next try (D211).
        let (far, status) = {
            let shell = super::super::shell::shell(cx);
            let shell = shell.read(cx);
            (shell.far_name(self.computer), shell.status(self.computer))
        };
        // What the computer's page would offer: start, try again, restart.
        // A restart closes every session there, this one too: one small
        // click under a terminal is not where that is decided. The overlay
        // says so, with the count, and leads to the computer's page.
        let action = status.action.filter(|_| far.is_some());
        let failed = matches!(self.info.lifecycle, Lifecycle::Failed { .. });
        let overlay = overlay(far.is_some(), self.connected, failed, status);

        div()
            .size_full()
            .flex()
            .flex_col()
            .border_1()
            .border_color(if self.flash { warning } else { gpui_kit::transparent_black() })
            .children(search_bar)
            .child(
                control(gpui_kit::Role::Terminal, t!("terminal-screen"))
                    // `dictating` while the microphone is open, in every
                    // terminal as `voice::Dictate` stops it from every one:
                    // Escape discards then, and only then (V5).
                    .key_context(if recording { "Terminal dictating" } else { "Terminal" })
                    .track_focus(&self.focus)
                    // Text runs, not a value: AccessKit's AT-SPI adapter
                    // gives a string value only to a label, and reads the
                    // text of a terminal from its runs alone — which is what
                    // a screen reader asks for.
                    .a11y_synthetic_children({
                        let runs = self.spoken.clone();
                        move |builder| {
                            for (row, run) in runs.iter().enumerate() {
                                let id = builder.synthetic_node_id(row);
                                builder.push_child(id, run.clone());
                            }
                        }
                    })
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
                    .on_action(cx.listener(Self::on_dictate))
                    .on_action(cx.listener(Self::on_cancel_dictation))
                    .child(element)
                    .children(pill)
                    .when_some(target, |el, url| {
                        el.child(
                            div()
                                .absolute()
                                .left(rems_from_px(4.))
                                .bottom(rems_from_px(4.))
                                .max_w(gpui_kit::relative(0.9))
                                .px(rems_from_px(6.))
                                .py(rems_from_px(2.))
                                .rounded(rems_from_px(3.))
                                .bg(popover)
                                .border_1()
                                .border_color(border)
                                .text_xs()
                                .text_color(popover_text)
                                .truncate()
                                .child(url),
                        )
                    })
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
                                .w(rems_from_px(10.))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                        let geometry = this.geometry.get();
                                        let height = f32::from(geometry.size.height).max(1.0);
                                        let at = f32::from(event.position.y - geometry.origin.y) / height;
                                        let inside = at >= start && at <= start + length;
                                        this.thumb_grab = Some(if inside { (at - start) / length } else { 0.5 });
                                        this.drag_thumb(event.position.y, cx);
                                        cx.stop_propagation();
                                    }),
                                )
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
                                        .right(rems_from_px(2.))
                                        .w(rems_from_px(6.))
                                        .top(gpui_kit::relative(start))
                                        .h(gpui_kit::relative(length))
                                        .rounded(rems_from_px(3.))
                                        .bg(bar_color),
                                ),
                        )
                    }),
            )
            .when_some(overlay, |el, sentences| {
                let connected = self.connected;
                el.child(
                    h_flex()
                        .w_full()
                        .gap(rems_from_px(8.))
                        .px(rems_from_px(8.))
                        .py(rems_from_px(4.))
                        .border_t_1()
                        .border_color(border)
                        .items_center()
                        .text_sm()
                        .text_color(muted)
                        .children(sentences.into_iter().map(SharedString::from))
                        .when_some(action.filter(|_| !connected), |el, action| {
                            let computer = self.computer;
                            let button = if action.replaces() {
                                Button::new("computer-settings")
                                    .debug_selector(|| "terminal-computer-settings".into())
                                    .label(t!("computer-settings"))
                                    .on_click(move |_, _, cx| {
                                        crate::gui::settings::open_on(
                                            Some(crate::gui::settings::Section::Computer),
                                            Some(computer),
                                            cx,
                                        )
                                    })
                            } else {
                                Button::new("reconnect")
                                    .debug_selector(|| "terminal-reconnect".into())
                                    .label(crate::gui::computer::status::label(action))
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(TerminalEvent::Reconnect)))
                            };
                            el.child(div().flex_1()).child(button.small())
                        }),
                )
            })
    }
}

/// What the line under a terminal says, as sentences shown side by side,
/// each whole — never glued into one. Another computer without a line
/// says its state's title (D236), and a restart there what it costs.
fn overlay(far: bool, connected: bool, failed: bool, status: Status) -> Option<Vec<String>> {
    match (connected, far) {
        (false, true) => {
            let destructive = status.action.is_some_and(Action::replaces);
            Some(
                std::iter::once(status.title)
                    .chain(destructive.then_some(status.detail).into_iter().flatten())
                    .collect(),
            )
        }
        (false, false) => Some(vec![t!("session-not-connected")]),
        _ if failed => Some(vec![t!("session-failed")]),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D236: a terminal of another computer out of reach says what the
    /// computer's state says — "molf can't reach …" — not words of its own.
    #[test]
    fn a_far_terminal_without_its_line_says_the_computers_state() {
        use molf_core::line::{Event, window::Line};

        use crate::gui::computer::{origin::Origin, status};
        let mut line = Line::new(Origin::Ssh { host: "devbox".into() }.policy(None), false);
        line.apply(Event::Start);
        line.apply(Event::Reached(1));
        line.apply(Event::Closed { attempt: 1, intended: false, at: std::time::SystemTime::now() });
        let facts =
            status::Context { name: "devbox", several: true, sessions: &[], daemon_log: std::path::Path::new("/l") };
        let state = status::of(&line, &facts);
        assert_eq!(state.action, Some(Action::Retry));
        let said = overlay(true, false, false, state).unwrap();
        assert_eq!(said, vec![t!("computer-cant-reach-title", computer = "devbox")]);
        assert_eq!(overlay(false, true, false, status::of(&line, &facts)), None);
    }

    #[test]
    fn a_row_becomes_a_text_run_measured_in_characters() {
        let run = text_run("ok é", true);
        assert_eq!(run.role(), gpui_kit::Role::TextRun);
        assert_eq!(run.value(), Some("ok é\n"));
        assert_eq!(run.character_lengths(), [1, 1, 1, 2, 1]);
        let last = text_run("", false);
        assert_eq!(last.value(), Some(""));
        assert!(last.character_lengths().is_empty());
    }

    /// A trackpad reports a row in slivers, and a sideways swipe reports no
    /// rows at all: the slivers add up, and nothing is nothing — it used to
    /// reach a program as a wheel-down per event.
    #[test]
    fn travel_in_fractions_becomes_whole_steps_and_none_is_none() {
        let mut debt = 0.0;
        assert_eq!(take_whole(&mut debt, 0.0), 0);
        assert_eq!(take_whole(&mut debt, 0.4), 0);
        assert_eq!(take_whole(&mut debt, 0.4), 0);
        assert_eq!(take_whole(&mut debt, 0.4), 1, "three slivers are a row");
        assert_eq!(take_whole(&mut debt, -0.2), 0);
        assert_eq!(take_whole(&mut debt, -2.5), -2);
    }

    #[test]
    fn only_the_three_buttons_of_a_mouse_are_buttons() {
        assert_eq!(wire_button(MouseButton::Left), Some(WireButton::Left));
        assert_eq!(wire_button(MouseButton::Right), Some(WireButton::Right));
        assert_eq!(wire_button(MouseButton::Navigate(gpui_kit::NavigationDirection::Back)), None);
    }
}
