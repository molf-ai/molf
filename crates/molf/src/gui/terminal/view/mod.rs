//! A terminal tab: the copy of a session's screen and everything a person does
//! to it by hand — typing, selecting, scrolling, searching, following links.
//!
//! The copy is the only truth here (T2). There is no engine and no history in
//! this process: keys go out as events, scrolling and searching are calls, and
//! what comes back is always a screen. What the copy means — its columns,
//! words, links and matches — is answered by `molf_proto::screen`, the same
//! for every client; this view turns events into those questions and the
//! answers into a frame. The mouse and the wheel are `mouse`, search is
//! `find`, input methods `ime`.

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

mod files;
mod find;
mod ime;
mod mouse;

use find::{Matches, Search};

use crate::{
    gui::{
        control::control,
        host::{
            driver::ClientSlot,
            status::{Action, Status},
        },
        look::TerminalLook,
        scale::rems_from_px,
        shell,
        table::{HostId, Key, key},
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

pub enum TerminalEvent {
    /// The person typed into this terminal, which is looking at it (S10).
    Typed,
    /// Do what the session's host's status offers now — try again,
    /// start — not wait for the next retry (D211). Never a restart: that
    /// closes every session there, and is asked on the host's page.
    Reconnect,
    /// Something the daemon refused, as words for the status bar.
    Problem(String),
}

/// How long a panel's size must hold before the daemon hears of it.
const RESIZE_SETTLES: std::time::Duration = std::time::Duration::from_millis(120);

/// How long a tab may stay out of sight before it lets go of its screens
/// (T2a). An agent printing behind another tab cost about 5% of a core in
/// window and daemon together; flipping between two tabs must not attach
/// anew on every flip, so a glance away keeps the screens coming.
const HIDDEN_LETS_GO: std::time::Duration = std::time::Duration::from_secs(5);

pub struct TerminalView {
    /// Whose daemon the session is on: the link its calls go down.
    host: HostId,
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
    /// Its tab is the selected one of its group (T2a). Out of sight it
    /// attaches for nobody, and lets go after `HIDDEN_LETS_GO`.
    on_view: bool,
    letting_go: Option<gpui_kit::Task<()>>,
    /// How many times it let go for being out of sight: the stand-in daemon
    /// of the tests has no socket to hear the `Detach` on.
    #[cfg(test)]
    pub(crate) let_go: u32,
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
    /// Files on their way to the session's computer (D315).
    sending: Option<files::Sending>,
    /// Every paste sent, for the tests: their stand-in daemon has no
    /// connection to hear it on.
    #[cfg(test)]
    pub(crate) pasted: RefCell<Vec<String>>,
}

impl gpui_kit::EventEmitter<TerminalEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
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
        host: HostId,
        client: ClientSlot,
        info: SessionInfo,
        look: TerminalLook,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            host,
            client,
            session: info.id,
            grid: (info.cols, info.rows),
            info,
            replica: ScreenReplica::default(),
            screen: 0,
            attached: false,
            attaching: false,
            on_view: true,
            letting_go: None,
            #[cfg(test)]
            let_go: 0,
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
            sending: None,
            #[cfg(test)]
            pasted: RefCell::default(),
        }
    }

    fn client(&self, _: &App) -> Option<Arc<Client>> {
        self.client.get()
    }

    /// The session and the process behind this view right now: what a
    /// result that took its time checks before landing (V2).
    pub fn address(&self) -> (Key, u32) {
        (key(self.host, self.session), self.info.incarnation)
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
        if self.attaching || !self.on_view || !self.connected || self.client(cx).is_none() {
            return;
        }
        self.attaching = true;
        let (session, (cols, rows)) = (self.session, self.grid);
        let view = cx.entity().downgrade();
        let host = self.host;
        crate::gui::shell::later(cx, move |shell, _| {
            let call =
                Call::Attach { session, cols, rows, interval_ms: None, observer: false, overscan: overscan(rows) };
            shell.request(host, call, move |_, result, cx| {
                let Some(view) = view.upgrade() else { return };
                view.update(cx, |view, cx| view.attached_with(result, (cols, rows), cx));
            });
        });
    }

    /// `asked` is the size the `Attach` carried: the daemon gave the pty
    /// that size, whatever `info` still says.
    fn attached_with(&mut self, result: CallResult, asked: (u16, u16), cx: &mut Context<Self>) {
        self.attaching = false;
        if let CallResult::Screen { screen } = result {
            self.replica = ScreenReplica { overscan: overscan(self.grid.1), ..ScreenReplica::default() };
            self.scroller.release();
            // A full screen always applies to an empty copy.
            let _ = self.replica.apply(&screen);
            self.history_changed(self.replica.screen.history_revision);
            self.screen_changed();
            self.attached = true;
            // The panel may have been resized while the call was out. Measured
            // against what the call asked, not against `info`: after a lost
            // connection the line under the terminal shrinks the panel, the
            // attach goes out with the smaller size, the line goes away and
            // the panel grows back to the size `info` remembers — compared
            // with `info` nothing differed, and the pty stayed four rows
            // short until the next resize (headless sway, 2026-10-22).
            if asked != self.grid {
                self.resize(cx);
            }
        }
        cx.notify();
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

    /// Whether its tab is on screen (T2a). Out of sight, the screens stop
    /// after a while; back in sight before that, nothing happened at all.
    /// Back after it, the last picture is drawn at once and its first frame
    /// attaches: the answer replaces it a round trip later.
    pub fn set_on_view(&mut self, on_view: bool, cx: &mut Context<Self>) {
        if on_view == self.on_view {
            return;
        }
        self.on_view = on_view;
        if on_view {
            self.letting_go = None;
            // Its first frame may have asked already, while it was still
            // out of sight, and been turned away.
            if !self.attached {
                self.attach(cx);
            }
            return;
        }
        self.letting_go = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HIDDEN_LETS_GO).await;
            let _ = this.update(cx, |view, cx| {
                if !view.on_view {
                    view.detach(cx);
                    #[cfg(test)]
                    {
                        view.let_go += 1;
                    }
                }
            });
        }));
    }

    #[cfg(test)]
    pub(crate) fn on_view(&self) -> bool {
        self.on_view
    }

    /// The marks' captions as this frame would draw them, by row of the
    /// picture.
    #[cfg(test)]
    pub(crate) fn captions(&mut self, window: &Window, cx: &App) -> Vec<(u64, String)> {
        let snapshot = self.snapshot(window, cx);
        snapshot
            .marks
            .iter()
            .filter_map(|(row, text)| row.checked_sub(snapshot.offset).map(|row| (row, text.to_string())))
            .collect()
    }

    /// Stop taking screens: the tab is gone or out of sight (T2a). Its first
    /// frame after being shown again attaches anew.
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

    fn send(&self, event: InputEvent, _: &App) {
        #[cfg(test)]
        if let InputEvent::Paste { data } = &event {
            self.pasted.borrow_mut().push(String::from_utf8_lossy(data).into_owned());
        }
        if self.takes_input() {
            self.client.input(self.session, self.info.incarnation, event);
        }
    }

    /// Typing goes somewhere: to the daemon, or held for the next one while
    /// the daemon restarts (DM13–DM20).
    fn takes_input(&self) -> bool {
        self.info.lifecycle.is_running() && (self.connected || self.client.holding())
    }

    /// Whatever no binding claimed goes to the pty — molf-first (K5) in one
    /// line: GPUI matches bindings before this handler is reached.
    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        // While the IME is composing, keys are the IME's.
        if self.marked.is_some() || !self.takes_input() {
            return;
        }
        // A character the layout made with ctrl+alt — AltGr — or a dead
        // key: GPUI on Windows says so, and hands the character to the input
        // handler (`replace_text_in_range`) once the key is let through. Sent
        // as the key it would reach the program as ctrl+alt+q and the `@`
        // would be lost (seen in the live layer with the German layout).
        #[cfg(windows)]
        if event.prefer_character_input {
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
        // Held across a restart like the press was: a program that asked
        // for releases would otherwise see the key stuck down.
        if self.marked.is_none() {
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

    /// Text as text; files copied in a file manager and a picture go to
    /// the session's computer, and their paths in (D315).
    fn on_paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        if self.paste_entries(item.entries(), cx) {
            return;
        }
        let Some(text) = item.text() else { return };
        self.paste_text(text, window, cx);
    }

    /// A paste with line breaks runs commands the moment it lands; with
    /// `terminal.confirm_multiline_paste` it asks first (T5). The address is
    /// taken now: switching tabs while the question is open does not
    /// redirect it, and a shell that was replaced meanwhile refuses it.
    /// Dictated text comes in this way too (V4).
    pub(in crate::gui) fn paste_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if text.is_empty() || !self.takes_input() {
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
                        client.input(session, incarnation, InputEvent::Paste { data: text.clone().into_bytes() });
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
            session: key(self.host, self.session),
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
        // This window's theme, whoever else watches (T11): the screen names
        // its colours, and only the program's own defaults override it. An
        // empty copy before the first screen has none, so a new tab is the
        // theme's background from its first frame, not black.
        let colours = self.look.colors.theme().under(screen.fg, screen.bg);
        Snapshot {
            rows,
            shift: at.fraction,
            cursor,
            colours,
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
            marks: screen
                .marks
                .iter()
                .map(|molf_proto::Mark(row, kind)| (*row, super::mark::caption(kind).into()))
                .collect(),
            mark_color: theme.muted_foreground,
        }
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
        let (border, bar_color, warning, popover, popover_text) =
            (theme.border, theme.scrollbar_thumb, theme.warning, theme.popover, theme.popover_foreground);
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

        div()
            .size_full()
            .flex()
            .flex_col()
            .border_1()
            .border_color(if self.flash { warning } else { gpui_kit::transparent_black() })
            .children(self.search_bar(cx))
            .child(
                control(gpui_kit::Role::Terminal, t!("terminal-screen"))
                    // `dictating` while the microphone is open, in every
                    // terminal as `voice::Dictate` stops it from every one:
                    // Escape discards then, and only then (V5).
                    .key_context(if recording { "Terminal dictating" } else { "Terminal" })
                    .track_focus(&self.focus)
                    .group(files::DROP_GROUP)
                    .on_drop(cx.listener(Self::on_drop_paths))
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
                    .on_action(cx.listener(Self::on_send_file))
                    .child(element)
                    .children(pill)
                    .children(target.map(|url| link_target(url, popover, popover_text, border)))
                    .children(thumb.map(|(start, length)| self.scrollbar(start, length, bar_color, cx)))
                    .child(self.drop_hint(cx)),
            )
            .children(self.sending_strip(cx))
            .children(self.status_line(cx))
    }
}

