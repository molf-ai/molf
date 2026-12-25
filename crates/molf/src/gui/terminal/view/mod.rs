//! A terminal tab: the copy of a session's screen and everything a person does
//! to it by hand — typing, selecting, scrolling, searching, following links.
//!
//! The copy is the only truth here. There is no engine and no history in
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
    dialog::DialogFooter,
    h_flex,
    input::{Input, InputEvent as FieldEvent, InputState},
};
use gpui_kit::{
    App, Bounds, ClipboardItem, Context, EntityInputHandler, FocusHandle, Focusable, KeyDownEvent, KeyUpEvent,
    ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollDelta, ScrollEvent,
    SharedString, Subscription, UTF16Selection, Window, div, prelude::*,
};
use molf_client::{
    Client, ScreenReplica, Scroller, View as ScrollView, grid,
    images::{Look, Rank},
    links::{self, Link},
    overscan,
    search::{self, Match},
    selection::{self, Granularity, Selection, Side},
};
use molf_proto::{
    Call, CallResult, Cell, CellPixels, Cursor, InputEvent, KeyAction, Lifecycle, Line, MouseButton as WireButton,
    MouseInput, MouseKind, Placement, Pos, ScreenDelta, ScrollTo, SearchDirection, SessionId, SessionInfo, SessionMeta,
};

use super::{
    element::{Geometry, RowCache, Snapshot, TerminalElement},
    keys,
    picture::{self, Painted, What},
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
        host::driver::ClientSlot,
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
    /// The person typed into this terminal, which is looking at it.
    Typed,
}

/// How long a panel's size must hold before the daemon hears of it.
const RESIZE_SETTLES: std::time::Duration = std::time::Duration::from_millis(120);

/// How long a tab may stay out of sight before it lets go of its screens.
/// An agent printing behind another tab cost about 5% of a core in
/// window and daemon together; flipping between two tabs must not attach
/// anew on every flip, so a glance away keeps the screens coming.
const HIDDEN_LETS_GO: std::time::Duration = std::time::Duration::from_secs(5);

