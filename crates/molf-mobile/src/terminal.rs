//! A showing, as Kotlin sees it (MB-3): attaching a session, its copy of
//! the screen, keys and text into it, and the picture under the finger.

use std::sync::Arc;

use molf_client::selection::Side;
use molf_proto::{InputEvent, KeyAction, KeyInput, Pos, SessionId};

use crate::{
    api::{Core, Key},
    types::{ExtraKeyRow, Grid, ScreenSnapshot, ScrollPosition, SelectionSnapshot, ViewedPicture, engine_key},
};

/// A point under the finger as the core's selection takes it: `col` in
/// cells, fractional, and which half of its cell it is over.
fn point(col: f32, row: u64) -> (Pos, Side) {
    let col = col.max(0.0);
    let cell = col.floor();
    let side = if col - cell >= 0.5 { Side::Right } else { Side::Left };
    (Pos { row, col: cell.min(f32::from(u16::MAX)) as u16 }, side)
}

#[uniffi::export]
impl Core {
    /// Starts showing a session on this grid; the first screen and
    /// every change after it come as `screen_changed`.
    /// It is in front of the person: what arrives there is seen (S10).
    pub fn attach(&self, host: String, session: u64, grid: Grid) {
        self.with_link(&host, |link| link.attach(SessionId(session), grid));
        let key = Key::new(host, session);
        *self.inner.showing.lock() = Some(key.clone());
        self.inner.front(Some(key));
    }

    pub fn detach(&self, host: String, session: u64) {
        self.with_link(&host, |link| link.detach(SessionId(session)));
        let key = Key::new(host, session);
        let was = {
            let mut showing = self.inner.showing.lock();
            let was = showing.as_ref() == Some(&key);
            if was {
                *showing = None;
            }
            was
        };
        if was {
            self.inner.front(None);
        }
    }

    /// The showing changed size — rotation, the keyboard, a pinch (MB7):
    /// the pty takes the phone's size (MB3), and the session the phone's
    /// cell (D364).
    pub fn resize(&self, host: String, session: u64, grid: Grid) {
        self.with_link(&host, |link| link.resize(SessionId(session), grid));
    }

    /// The copy of the screen, whole. `None` before the first screen came.
    pub fn screen(&self, host: String, session: u64) -> Option<ScreenSnapshot> {
        self.with_link_value(&host, |link| link.screen(SessionId(session)))?
    }

    /// The interface made its copy of `picture` (`picture_arrived`), which
    /// takes `bytes` of memory: the screens that name it draw it, and it
    /// is counted against what the phone keeps of pictures.
    pub fn picture_decoded(&self, picture: u64, bytes: u64) {
        self.inner.pictures.act(|pictures, now| pictures.decoded(picture, bytes, now));
    }

    /// The interface could make nothing of `picture`: an empty frame
    /// stands where it belongs.
    pub fn picture_undecodable(&self, picture: u64) {
        self.inner.pictures.act(|pictures, _| pictures.undecodable(picture));
    }

    /// The picture under the finger (MB16): at `col` cells from the left
    /// edge — fractional — and `down` of a cell, between nothing and one,
    /// from the top of the absolute row `row`. `None` where there is none
    /// to be seen, or while the phone shows none; a picture under the
    /// cells' backgrounds is not one to point at (D365).
    pub fn picture_at(&self, host: String, session: u64, col: f32, row: u64, down: f32) -> Option<u64> {
        let down = if down.is_finite() { down.clamp(0.0, 1.0) } else { 0.5 };
        self.with_link_value(&host, |link| link.picture_at(SessionId(session), col.max(0.0), row, down))?
    }

    /// A person opened picture `image` of the session's screen to look at
    /// it alone (MB16): what the viewer draws is `picture_viewed()`, and
    /// every change of it is told as `picture_view_changed` — the opening
    /// too, which is how the interface learns there is a viewer to draw.
    /// One picture at a time: the one opened before is closed. The core
    /// closes it itself when the picture's daemon started anew and when
    /// the person turns pictures off.
    pub fn picture_view(&self, host: String, session: u64, image: u64) {
        let Some(fingerprint) = molf_tls::Fingerprint::parse(&host) else { return };
        self.inner.pictures.act(|pictures, now| pictures.view(fingerprint, SessionId(session), image, now));
    }

    /// The viewer is this large, in the phone's pixels: said as it opens
    /// and whenever it changes — the phone turned. The answers of these
    /// four are what the viewer draws now, as the gesture left it.
    pub fn picture_view_resized(&self, width: f32, height: f32) -> Option<ViewedPicture> {
        self.inner.pictures.gesture(|pictures, now| pictures.view_resized((width, height), now))
    }

