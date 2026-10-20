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
    ActiveTheme as _, IconName, Selectable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::DialogFooter,
    h_flex,
    input::{Input, InputEvent as FieldEvent, InputState},
    menu::ContextMenuExt as _,
};
use gpui_kit::{
    App, Bounds, ClipboardItem, Context, EntityInputHandler, FocusHandle, Focusable, KeyDownEvent, KeyUpEvent,
    ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollDelta,
    ScrollWheelEvent, SharedString, Subscription, UTF16Selection, Window, div, prelude::*,
};
use molf_client::{
    Client, ScreenReplica, Scroller, View as ScrollView, grid,
    links::{self, Found, Target},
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
use molf_settings::Edit;

mod files;
mod find;
mod ime;
mod mouse;

use find::{Matches, Search};

use crate::{
    gui::{
        ask::{DontAsk, selected},
        chat::{
            compose::{Compose, ComposeEvent},
            view::{ChatEvent, ChatView},
        },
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

/// An entry of the terminal's own menu (D405).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::gui) enum MenuItem {
    Copy,
    Paste,
    Publish,
}

/// The end of a bracketed paste (mode 2004).
const PASTE_END: &str = "\x1b[201~";

/// The right click's menu, built when it opens: empty — not shown — while
/// the program has the mouse, so the click stays the program's.
fn terminal_menu(
    view: &gpui_kit::WeakEntity<TerminalView>,
    menu: gpui_kit::component::menu::PopupMenu,
    window: &mut Window,
    cx: &mut Context<gpui_kit::component::menu::PopupMenu>,
) -> gpui_kit::component::menu::PopupMenu {
    use gpui_kit::component::menu::PopupMenuItem;
    let Some(view) = view.upgrade() else { return menu };
    let (items, selected) = {
        let terminal = view.read(cx);
        (terminal.menu_items(window.modifiers().shift, cx), terminal.has_selection())
    };
    items.into_iter().fold(menu, |menu, item| {
        let view = view.clone();
        let entry = match item {
            MenuItem::Copy => PopupMenuItem::new(t!("terminal-menu-copy"))
                .disabled(!selected)
                .on_click(move |_, _, cx| view.update(cx, |view, cx| view.copy_selection(cx))),
            MenuItem::Paste => PopupMenuItem::new(t!("terminal-menu-paste"))
                .on_click(move |_, window, cx| view.update(cx, |view, cx| view.paste_clipboard(window, cx))),
            MenuItem::Publish => PopupMenuItem::new(t!("terminal-menu-publish"))
                .disabled(!selected)
                .on_click(move |_, _, cx| view.update(cx, |view, cx| view.publish_selection(cx))),
        };
        menu.item(entry)
    })
}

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
    /// What a click would follow while the modifier is held: an address or
    /// a Markdown file, by absolute row (T8, D449).
    hovered_link: Option<Found>,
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
    /// Buttons whose press went to the program and whose release has not.
    /// Only those are released to it: the terminal hears a release anywhere
    /// in the window (`on_mouse_up_out`), and a click on the sidebar is no
    /// button of the program's.
    held: Vec<WireButton>,
    #[cfg(test)]
    mouse_reports: SharedCell<usize>,
    #[cfg(test)]
    pastes: RefCell<Vec<String>>,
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
    /// The field under the terminal for a whole message (D291), made the
    /// first time it is asked for and kept with what was written in it.
    compose: Option<(gpui_kit::Entity<Compose>, Subscription)>,
    compose_open: bool,
    /// The agent's conversation as a chat (D292), made the first time it is
    /// shown, and whether it is shown in place of the screen.
    chat: Option<(gpui_kit::Entity<ChatView>, Subscription)>,
    chat_shown: bool,
    /// Files dropped or pasted, on their way to another host (D451).
    files: files::Files,
}

impl gpui_kit::EventEmitter<TerminalEvent> for TerminalView {}

/// The keyboard goes where the person writes: into the message field while
/// it is open — the window gives it to whatever this answers when the tab
/// comes to the front — and into the terminal otherwise.
impl Focusable for TerminalView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match (&self.chat, &self.compose) {
            (Some((chat, _)), _) if self.chat_shown => chat.read(cx).field_focus(cx),
            (_, Some((compose, _))) if self.compose_open => compose.focus_handle(cx),
            _ => self.focus.clone(),
        }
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
            held: Vec::new(),
            #[cfg(test)]
            mouse_reports: SharedCell::new(0),
            #[cfg(test)]
            pastes: RefCell::new(Vec::new()),
            search: None,
            matches: None,
            spoken: Rc::new([]),
            flash: false,
            has_focus: false,
            focus_events: None,
            marked: None,
            connected: true,
            compose: None,
            compose_open: false,
            chat: None,
            chat_shown: false,
            files: files::Files::default(),
        }
    }

    /// How many mouse events went to the program: the stand-in daemon of
    /// the tests has no line for input to go down.
    #[cfg(test)]
    pub fn mouse_reports(&self) -> usize {
        self.mouse_reports.get()
    }

    /// The middle of a cell of the screen as it was last drawn, in window
    /// pixels: where a test clicks.
    #[cfg(test)]
    pub fn cell_center(&self, col: u16, row: u16) -> gpui_kit::Point<Pixels> {
        let geometry = self.geometry.get();
        gpui_kit::point(
            geometry.origin.x + geometry.cell_width * (col as f32 + 0.5),
            geometry.origin.y + geometry.line_height * (row as f32 + 0.5),
        )
    }

    /// What a click with the modifier would follow now.
    #[cfg(test)]
    pub fn hovered(&self) -> Option<&Found> {
        self.hovered_link.as_ref()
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
        if let Some((chat, _)) = &self.chat {
            let (state, queued) = agent_state(&self.info);
            chat.update(cx, |chat, cx| chat.set_state(state, queued, cx));
        }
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

    #[cfg(test)]
    pub(in crate::gui) fn look_for_tests(&self) -> &TerminalLook {
        &self.look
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
        if self.hovered_link.as_ref().is_some_and(|found| {
            let (first, last) = found.rows();
            moved || changes.touches(first, last)
        }) {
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
        // The screen is not drawn while the chat shows: it attaches when it
        // is drawn again.
        if connected && !self.chat_shown {
            self.attach(cx);
        }
        if let Some((chat, _)) = &self.chat {
            chat.update(cx, |chat, cx| chat.connection_changed(connected, cx));
        }
        cx.notify();
    }

    /// One `Update::Chat`, for the chat of this session if it has one.
    pub fn apply_chat(
        &mut self,
        reset: bool,
        first: u64,
        items: Vec<molf_proto::ChatItem>,
        live: molf_proto::ChatLive,
        cx: &mut Context<Self>,
    ) {
        if let Some((chat, _)) = &self.chat {
            chat.update(cx, |chat, cx| chat.apply(reset, first, items, live, cx));
        }
    }

    /// The agent can be shown as a chat: Claude Code, heard through its
    /// hooks, says where its transcript is (D292). Whether it did is the
    /// daemon's to know; a run that did not shows an empty chat.
    fn chat_possible(&self) -> bool {
        self.info.agent.as_ref().is_some_and(|agent| agent.name == "claude")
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
        let view = cx.entity().downgrade();
        let host = self.host;
        crate::gui::shell::later(cx, move |shell, _| {
            let call =
                Call::Attach { session, cols, rows, interval_ms: None, observer: false, overscan: overscan(rows) };
            shell.request(host, call, move |_, result, cx| {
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
    /// being shown again attaches anew. The chat lets go too, and is
    /// attached again as the tab is shown.
    pub fn detach(&mut self, cx: &mut Context<Self>) {
        if self.chat_shown
            && let Some((chat, _)) = &self.chat
        {
            chat.update(cx, |chat, cx| chat.detach(cx));
        }
        self.detach_screen(cx);
    }

    fn detach_screen(&mut self, cx: &App) {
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
        #[cfg(test)]
        if self.running() {
            self.note_paste(&event);
        }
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
        self.read_selection(cx, |text, cx| cx.write_to_clipboard(ClipboardItem::new_string(text)));
    }

    /// The selection published through the session's host (D405): its
    /// text read the way a copy reads it.
    fn publish_selection(&mut self, cx: &mut Context<Self>) {
        let host = self.host;
        self.read_selection(cx, move |content, cx| {
            shell::later(cx, move |shell, _| shell.publish(host, molf_proto::PasteSource::Text { content }, None, None))
        });
    }

    fn has_selection(&self) -> bool {
        self.selection.as_ref().is_some_and(|selection| !selection.is_empty())
    }

    /// What the terminal's menu offers (D405): nothing while the program
    /// has the mouse — the right button is its — and Publish only while
    /// the session's host has a paste service connected.
    pub(in crate::gui) fn menu_items(&self, shift: bool, cx: &App) -> Vec<MenuItem> {
        if self.for_program(shift) {
            return Vec::new();
        }
        let mut items = vec![MenuItem::Copy, MenuItem::Paste];
        if shell::shell(cx).read(cx).paste_ready(self.host) {
            items.push(MenuItem::Publish);
        }
        items
    }

    /// The selection's text, whole, handed to `then`.
    fn read_selection(&mut self, cx: &mut Context<Self>, then: impl FnOnce(String, &mut Context<Self>) + 'static) {
        let Some(selection) = self.selection.clone().filter(|s| !s.is_empty()) else { return };
        let client = self.client(cx);
        let Some(client) = client else {
            then(self.selected_on_screen(&selection), cx);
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
                Ok(CallResult::Text { text }) => then(text, cx),
                // The history moved under the selection. Nothing is copied
                // rather than something else, and the person is told why.
                Ok(CallResult::Error(error)) => cx.emit(TerminalEvent::Problem(crate::errors::describe(&error))),
                _ => {}
            });
        })
        .detach();
    }

    fn on_paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        self.paste_clipboard(window, cx);
    }

    /// A paste with line breaks runs commands the moment it lands; with
    /// `terminal.confirm_multiline_paste` it asks first (T5): Cancel or
    /// Paste, Enter is Paste, and "Don't ask again" with Paste turns the
    /// question off — the settings' Terminal page turns it on again (D450).
    /// Not while the program has bracketed paste on: there it runs nothing
    /// (D450). The address is taken now: switching tabs while the question
    /// is open does not redirect it, and a shell that was replaced meanwhile
    /// refuses it. Dictated text comes in this way too (V4).
    pub(in crate::gui) fn paste_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if text.is_empty() || !self.running() {
            return;
        }
        let lines = text.trim_end_matches(['\n', '\r']).lines().count();
        // A program with bracketed paste on — zsh, bash 5.1+ and fish at
        // their prompt, Claude Code's field — gets the paste framed, and a
        // line break inside runs nothing: a question there protects nothing
        // and only trains the click that turns it off everywhere. A shell
        // turns the mode off before the command it runs, so `cat`, a REPL
        // or plain `sh` are still asked about (Ghostty's
        // `clipboard-paste-bracketed-safe`). The mode is the picture's, a
        // frame and the way from the host behind, as the mouse's is (D107).
        // Text holding the end of the frame is asked about anyway, as in
        // Ghostty: the engine blanks it, but nothing honest carries one.
        let framed = self.replica.screen.bracketed_paste && !text.contains(PASTE_END);
        if self.look.confirm_multiline_paste && lines > 1 && !framed {
            let (client, session, incarnation) = (self.client.clone(), self.session, self.info.incarnation);
            let view = cx.entity().downgrade();
            let quiet = DontAsk::default();
            // One answer for the button and for Enter, so that Enter takes
            // the box with it, as it does in the stop questions (D444).
            let paste: Rc<dyn Fn(&mut App)> = Rc::new({
                let quiet = quiet.clone();
                move |cx| {
                    if quiet.ticked() {
                        shell::later(cx, |shell, cx| {
                            shell.edit_settings(vec![Edit::set(&["terminal", "confirm_multiline_paste"], false)], cx)
                        });
                    }
                    if let Some(client) = client.get() {
                        client.input(session, incarnation, InputEvent::Paste { data: text.clone().into_bytes() });
                    }
                    if let Some(view) = view.upgrade() {
                        #[cfg(test)]
                        view.update(cx, |view, _| view.pastes.borrow_mut().push(text.clone()));
                        view.update(cx, |_, cx| cx.emit(TerminalEvent::Typed));
                    }
                }
            });
            window.open_alert_dialog(cx, move |alert, _, _| {
                let (clicked, entered) = (paste.clone(), paste.clone());
                let footer = DialogFooter::new()
                    .child(selected(
                        "paste",
                        "cancel",
                        Button::new("paste-cancel")
                            .label(t!("dialog-cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx))
                            .into_any_element(),
                    ))
                    .child(selected(
                        "paste",
                        "ok",
                        Button::new("paste-ok")
                            .label(t!("paste-confirm-ok"))
                            .primary()
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                clicked(cx);
                            })
                            .into_any_element(),
                    ));
                alert
                    .title(SharedString::from(t!("paste-confirm-title")))
                    .description(SharedString::from(t!("paste-confirm-body", lines = lines)))
                    // A footer of our own leaves the dialog's Enter nothing
                    // but closing: without this it pastes nothing.
                    .on_ok(move |_, _, cx| {
                        entered(cx);
                        true
                    })
                    .child(quiet.render("paste"))
                    .footer(footer)
            });
            return;
        }
        #[cfg(test)]
        self.pastes.borrow_mut().push(text.clone());
        self.send(InputEvent::Paste { data: text.into_bytes() }, cx);
        cx.emit(TerminalEvent::Typed);
    }

    /// What went to the program as pastes, in order: the stand-in daemon of
    /// the tests has no line for input to go down.
    #[cfg(test)]
    pub fn pastes(&self) -> Vec<String> {
        self.pastes.borrow().clone()
    }

    /// `voice::Dictate` (V1). A stop is a stop from whichever terminal it is
    /// pressed in; a start needs a process here to type into.
    fn on_dictate(&mut self, _: &voice_actions::Dictate, _: &mut Window, cx: &mut Context<Self>) {
        let target = self.running().then(|| voice::Target {
            session: key(self.host, self.session),
            incarnation: self.info.incarnation,
            destination: voice::Destination::Terminal(cx.weak_entity()),
        });
        shell::later(cx, move |shell, cx| match target {
            Some(target) => shell.toggle_dictation(target, cx),
            None => shell.stop_dictation(cx),
        });
    }

    /// `terminal::ToggleCompose` (D291): the field under the terminal, and
    /// the keyboard with it; pressed again, both go back.
    fn on_toggle_compose(&mut self, _: &ToggleCompose, window: &mut Window, cx: &mut Context<Self>) {
        let compose = match &self.compose {
            Some((compose, _)) => compose.clone(),
            None => {
                let compose = cx.new(|cx| Compose::new(t!("compose-placeholder").into(), window, cx).closable(true));
                let subscription = cx.subscribe_in(&compose, window, Self::on_compose);
                self.compose = Some((compose.clone(), subscription));
                compose
            }
        };
        self.show_compose(!self.compose_open, &compose, window, cx);
    }

    /// `terminal::ToggleChat` (D292): the agent's conversation in place of
    /// the screen, and the keyboard in its field; pressed again, the screen.
    fn on_toggle_chat(&mut self, _: &ToggleChat, window: &mut Window, cx: &mut Context<Self>) {
        self.show_chat(!self.chat_shown, window, cx);
    }

    fn show_chat(&mut self, shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        if shown == self.chat_shown || (shown && !self.chat_possible()) {
            return;
        }
        if shown {
            let chat = match &self.chat {
                Some((chat, _)) => chat.clone(),
                None => {
                    let (host, session, client) = (self.host, self.session, self.client.clone());
                    let chat = cx.new(|cx| ChatView::new(host, session, client, window, cx));
                    let (state, queued) = agent_state(&self.info);
                    chat.update(cx, |chat, cx| chat.set_state(state, queued, cx));
                    let subscription =
                        cx.subscribe_in(&chat, window, |this, _, event: &ChatEvent, window, cx| match event {
                            ChatEvent::ShowTerminal => this.show_chat(false, window, cx),
                        });
                    self.chat = Some((chat.clone(), subscription));
                    chat
                }
            };
            chat.update(cx, |chat, cx| chat.attach(cx));
            self.chat_shown = true;
            // Screens nobody sees are not worth a link's time.
            self.detach_screen(cx);
            let field = chat.read(cx).field_focus(cx);
            window.focus(&field, cx);
        } else {
            if let Some((chat, _)) = &self.chat {
                chat.update(cx, |chat, cx| chat.detach(cx));
            }
            self.chat_shown = false;
            let handle = Focusable::focus_handle(self, cx);
            window.focus(&handle, cx);
        }
        cx.notify();
    }

    /// Terminal | Chat while the agent can be shown as a chat: over the
    /// screen's top right corner — under the find bar, not over its close
    /// button — or, `floating` off, in the chat's own header, where it
    /// covers no message.
    ///
    /// Floating, it is the switch's to click, not the screen's (D310): the
    /// screen under it hears neither the press nor the release — a program
    /// with the mouse would get a click it never saw the pointer reach — and
    /// only the wheel goes through. What a click on the pane does besides,
    /// bring its group forward, the switch then does itself.
    fn mode_switch(&self, floating: bool, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if !(self.chat_possible() || self.chat_shown) {
            return None;
        }
        let theme = cx.theme();
        let chat = self.chat_shown;
        Some(
            div()
                .debug_selector(|| "mode-switch".to_string())
                .when(floating, |el| {
                    el.absolute().top(rems_from_px(6.)).right(rems_from_px(14.)).block_mouse_except_scroll()
                })
                .flex()
                .gap(rems_from_px(2.))
                .p(rems_from_px(2.))
                .rounded(rems_from_px(8.))
                .bg(theme.popover)
                .border_1()
                .border_color(theme.border)
                .opacity(if chat { 1.0 } else { 0.85 })
                // Each placement its own ids: the copy in the chat's header
                // is another button than the one over the screen, and
                // carries no hover of the one the click just took away.
                .child(
                    Button::new(("mode-terminal", floating as usize))
                        .debug_selector(|| "mode-terminal".to_string())
                        .label(t!("chat-switch-terminal"))
                        .icon(IconName::SquareTerminal)
                        .ghost()
                        .xsmall()
                        .selected(!chat)
                        .when(chat, |button| button.tooltip_with_action(t!("chat-switch-terminal"), &ToggleChat, None))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.show_chat(false, window, cx);
                            this.come_forward(cx);
                        })),
                )
                .child(
                    // Only the way to the other mode says its key: the one
                    // selected is where the person already is, and its
                    // tooltip, raised by the pointer still resting where the
                    // click was, lay over the conversation (D363).
                    Button::new(("mode-chat", floating as usize))
                        .debug_selector(|| "mode-chat".to_string())
                        .label(t!("chat-switch-chat"))
                        .icon(IconName::Bot)
                        .ghost()
                        .xsmall()
                        .selected(chat)
                        .when(!chat, |button| button.tooltip_with_action(t!("chat-switch-chat"), &ToggleChat, None))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.show_chat(true, window, cx);
                            this.come_forward(cx);
                        })),
                )
                // The Changes panel beside it (D300).
                .child(crate::gui::changes::mode_button(key(self.host, self.session), cx)),
        )
    }

    /// This tab's group the active one, as a click anywhere else on the
    /// pane makes it: the keyboard just went into it, and the next layout
    /// change would otherwise give it back to the group the model thinks
    /// is in front.
    fn come_forward(&self, cx: &mut Context<Self>) {
        let session = key(self.host, self.session);
        shell::later(cx, move |shell, cx| {
            if let Some(tab) = shell.model().tab_of(session) {
                drop(shell.apply(cx, |ws| ws.select(tab)));
            }
        });
    }

    /// The field shown or put away, and the keyboard with it.
    fn show_compose(
        &mut self,
        open: bool,
        compose: &gpui_kit::Entity<Compose>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.compose_open = open;
        if self.compose_open {
            let field = compose.read(cx).field_focus(cx);
            window.focus(&field, cx);
        } else {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    fn on_compose(
        &mut self,
        compose: &gpui_kit::Entity<Compose>,
        event: &ComposeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ComposeEvent::Close => self.show_compose(false, compose, window, cx),
            ComposeEvent::Submit(text) => self.submit(text.clone(), compose.downgrade(), cx),
            // What Esc in the terminal is: the agent stops its turn.
            ComposeEvent::Escape => {
                if let Some(escape) = keys::parse("escape") {
                    self.send(InputEvent::Key(escape), cx);
                    cx.emit(TerminalEvent::Typed);
                }
            }
        }
    }

    /// One message, paste and Enter, by the daemon (D291), through the
    /// shell: its answer comes in order with the daemon's news. A refusal is
    /// said, and the text goes back into the field it came from.
    fn submit(&mut self, text: String, compose: gpui_kit::WeakEntity<Compose>, cx: &mut Context<Self>) {
        if !self.running() {
            cx.emit(TerminalEvent::Problem(t!("session-not-connected")));
            return;
        }
        let (host, session, incarnation) = (self.host, self.session, self.info.incarnation);
        cx.emit(TerminalEvent::Typed);
        shell::later(cx, move |shell, _| {
            let call = Call::Submit { session, incarnation, text: text.clone(), attachments: Vec::new() };
            shell.request(host, call, move |shell, result, cx| {
                let CallResult::Error(error) = result else { return };
                shell.fail(host, &error, cx);
                if let Some(compose) = compose.upgrade() {
                    compose.update(cx, |compose, cx| compose.give_back(text, cx));
                }
            });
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
            card: self.look.colors.background,
            opacity: self.look.opacity,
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
        // The chat in place of the screen (D292): the same pane, the same
        // keys to switch back.
        if let Some((chat, _)) = self.chat.as_ref().filter(|_| self.chat_shown) {
            let chat = chat.clone();
            // A tab hidden and shown again let its chat go meanwhile: it
            // attaches on its first frame, as the screen does (DM8).
            if self.running() {
                chat.update(cx, |chat, cx| chat.attach(cx));
            }
            return div()
                .size_full()
                .relative()
                .flex()
                .flex_col()
                .on_action(cx.listener(Self::on_toggle_chat))
                .child(
                    div()
                        .flex_none()
                        .w_full()
                        .flex()
                        .justify_end()
                        .px(rems_from_px(12.))
                        .pt(rems_from_px(6.))
                        .children(self.mode_switch(false, cx)),
                )
                .child(div().flex_1().min_h_0().child(chat))
                .children(self.status_line(cx))
                .into_any_element();
        }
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
        let sending = self.sending_pill(pill.is_some(), cx);
        let element =
            TerminalElement::new(cx.entity(), self.focus.clone(), snapshot, self.geometry.clone(), self.rows.clone());
        // Where a link really goes, shown while it is hovered: the text over
        // an OSC 8 link is the program's to choose and may say anything.
        let target = self.hovered_link.as_ref().map(|found| match &found.target {
            Target::Url(url) | Target::Markdown(url) => SharedString::from(url.clone()),
        });

        let compose = self.compose.as_ref().filter(|_| self.compose_open).map(|(compose, _)| {
            div()
                .flex_none()
                .w_full()
                .px(rems_from_px(8.))
                .pt(rems_from_px(6.))
                .pb(rems_from_px(4.))
                .border_t_1()
                .border_color(border)
                .child(compose.clone())
        });

        div()
            .size_full()
            .flex()
            .flex_col()
            .border_1()
            .rounded(rems_from_px(crate::gui::look::HOVER_RADIUS))
            .border_color(if self.flash { warning } else { gpui_kit::transparent_black() })
            // Here and not on the screen: the field under it has the keyboard
            // when it is open, and the same key puts it away.
            .on_action(cx.listener(Self::on_toggle_compose))
            .on_action(cx.listener(Self::on_toggle_chat))
            .relative()
            .children(self.search_bar(cx))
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
                    .on_drop(cx.listener(Self::on_drop_files))
                    .child(element)
                    .children(pill)
                    .children(sending)
                    // Only says where a link goes: clicks pass through it.
                    .children(target.map(|url| link_target(url, popover, popover_text, border)))
                    .children(thumb.map(|(start, length)| self.scrollbar(start, length, bar_color, cx)))
                    .children(self.mode_switch(true, cx))
                    .context_menu({
                        let view = cx.entity().downgrade();
                        move |menu, window, cx| terminal_menu(&view, menu, window, cx)
                    }),
            )
            .children(compose)
            .children(self.status_line(cx))
            .into_any_element()
    }
}

impl TerminalView {
    /// The line under a terminal with nothing to show from its daemon:
    /// codes to sentences here, where the words are chosen (L5 in the
    /// archive); the daemon sends states, not text. Another host
    /// without a line says what its state says everywhere (D236) — "flof
    /// can't reach …", "flof was stopped on …" — with its action: the person
    /// may not want to wait for the next try (D211).
    fn status_line(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (far, status) = {
            let shell = shell::shell(cx);
            let shell = shell.read(cx);
            (shell.far_name(self.host), shell.status(self.host))
        };
        // What the host's page would offer: start, try again, restart.
        // A restart closes every session there, this one too: one small
        // click under a terminal is not where that is decided. The overlay
        // says so, with the count, and leads to the host's page.
        let action = status.action.filter(|_| far.is_some() && !self.connected);
        let failed = matches!(self.info.lifecycle, Lifecycle::Failed { .. });
        let sentences = overlay(far.is_some(), self.connected, failed, status)?;
        let theme = cx.theme();
        let host = self.host;
        let button = action.map(|action| {
            let button = if action.replaces() {
                Button::new("host-settings")
                    .debug_selector(|| "terminal-host-settings".into())
                    .label(t!("host-settings"))
                    .on_click(move |_, _, cx| {
                        crate::gui::settings::open_on(Some(crate::gui::settings::Section::Host), Some(host), cx)
                    })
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

/// What the chat needs of the session for its toolbar: the agent's state,
/// and whether a queued message goes in at its next turn — the first in
/// the queue, unless its delivery failed: then nothing goes until the
/// person says (D421, D440).
fn agent_state(info: &SessionInfo) -> (Option<molf_proto::AgentState>, bool) {
    let queued = info.queued.first().is_some_and(|message| !message.delivery_failed);
    (info.agent.as_ref().map(|agent| agent.state), queued)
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
    /// host's state says — "flof can't reach …" — not words of its own.
    #[test]
    fn a_far_terminal_without_its_link_says_the_hosts_state() {
        use molf_core::link::{Event, window::Link};

        use crate::gui::host::{reach::Reach, status};
        let mut link = Link::new(Reach::Ssh { destination: "devbox".into() }.policy(None), false);
        link.apply(Event::Start);
        link.apply(Event::Reached(1));
        link.apply(Event::Closed { attempt: 1, intended: false, at: std::time::SystemTime::now() });
        let facts =
            status::Context { name: "devbox", several: true, sessions: &[], daemon_log: std::path::Path::new("/l") };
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