pub struct TerminalView {
    /// Whose daemon the session is on: the link its calls go down.
    host: HostId,
    /// That link's client, read at every send (`ClientSlot`).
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
    /// The grid the last `Attach` asked for and the daemon refused: not
    /// asked again until the panel is another size or the link is made
    /// again. Asked every frame, as a panel neither attached nor
    /// attaching is, a refusal would be a call a frame — each resizing
    /// the pty over there and building a screen to be refused.
    refused_at: Option<(u16, u16)>,
    /// Its tab is the selected one of its group. Out of sight it
    /// attaches for nobody, and lets go after `HIDDEN_LETS_GO`.
    on_view: bool,
    letting_go: Option<gpui_kit::Task<()>>,
    /// How many times it let go for being out of sight: the stand-in daemon
    /// of the tests has no socket to hear the `Detach` on.
    #[cfg(test)]
    pub(crate) let_go: u32,
    /// What the panel asked for; the replica may lag a frame behind.
    grid: (u16, u16),
    /// One cell of the panel in device pixels, from its first
    /// frame on: it goes to the daemon with the grid, and changes without
    /// it when the window moves to a display of another density.
    cell: Option<CellPixels>,
    /// The cell the daemon was last told, as `info` holds the grid it was.
    told_cell: Option<CellPixels>,
    geometry: Rc<SharedCell<Geometry>>,
    rows: Rc<RefCell<RowCache>>,
    focus: FocusHandle,
    look: TerminalLook,
    selection: Option<Selection>,
    /// The buttons pressed on this terminal and not yet let go, and whose
    /// each press is.
    held: Vec<(MouseButton, mouse::Press)>,
    /// Changes when absolute rows stop meaning what they meant.
    history_revision: u64,
    /// By absolute row.
    hovered_link: Option<(u64, Link)>,
    /// The picture under the pointer while the modifier is held:
    /// a click there opens it, as one on a link opens the link.
    hovered_picture: Option<Placement>,
    /// The picture under the trackpad, ahead of the daemon's viewport by
    /// any fraction of a row, and where it was last drawn from.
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
    /// The rows as text runs of the accessibility tree: built per
    /// screen, and only copied into the tree that GPUI rebuilds each frame.
    spoken: Rc<[gpui_kit::accesskit::Node]>,
    /// The pane's frame flashes for a moment on a bell.
    flash: bool,
    /// Whether this terminal has the keyboard, as its focus events said.
    has_focus: bool,
    /// A key went down here since the keyboard came: what repeats is that
    /// press, and not one made before, in another terminal.
    pressed: bool,
    /// Focus in and out of this terminal, in the window it is drawn in now;
    /// a tab carried to another window subscribes there anew.
    focus_events: Option<(gpui_kit::AnyWindowHandle, [Subscription; 2])>,
    /// IME composition in progress: shown nowhere in history, sent nowhere
    /// until committed.
    marked: Option<String>,
    connected: bool,
    /// The pictures this screen names now, each with how soon it is
    /// wanted, as the shell was last told: none while the tab is
    /// out of sight or out of touch.
    named: Vec<(u64, Rank)>,
    /// How many times the daemon has said which pictures this screen has
    /// (`ScreenDelta::images`), over every showing of it, and the count
    /// the shell was last told with `named`: a picture answered "gone" is
    /// asked for again when a later telling still names it.
    picture_sets: u64,
    told_set: u64,
    /// When the frame of a picture still on its way is due
    /// (`picture::SHOWN_AFTER`), as the last frame found it, and the wait
    /// for it.
    frame_due: Option<std::time::Instant>,
    frame_wait: Option<gpui_kit::Task<()>>,
    /// Files on their way to the session's computer.
    sending: Option<files::Sending>,
    /// Batches that did not arrive, by number, kept for Retry.
    failed: files::FailedBatches,
    /// Every paste sent, for the tests: their stand-in daemon has no
    /// connection to hear it on.
    #[cfg(test)]
    pub(crate) pasted: RefCell<Vec<String>>,
    /// Mouse events sent to the program.
    #[cfg(test)]
    pub(crate) mice: RefCell<Vec<MouseInput>>,
    /// What became of keys sent to the program.
    #[cfg(test)]
    pub(crate) keys: RefCell<Vec<KeyAction>>,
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
            cell: None,
            told_cell: None,
            info,
            replica: ScreenReplica::default(),
            screen: 0,
            attached: false,
            attaching: false,
            refused_at: None,
            on_view: true,
            letting_go: None,
            #[cfg(test)]
            let_go: 0,
            geometry: Rc::new(SharedCell::new(Geometry::default())),
            rows: Rc::default(),
            focus: cx.focus_handle(),
            look,
            selection: None,
            held: Vec::new(),
            history_revision: 0,
            hovered_link: None,
            hovered_picture: None,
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
            pressed: false,
            focus_events: None,
            marked: None,
            connected: true,
            named: Vec::new(),
            picture_sets: 0,
            told_set: 0,
            frame_due: None,
            frame_wait: None,
            sending: None,
            failed: Default::default(),
            #[cfg(test)]
            pasted: RefCell::default(),
            #[cfg(test)]
            mice: RefCell::default(),
            #[cfg(test)]
            keys: RefCell::default(),
        }
    }

    fn client(&self, _: &App) -> Option<Arc<Client>> {
        self.client.get()
    }

    /// The session and the process behind this view right now: what a
    /// result that took its time checks before landing.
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
            // As did a key still held.
            self.pressed = false;
            self.attached = false;
            // Whatever was refused was refused of another connection or showing.
            self.refused_at = None;
            self.attach(cx);
        }
        cx.notify();
    }

    pub fn set_look(&mut self, look: TerminalLook, cx: &mut Context<Self>) {
        self.look = look;
        self.name_pictures(cx);
        cx.notify();
    }

    // ------------------------------------------------------------ pictures

    /// The pictures this screen names, as the shell was last told: what it
    /// asks the daemon for.
    pub fn pictures(&self) -> &[(u64, Rank)] {
        &self.named
    }

    /// Which telling of this screen's pictures [`pictures`](Self::pictures)
    /// is of.
    pub fn picture_set(&self) -> u64 {
        self.told_set
    }

    /// The pictures on the rows this view holds, the sooner wanted those a
    /// row of which is in the picture now. None while nobody sees the tab,
    /// while its daemon is out of touch — nothing can be asked of it, and
    /// what is held is drawn all the same.
    fn pictures_now(&self) -> Vec<(u64, Rank)> {
        if !(self.on_view && self.connected) {
            return Vec::new();
        }
        let screen = &self.replica.screen;
        let (top, bottom) = (self.at.top, self.at.top + screen.rows.len() as u64);
        let mut named: Vec<(u64, Rank)> = screen
            .images
            .iter()
            .map(|image| (image.image, if image.on_rows(top, bottom) { Rank::OnView } else { Rank::Around }))
            .collect();
        // One placement of a picture on view makes the picture wanted now.
        named.sort_unstable();
        named.dedup_by_key(|(image, _)| *image);
        named
    }

    /// Tells the shell when this screen names other pictures than it was
    /// last told, or wants them sooner or later: after a screen, a scroll,
    /// a look or a tab that changed. Nothing is said when nothing changed —
    /// which is nearly every frame.
    fn name_pictures(&mut self, cx: &mut Context<Self>) {
        let named = self.pictures_now();
        // The same pictures told anew are news too, where any is named:
        // the daemon does that after saying one is gone.
        if named != self.named || (self.picture_sets != self.told_set && !named.is_empty()) {
            self.named = named;
            self.told_set = self.picture_sets;
            shell::later(cx, |shell, cx| shell.pictures_named(cx));
        }
    }

    /// What a frame draws of the pictures: those that are here, a frame
    /// for those long enough on their way, nothing yet for the rest — and
    /// when the first of those is due its frame.
    fn painted(&mut self, cx: &App) -> Vec<Painted> {
        self.frame_due = None;
        if self.replica.screen.images.is_empty() {
            return Vec::new();
        }
        let now = cx.background_executor().now();
        let shell = shell::shell(cx).read(cx);
        let mut painted = Vec::new();
        let mut frame_due: Option<std::time::Instant> = None;
        for placement in &self.replica.screen.images {
            let what = match shell.picture(self.host, placement.image) {
                Look::Held(image) => What::Picture(image.clone()),
                Look::Coming { since, got, size } => {
                    let due = since + picture::SHOWN_AFTER;
                    if now < due {
                        frame_due = Some(frame_due.map_or(due, |sooner| sooner.min(due)));
                        continue;
                    }
                    What::Coming(size.filter(|size| *size > 0).map(|size| got as f32 / size as f32))
                }
                Look::Unusable => What::Unusable,
                // Gone: the next screen will not name it. Unknown: the
                // shell has not heard of it yet, and will within the frame.
                Look::Gone | Look::Unknown => continue,
            };
            painted.push(Painted { placement: *placement, what });
        }
        self.frame_due = frame_due;
        painted
    }

    /// A picture not yet due its frame gets it when it is: nothing else
    /// would draw this terminal again while the daemon is silent.
    fn wait_for_frames(&mut self, cx: &mut Context<Self>) {
        let Some(due) = self.frame_due else {
            self.frame_wait = None;
            return;
        };
        if self.frame_wait.is_some() {
            return;
        }
        let wait = due.saturating_duration_since(cx.background_executor().now());
        self.frame_wait = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |view, cx| {
                view.frame_wait = None;
                cx.notify();
            });
        }));
    }

    /// What this frame would draw of the pictures: the placement's key and
    /// a word for what stands there.
    #[cfg(test)]
    pub(crate) fn pictures_drawn(&mut self, window: &Window, cx: &App) -> Vec<(u64, String)> {
        let snapshot = self.snapshot(window, cx);
        snapshot
            .pictures
            .iter()
            .map(|painted| {
                let what = match &painted.what {
                    What::Picture(image) => {
                        // The picture's own size: its texture less the edge.
                        let (size, edge) = (image.size(0), 2 * picture::EDGE as i32);
                        format!("picture {}x{}", size.width.0 - edge, size.height.0 - edge)
                    }
                    What::Coming(None) => "coming".to_string(),
                    What::Coming(Some(part)) => format!("coming {:.0}%", part * 100.0),
                    What::Unusable => "unusable".to_string(),
                };
                (painted.placement.image, what)
            })
            .collect()
    }

    /// A bell flashes the frame; the dot on a tab nobody is looking at is the
    /// shell's to keep, as only it knows who looks.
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
            // text, so the selection goes rather than lie.
            self.selection = None;
        }
    }

    /// Folds one delta in. A gap in generations means the copy is thrown away
    /// and a full screen is asked for — never patched by guesswork.
    pub fn apply_delta(&mut self, delta: &ScreenDelta, cx: &mut Context<Self>) {
        if delta.incarnation != self.info.incarnation && delta.incarnation != 0 && !delta.full {
            return;
        }
        let offset = self.replica.screen.scrollback.offset;
        self.picture_sets += u64::from(delta.images.is_some());
        let Ok(changes) = self.replica.apply(delta) else {
            self.attached = false;
            // Whatever was refused was refused of another connection or showing.
            self.refused_at = None;
            self.attach(cx);
            return;
        };
        self.history_changed(self.replica.screen.history_revision);
        // The selection survives deltas until a row it covers changes:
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
        // Nor is the picture that was under it surely there: the screen
        // moved, or the daemon told its pictures anew.
        if moved || delta.images.is_some() {
            self.hovered_picture = None;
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
        // Whatever was refused was refused of another connection or showing.
        self.refused_at = None;
        self.attaching = false;
        if connected {
            self.attach(cx);
        }
        self.name_pictures(cx);
        cx.notify();
    }

    /// A session nobody prints into sends nothing at all, so the screen that
    /// comes back from `Attach` is drawn as it is, not waited upon. The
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
        self.refused_at = None;
        let (session, (cols, rows), cell) = (self.session, self.grid, self.cell);
        let view = cx.entity().downgrade();
        let host = self.host;
        crate::gui::shell::later(cx, move |shell, _| {
            let call = Call::Attach {
                session,
                cols,
                rows,
                interval_ms: None,
                observer: false,
                overscan: overscan(rows),
                cell,
            };
            shell.request(host, call, move |_, result, cx| {
                let Some(view) = view.upgrade() else { return };
                view.update(cx, |view, cx| view.attached_with(result, (cols, rows), cell, cx));
            });
        });
    }

    /// `asked` is the size the `Attach` carried, `cell` the cell: the
    /// daemon gave the pty those, whatever `info` still says.
    fn attached_with(
        &mut self,
        result: CallResult,
        asked: (u16, u16),
        cell: Option<CellPixels>,
        cx: &mut Context<Self>,
    ) {
        self.attaching = false;
        if let CallResult::Error(error) = &result {
            // Said once, and why; the panel stays as it is until
            // something changes that could make the next try differ.
            self.refused_at = Some(asked);
            let (host, error) = (self.host, error.clone());
            crate::gui::shell::later(cx, move |shell, cx| shell.fail(host, &error, cx));
        }
        if let CallResult::Screen { screen } = result {
            self.replica = ScreenReplica { overscan: overscan(self.grid.1), ..ScreenReplica::default() };
            self.scroller.release();
            // A full screen always applies to an empty copy.
            self.picture_sets += u64::from(screen.images.is_some());
            let _ = self.replica.apply(&screen);
            self.history_changed(self.replica.screen.history_revision);
            self.screen_changed();
            self.attached = true;
            // The panel may have been resized while the call was out. Measured
            // against what the call asked, not against `info`: a panel that
            // shrank while the attach went out and grew back to the size
            // `info` remembers differs from nothing in `info`, and the pty
            // stayed rows short until the next resize (headless sway,
            // 2026-10-22).
            self.told_cell = cell;
            if asked != self.grid || cell != self.cell {
                self.resize(cx);
            }
        }
        cx.notify();
    }

    /// Called by the element with what fits into the panel, and what
    /// one cell of it measures on this display.
    pub fn fit(&mut self, cols: u16, rows: u16, cell: CellPixels, cx: &mut Context<Self>) {
        if (cols, rows) == self.grid
            && Some(cell) == self.cell
            && (self.attached || self.attaching || self.refused_at == Some(self.grid))
        {
            return;
        }
        self.grid = (cols, rows);
        self.cell = Some(cell);
        if !self.attached {
            return self.attach(cx);
        }
        // Once the size has settled, not on every step of a drag: each
        // change of width makes an agent's TUI redraw, and the frame it
        // drew at the old width stays behind in the history, and a dragged
        // split edge would leave a stack of them.
        // Meanwhile the frame of the old size is drawn as it is.
        self.resize_later = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RESIZE_SETTLES).await;
            let _ = this.update(cx, |view, cx| {
                if (view.info.cols, view.info.rows) != view.grid || view.told_cell != view.cell {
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
        self.told_cell = self.cell;
        // The full screen that answers comes with the new rows around it.
        self.replica.overscan = overscan(rows);
        client.send(Call::Resize { session: self.session, cols, rows, overscan: overscan(rows), cell: self.cell });
    }

    /// Whether its tab is on screen. Out of sight, the screens stop
    /// after a while; back in sight before that, nothing happened at all.
    /// Back after it, the last picture is drawn at once and its first frame
    /// attaches: the answer replaces it a round trip later.
    pub fn set_on_view(&mut self, on_view: bool, cx: &mut Context<Self>) {
        if on_view == self.on_view {
            return;
        }
        self.on_view = on_view;
        // A tab out of sight draws no frame to say so in.
        self.name_pictures(cx);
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

    #[cfg(test)]
    pub(crate) fn has_selection(&self) -> bool {
        self.selection.is_some()
    }

    /// The window position of the middle of a cell of the picture, as last
    /// laid out.
    #[cfg(test)]
    pub(crate) fn cell_center(&self, col: u16, row: u16) -> gpui_kit::Point<Pixels> {
        let geometry = self.geometry.get();
        gpui_kit::point(
            geometry.origin.x + geometry.cell_width * (col as f32 + 0.5),
            geometry.origin.y + geometry.line_height * (row as f32 + 0.5),
        )
    }

    /// The marks' captions as this frame would draw them, by row of the
    /// picture.
    /// What the modifier marks under the pointer now: a link, a picture
    /// by its key.
    #[cfg(test)]
    pub(crate) fn hovered(&self) -> (bool, Option<u64>) {
        (self.hovered_link.is_some(), self.hovered_picture.map(|placement| placement.image))
    }

    #[cfg(test)]
    pub(crate) fn captions(&mut self, window: &Window, cx: &App) -> Vec<(u64, String)> {
        let snapshot = self.snapshot(window, cx);
        snapshot
            .marks
            .iter()
            .filter_map(|(row, text)| row.checked_sub(snapshot.offset).map(|row| (row, text.to_string())))
            .collect()
    }

    /// Stop taking screens: the tab is gone or out of sight. Its first
    /// frame after being shown again attaches anew.
    pub fn detach(&mut self, cx: &App) {
        if !self.attached {
            return;
        }
        if let Some(client) = self.client(cx) {
            client.send(Call::Detach { session: self.session });
        }
        self.attached = false;
        // Whatever was refused was refused of another connection or showing.
        self.refused_at = None;
    }

    // ------------------------------------------------------------ typing

    fn send(&self, event: InputEvent, _: &App) {
        #[cfg(test)]
        if let InputEvent::Paste { data } = &event {
            self.pasted.borrow_mut().push(String::from_utf8_lossy(data).into_owned());
        }
        #[cfg(test)]
        if let InputEvent::Mouse(mouse) = &event {
            self.mice.borrow_mut().push(*mouse);
        }
        #[cfg(test)]
        if let InputEvent::Key(key) = &event {
            self.keys.borrow_mut().push(key.action);
        }
        if self.takes_input() {
            self.client.input(self.session, self.info.incarnation, event);
        }
    }

    /// Typing goes somewhere: to the daemon, or held for the next one while
    /// the daemon restarts.
    fn takes_input(&self) -> bool {
        self.info.lifecycle.is_running() && (self.connected || self.client.holding())
    }

    /// Whatever no binding claimed goes to the pty — molf-first in one
    /// line: GPUI matches bindings before this handler is reached.
    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        // While the IME is composing, keys are the IME's.
        if self.marked.is_some() || !self.takes_input() {
            return;
        }
        // A press is its terminal's to the end: the ctrl-d that ended one
        // shell goes on repeating in the tab that came forward, and held a
        // moment too long would end every session in turn. Stopped here, or
        // the character would come in through the input handler.
        if !event.is_held {
            self.pressed = true;
        } else if !self.pressed {
            cx.stop_propagation();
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
        // A key into the terminal ends a selection and is "seen".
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

    /// `terminal::SendKeystroke`: a key the keymap took, handed back.
    fn on_send_keystroke(&mut self, action: &SendKeystroke, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = keys::parse(&action.0, cx.platform_info().os) {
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
    /// programs that asked. Not the same thing as "seen" — that is the
    /// shell's call to make, from the layout.
    fn note_focus(&mut self, focused: bool, cx: &mut Context<Self>) -> bool {
        if focused == self.has_focus {
            return false;
        }
        self.has_focus = focused;
        self.pressed = false;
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
        // back as one line and rows above the viewport are included.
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
                Ok(CallResult::Error(error)) => {
                    let said = crate::errors::describe(&error);
                    shell::later(cx, move |shell, cx| shell.tell(molf_core::activity::Kind::Failure, said, cx));
                }
                _ => {}
            });
        })
        .detach();
    }

    /// Text as text; files copied in a file manager and a picture go to
    /// the session's computer, and their paths in.
    fn on_paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        if self.paste_entries(item.entries(), cx) {
            return;
        }
        let Some(text) = item.text() else { return };
        self.paste_text(text, window, cx);
    }

    /// A paste with line breaks runs commands the moment it lands; with
    /// `terminal.confirm_multiline_paste` it asks first. The address is
    /// taken now: switching tabs while the question is open does not
    /// redirect it, and a shell that was replaced meanwhile refuses it.
    /// Dictated text comes in this way too.
    pub(in crate::gui) fn paste_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if text.is_empty() || !self.takes_input() {
            return;
        }
        let lines = text.trim_end_matches(['\n', '\r']).lines().count();
        if self.look.confirm_multiline_paste && lines > 1 {
            let (client, session, incarnation) = (self.client.clone(), self.session, self.info.incarnation);
            let view = cx.entity().downgrade();
            // The Kit gives a new dialog's focus to its first button, which
            // is Cancel; here Enter pastes.
            let focus = cx.focus_handle();
            let ok = focus.clone();
            let paste = Rc::new(move |cx: &mut App| {
                client.input(session, incarnation, InputEvent::Paste { data: text.clone().into_bytes() });
                if let Some(view) = view.upgrade() {
                    #[cfg(test)]
                    view.read(cx).pasted.borrow_mut().push(text.clone());
                    view.update(cx, |_, cx| cx.emit(TerminalEvent::Typed));
                }
            });
            window.open_alert_dialog(cx, move |alert, _, _| {
                let (on_enter, on_click) = (paste.clone(), paste.clone());
                alert
                    .title(SharedString::from(t!("paste-confirm-title")))
                    .description(SharedString::from(t!("paste-confirm-body", lines = lines)))
                    .footer(
                        DialogFooter::new()
                            .child(
                                Button::new("paste-cancel")
                                    .label(t!("dialog-cancel"))
                                    .on_click(|_, window, cx| window.close_dialog(cx)),
                            )
                            .child(
                                Button::new("paste-confirm")
                                    .label(t!("paste-confirm-ok"))
                                    .primary()
                                    .track_focus(&ok)
                                    .on_click(move |_, window, cx| {
                                        window.close_dialog(cx);
                                        on_click(cx);
                                    }),
                            ),
                    )
                    // Enter before the button is drawn.
                    .on_ok(move |_, _, cx| {
                        on_enter(cx);
                        true
                    })
            });
            focus.focus(window, cx);
            return;
        }
        self.send(InputEvent::Paste { data: text.into_bytes() }, cx);
        cx.emit(TerminalEvent::Typed);
    }

    /// `voice::Dictate`. A stop is a stop from whichever terminal it is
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
                // The program's DECSCUSR wins; without one, the setting.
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
        // This window's theme, whoever else watches: the screen names
        // its colours, and only the program's own defaults override it. An
        // empty copy before the first screen has none, so a new tab is the
        // theme's background from its first frame, not black.
        let colours = self.look.colors.theme().under(screen.fg, screen.bg);
        let pictures = self.painted(cx);
        let screen = &self.replica.screen;
        Snapshot {
            rows,
            shift: at.fraction,
            cursor,
            colours,
            offset: at.top,
            cols: screen.cols,
            grid: self.grid,
            cell: self.cell,
            fitted: self.attached || self.attaching || self.refused_at == Some(self.grid),
            selection: self.selection.clone(),
            matches,
            current_match: self.search.as_ref().and_then(|s| s.current),
            hovered_link: self.hovered_link.clone(),
            hovered_picture: self.hovered_picture,
            picture_outline: theme.primary,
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
            pictures,
            // A frame in the colours a border and a quiet surface have in
            // this theme, the bar in the colour of quiet text.
            picture_frame: theme.border,
            picture_fill: theme.muted.opacity(0.4),
            picture_bar: theme.muted_foreground,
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
        // The snapshot settled where the picture stands: which of its
        // pictures are on view may have changed with it.
        self.name_pictures(cx);
        self.wait_for_frames(cx);
        // Where dictated text will go, while there is some: the pill,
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
                    // Escape discards then, and only then.
                    .key_context(if recording { "Terminal dictating" } else { "Terminal" })
                    .track_focus(&self.focus)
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
                    .on_scroll(cx.listener(Self::on_scroll))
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
                    // Out of touch: the text dims, the way the session's row
                    // and tab do; the host's entry in Activity says why and
                    // offers Try now.
                    .child(div().size_full().when(!self.connected, |this| this.opacity(0.45)).child(element))
                    .children(pill)
                    .children(target.map(|url| link_target(url, popover, popover_text, border)))
                    .children(thumb.map(|(start, length)| self.scrollbar(start, length, bar_color, cx)))
                    .children(self.drop_hint(cx)),
            )
            .children(self.failed_line(cx))
    }
}

impl TerminalView {
    /// The line under a terminal whose program could not be started: a
    /// state of the session itself, not news. A terminal out of touch has
    /// no line — it dims, its tab says "offline", and the host's entry in
    /// Activity says why.
    fn failed_line(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if !self.connected || !matches!(self.info.lifecycle, Lifecycle::Failed { .. }) {
            return None;
        }
        let theme = cx.theme();
        Some(
            h_flex()
                .w_full()
                .px(rems_from_px(8.))
                .py(rems_from_px(4.))
                .border_t_1()
                .border_color(theme.border)
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(SharedString::from(t!("session-failed"))),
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

#[cfg(test)]
mod tests {
    use super::mouse::{take_whole, wire_button};
    use super::*;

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
    /// rows at all: the slivers add up, and nothing is nothing — not a
    /// wheel-down per event to a program.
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