    /// A pinch: `factor` closer — less than one is further — around the
    /// point (`x`, `y`) of the viewer, the fingers' middle. Zoomed closer
    /// than the copy there is, a more detailed one is asked for, for the
    /// viewer alone and no larger than the phone draws.
    pub fn picture_view_zoomed(&self, factor: f32, x: f32, y: f32) -> Option<ViewedPicture> {
        self.inner.pictures.gesture(|pictures, now| pictures.view_moved(|view| view.zoomed(factor, (x, y)), now))
    }

    /// A drag by this many pixels.
    pub fn picture_view_panned(&self, dx: f32, dy: f32) -> Option<ViewedPicture> {
        self.inner.pictures.gesture(|pictures, now| pictures.view_moved(|view| view.panned((dx, dy)), now))
    }

    /// A double tap at (`x`, `y`): from fitted to the picture's own size
    /// there — or twice as close as fitted, if that is closer — and back.
    pub fn picture_view_toggled(&self, x: f32, y: f32) -> Option<ViewedPicture> {
        self.inner.pictures.gesture(|pictures, now| pictures.view_moved(|view| view.toggled((x, y)), now))
    }

    /// The viewer closed: the copy made for it is let go.
    pub fn picture_view_closed(&self) {
        self.inner.pictures.act(|pictures, now| pictures.view_closed(now));
    }

    /// What the viewer draws now; `None` while no picture is opened.
    pub fn picture_viewed(&self) -> Option<ViewedPicture> {
        self.inner.pictures.read(|pictures, _| pictures.viewed())
    }

    /// Android asked for memory back (`onTrimMemory`, the app in the
    /// background): the copies of pictures no screen names are let go now,
    /// with the viewer's own, and none are kept until the app is in front
    /// again (`foreground`).
    pub fn memory_trimmed(&self) {
        self.inner.pictures.act(|pictures, now| pictures.trimmed(true, now));
    }

    /// Whether the phone's terminals show the pictures programs draw
    /// (MB15): the person's switch in Settings, on until turned off.
    pub fn show_images(&self) -> bool {
        self.inner.stored.lock().show_images.unwrap_or(crate::pictures::SHOWN)
    }

    /// The switch: off, nothing is asked of any daemon, nothing is drawn
    /// and every copy is let go — "not on this phone", where a daemon's
    /// `terminal.images.enabled` is "nowhere". Kept with the phone's other
    /// choices.
    pub fn set_show_images(&self, show: bool) {
        let write = {
            let mut stored = self.inner.stored.lock();
            if stored.show_images.unwrap_or(crate::pictures::SHOWN) == show {
                return;
            }
            stored.show_images = Some(show);
            self.inner.snapshot(&stored)
        };
        self.inner.write(write);
        self.inner.pictures_shown(show);
    }

    /// A key by the engine's name (`escape`, `up`, `f1`, or a character),
    /// with modifier bits: 1 shift, 2 ctrl, 4 alt. `text` is what the key
    /// would type, if anything.
    pub fn key(&self, host: String, session: u64, key: String, mods: u8, text: Option<String>) {
        self.input(&host, session, InputEvent::Key(KeyInput { key, mods, text, action: KeyAction::Press }));
    }

    /// A key of the rows that is not a modifier, tapped — or its popup,
    /// swiped — with the modifiers the rows hold (MB6). A key the engine
    /// knows goes by its name; anything else is typed, and with a modifier
    /// it goes as that character's key, so CTRL and `c` are ctrl-c.
    pub fn extra_key(&self, host: String, session: u64, name: String, mods: u8) {
        let event = match engine_key(&name) {
            Some(key) => InputEvent::Key(KeyInput { key, mods, text: None, action: KeyAction::Press }),
            None if mods != 0 => {
                InputEvent::Key(KeyInput { key: name.to_lowercase(), mods, text: Some(name), action: KeyAction::Press })
            }
            None => InputEvent::Text { text: name },
        };
        self.input(&host, session, event);
    }

    /// Committed text from the keyboard, straight to the pty (MB6).
    pub fn text(&self, host: String, session: u64, text: String) {
        self.input(&host, session, InputEvent::Text { text });
    }

    /// The text line, or the clipboard: one indivisible paste (PR5).
    pub fn paste(&self, host: String, session: u64, text: String) {
        self.input(&host, session, InputEvent::Paste { data: text.into_bytes() });
    }

    /// A swipe of `rows` rows — any fraction of one — negative for older,
    /// with the finger over the cell (`col`, `row`). The answer is where
    /// the picture is now; `None` when the program has the mouse and the
    /// swipe went to it as the wheel (`HostLink::swipe`).
    pub fn scroll(&self, host: String, session: u64, rows: f32, col: u16, row: u16) -> Option<ScrollPosition> {
        let incarnation = self.incarnation(&host, session);
        self.with_link_value(&host, |link| link.swipe(SessionId(session), incarnation, rows, col, row))?.map(Into::into)
    }