impl TerminalView {
    /// The line under a terminal with nothing to show from its daemon:
    /// codes to sentences here, where the words are chosen (L5 in the
    /// archive); the daemon sends states, not text. Another host
    /// without a line says what its state says everywhere (D236) — "molf
    /// can't reach …", "molf was stopped on …" — with its action: the person
    /// may not want to wait for the next try (D211).
    fn status_line(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (far, status) = {
            let shell = shell::shell(cx);
            let shell = shell.read(cx);
            (shell.far_name(self.host), shell.status(self.host))
        };
        // What the host's page would offer: start, try again, bring this
        // build — none of which ends a session.
        let action = status.action.filter(|_| far.is_some() && !self.connected);
        let failed = matches!(self.info.lifecycle, Lifecycle::Failed { .. });
        let sentences = overlay(far.is_some(), self.connected, failed, status)?;
        let theme = cx.theme();
        let host = self.host;
        let button = action.map(|action| {
            let button = if matches!(action, molf_core::status::Action::Bring | molf_core::status::Action::Reopen) {
                // Nothing ends: offered here as anywhere.
                Button::new("host-act")
                    .debug_selector(|| "terminal-host-act".into())
                    .label(crate::gui::host::status::label(action))
                    .on_click(move |_, _, cx| shell::later(cx, move |shell, cx| shell.act_on(host, action, cx)))
            } else {
                Button::new("reconnect")
                    .debug_selector(|| "terminal-reconnect".into())
                    .label(crate::gui::host::status::label(action))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(TerminalEvent::Reconnect)))
            };
            button.small()
        });
        Some(
            h_flex()
                .w_full()
                .gap(rems_from_px(8.))
                .px(rems_from_px(8.))
                .py(rems_from_px(4.))
                .border_t_1()
                .border_color(theme.border)
                .items_center()
                .text_sm()
                .text_color(theme.muted_foreground)
                .children(sentences.into_iter().map(SharedString::from))
                .when_some(button, |el, button| el.child(div().flex_1()).child(button)),
        )
    }
}