    /// A tap over the cell (`col`, `row`) of the screen: the program's
    /// click while it has the mouse, answered `true`; `false` leaves the
    /// tap to the interface — the keyboard (`HostLink::tap`).
    pub fn tap(&self, host: String, session: u64, col: u16, row: u16) -> bool {
        let incarnation = self.incarnation(&host, session);
        self.with_link_value(&host, |link| link.tap(SessionId(session), incarnation, col, row)).unwrap_or(false)
    }

    /// The finger is off and no fling carries the picture: it comes to rest
    /// on a whole row.
    pub fn scroll_settle(&self, host: String, session: u64) -> Option<ScrollPosition> {
        self.with_link_value(&host, |link| link.settle(SessionId(session)))?.map(Into::into)
    }

    /// A long press at `col` cells from the left edge — fractional — on the
    /// absolute row `row`: the word there, or the one blank cell (T5). The
    /// answer is the selection now.
    pub fn select_word(&self, host: String, session: u64, col: f32, row: u64) -> Option<SelectionSnapshot> {
        let (at, side) = point(col, row);
        self.with_link_value(&host, |link| link.select_word(SessionId(session), at, side))?.map(Into::into)
    }

    /// The link at `col` cells from the left edge — fractional — on the
    /// absolute row `row`, for a tap to open in the phone's browser (T8).
    /// Asked before `tap`: a link is the person's even while the program
    /// has the mouse, as with the modifier in the window.
    pub fn link_at(&self, host: String, session: u64, col: f32, row: u64) -> Option<String> {
        let (at, _) = point(col, row);
        self.with_link_value(&host, |link| link.showing(SessionId(session), |showing| showing.link_at(at)))??
    }

    /// The finger that made the selection, or holds a handle, moved: the
    /// moving end follows it — by words after a long press, by cells after
    /// `select_hold`.
    pub fn select_extend(&self, host: String, session: u64, col: f32, row: u64) -> Option<SelectionSnapshot> {
        let (to, side) = point(col, row);
        self.with_link_value(&host, |link| link.select_extend(SessionId(session), to, side))?.map(Into::into)
    }

    /// A handle is picked up: `end` is the later one in reading order. The
    /// other end stays; this one moves by cells from now on.
    pub fn select_hold(&self, host: String, session: u64, end: bool) -> Option<SelectionSnapshot> {
        self.with_link_value(&host, |link| {
            link.select(SessionId(session), |showing| {
                if let Some(selection) = showing.selection.as_mut() {
                    selection.hold(end);
                }
            })
        })?
        .map(Into::into)
    }

    /// The selection now. Not part of `screen`: a copy of the screen is
    /// taken on the core's thread and may reach the view after a long press
    /// it knew nothing of; the view asks for this as it draws the copy.
    pub fn selection(&self, host: String, session: u64) -> Option<SelectionSnapshot> {
        self.with_link_value(&host, |link| link.select(SessionId(session), |_| {}))?.map(Into::into)
    }

    pub fn select_clear(&self, host: String, session: u64) {
        self.with_link(&host, |link| {
            link.select(SessionId(session), |showing| showing.selection = None);
        });
    }

    /// Copy: the selection ends now, and what the daemon needs to read it
    /// is handed back, to be read by `selection_text` off the interface's
    /// thread. `None` when nothing is selected.
    pub fn selection_take(&self, host: String, session: u64) -> Option<Arc<SelectionRead>> {
        let incarnation = self.incarnation(&host, session);
        self.with_link_value(&host, |link| link.take_selection(SessionId(session), incarnation))?
            .map(|read| Arc::new(SelectionRead(read)))
    }

    /// The text of a taken selection, read by the daemon (T6): a line the
    /// terminal wrapped comes back whole, and rows the phone does not hold
    /// are there. Blocks for the answer. `None` when there is nothing to
    /// copy; the reason, if the person should hear it, comes as a
    /// `toast`.
    pub fn selection_text(&self, host: String, session: u64, read: Arc<SelectionRead>) -> Option<String> {
        let client = self.with_link_value(&host, crate::host::HostLink::client)?;
        let result = crate::host::HostLink::read_selection(client, SessionId(session), read.0.clone());
        match result {
            Ok(text) => Some(text),
            Err(refused) => {
                self.refused(refused);
                None
            }
        }
    }

    /// The host's extra key rows (MB6): its daemon's, or daemon.jsonc's
    /// defaults until it sent them — a host out of reach shows what a
    /// daemon left at its defaults would.
    pub fn extra_keys(&self, host: String) -> Vec<ExtraKeyRow> {
        match self.with_link_value(&host, |link| link.extra_keys()).flatten() {
            Some(rows) => ExtraKeyRow::rows(&rows),
            None => ExtraKeyRow::defaults(),
        }
    }
}

/// A selection taken for copying (`Core::selection_take`): opaque to
/// Kotlin, which only hands it back.
#[derive(uniffi::Object)]
pub struct SelectionRead(crate::showing::SelectionRead);