/// Where a hovered link really goes: the text over an OSC 8 link is the
/// program's to choose and may say anything.
fn link_target(url: SharedString, bg: gpui_kit::Hsla, fg: gpui_kit::Hsla, border: gpui_kit::Hsla) -> impl IntoElement {
    div()
        .absolute()
        .left(rems_from_px(4.))
        .bottom(rems_from_px(4.))
        .max_w(gpui_kit::relative(0.9))
        .px(rems_from_px(6.))
        .py(rems_from_px(2.))
        .rounded(rems_from_px(3.))
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_xs()
        .text_color(fg)
        .truncate()
        .child(url)
}

/// What the line under a terminal says, as sentences shown side by side,
/// each whole — never glued into one. Another host without a link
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
    use super::mouse::{take_whole, wire_button};
    use super::*;

    /// D236: a terminal of another host out of reach says what the
    /// host's state says — "molf can't reach …" — not words of its own.
    #[test]
    fn a_far_terminal_without_its_link_says_the_hosts_state() {
        use molf_core::link::{Event, window::Link};

        use crate::gui::host::{reach::Reach, status};
        let mut link = Link::new(Reach::Ssh { destination: "devbox".into() }.policy(None), false);
        link.apply(Event::Start);
        link.apply(Event::Reached(1));
        link.apply(Event::Closed { attempt: 1, intended: false, at: std::time::SystemTime::now() });
        let facts = status::Context {
            name: "devbox",
            several: true,
            sessions: &[],
            daemon_log: std::path::Path::new("/l"),
            keyring_wait: false,
        };
        let state = status::of(&link, &facts);
        assert_eq!(state.action, Some(Action::Retry));
        let said = overlay(true, false, false, state).unwrap();
        assert_eq!(said, vec![t!("host-cant-reach-title", host = "devbox")]);
        assert_eq!(overlay(false, true, false, status::of(&link, &facts)), None);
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
