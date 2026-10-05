//! A showing, as Kotlin sees it (MB-3): attaching a session, its copy of
//! the screen, keys and text into it, and the picture under the finger.

use std::sync::Arc;

use molf_proto::{
    Call, CallResult, InputEvent, KeyAction, KeyInput, Pos, SessionId,
    selection::{Granularity, Selection, Side},
};

use crate::{
    api::{Core, code_name},
    host::CONNECT_TIMEOUT,
    types::{
        CellRange, ExtraKeyInfo, ExtraKeyRow, LinkRange, ScreenSnapshot, ScrollPosition, SelectionSnapshot, engine_key,
    },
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
    /// Starts showing a session at this many cells; the first screen and
    /// every change after it come as `screen_changed`.
    pub fn attach(&self, host: String, session: u64, cols: u16, rows: u16) {
        self.with_link(&host, |link| link.attach(SessionId(session), cols, rows));
    }

    pub fn detach(&self, host: String, session: u64) {
        self.with_link(&host, |link| link.detach(SessionId(session)));
    }

    /// The showing changed size — rotation, the keyboard, a pinch (MB7):
    /// the pty takes the phone's size (MB3).
    pub fn resize(&self, host: String, session: u64, cols: u16, rows: u16) {
        self.with_link(&host, |link| link.resize(SessionId(session), cols, rows));
    }

    /// The copy of the screen, whole. `None` before the first screen came.
    pub fn screen(&self, host: String, session: u64) -> Option<ScreenSnapshot> {
        self.with_link_value(&host, |link| link.showing(SessionId(session), ScreenSnapshot::of))?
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
        self.with_link_value(&host, |link| link.swipe(SessionId(session), rows, col, row))?.map(Into::into)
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

    /// A click of the pointer, the `clicks`th in a row: one starts at the
    /// cell, two take the word, three the line; `select_extend` then grows
    /// it by the same as the pointer drags (T5). `None` until the selection
    /// covers a cell: a click alone selects nothing.
    pub fn select_start(
        &self,
        host: String,
        session: u64,
        col: f32,
        row: u64,
        clicks: u8,
    ) -> Option<SelectionSnapshot> {
        let (at, side) = point(col, row);
        let granularity = match clicks {
            0 | 1 => Granularity::Cell,
            2 => Granularity::Word,
            _ => Granularity::Line,
        };
        self.with_link_value(&host, |link| link.select_start(SessionId(session), at, side, granularity))?
            .map(Into::into)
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
        self.with_link_value(&host, |link| link.take_selection(SessionId(session)))?
            .map(|read| Arc::new(SelectionRead(read)))
    }

    /// The text of a taken selection, read by the daemon (T6): a line the
    /// terminal wrapped comes back whole, and rows the phone does not hold
    /// are there. Blocks for the answer. `None` when there is nothing to
    /// copy; the reason, if the person should hear it, comes as a
    /// `notice`.
    pub fn selection_text(&self, host: String, session: u64, read: Arc<SelectionRead>) -> Option<String> {
        let result = self.with_link_value(&host, |link| link.read_selection(SessionId(session), read.0.clone()))?;
        match result {
            Ok(text) => Some(text),
            Err(code) => {
                self.notify(host, code);
                None
            }
        }
    }

    /// What a ⌘-click at `col` cells on the absolute row `row` opens: an
    /// OSC 8 address or a URL in the text, only of the schemes a terminal
    /// is expected to open (T8).
    pub fn link_at(&self, host: String, session: u64, col: f32, row: u64) -> Option<String> {
        let (at, _) = point(col, row);
        self.with_link_value(&host, |link| {
            link.showing(SessionId(session), |showing| {
                let line = showing.replica.line_at(row)?;
                molf_proto::links::link_at(line, at.col, molf_platform::host::name()).map(|found| found.url)
            })
        })
        .flatten()
        .flatten()
    }

    /// The pointer, for a program that asked for the mouse (D107): `kind`
    /// 0 press, 1 release, 2 motion; `button` 0 none, 1 left, 2 middle, 3
    /// right; `x`, `y` in pixels inside the grid, with the cell they are
    /// measured in. The engine encodes it in the program's mode.
    #[allow(clippy::too_many_arguments)]
    pub fn mouse(
        &self,
        host: String,
        session: u64,
        kind: u8,
        button: u8,
        mods: u8,
        x: f32,
        y: f32,
        cell_width: f32,
        cell_height: f32,
    ) {
        let kind = match kind {
            0 => molf_proto::MouseKind::Press,
            1 => molf_proto::MouseKind::Release,
            _ => molf_proto::MouseKind::Motion,
        };
        let button = match button {
            1 => molf_proto::MouseButton::Left,
            2 => molf_proto::MouseButton::Middle,
            3 => molf_proto::MouseButton::Right,
            _ => molf_proto::MouseButton::None,
        };
        let event = molf_proto::MouseInput { kind, button, mods, x, y, cell_width, cell_height };
        self.with_link(&host, |link| link.input(SessionId(session), InputEvent::Mouse(event)));
    }

    /// Find the next match of `query`, older when `backward` (T8). The
    /// answer comes as `screen_changed`, with the matches in `search`.
    pub fn search(&self, host: String, session: u64, query: String, backward: bool) {
        let direction =
            if backward { molf_proto::SearchDirection::Backward } else { molf_proto::SearchDirection::Forward };
        self.with_link(&host, |link| link.search(SessionId(session), query, direction));
    }

    /// The search ends; the daemon's viewport goes back to the bottom.
    pub fn search_close(&self, host: String, session: u64) {
        self.with_link(&host, |link| link.search_close(SessionId(session)));
    }

    /// Whether the host's daemon has voice input on (V8): `false` until it
    /// said, and without it the interface draws no microphone.
    pub fn voice_enabled(&self, host: String) -> bool {
        self.with_link_value(&host, |link| link.voice()).unwrap_or(false)
    }

    /// The host's extra key rows (MB6), or `None` until the daemon sent
    /// them: then the interface shows its default.
    pub fn extra_keys(&self, host: String) -> Option<Vec<ExtraKeyRow>> {
        let rows = self.with_link_value(&host, |link| link.extra_keys())??;
        Some(rows.iter().map(|row| ExtraKeyRow { keys: row.iter().map(ExtraKeyInfo::from).collect() }).collect())
    }

    pub fn link_range_at(&self, host: String, session: u64, row: u64, col: u16) -> Option<LinkRange> {
        self.with_link_value(&host, |link| {
            link.showing(SessionId(session), |showing| {
                let replica = &showing.replica;
                let found = molf_proto::links::link_at(replica.line_at(row)?, col, molf_platform::host::name())?;
                Some(LinkRange {
                    url: found.url,
                    range: CellRange {
                        revision: replica.screen.history_revision,
                        start_row: row,
                        start_col: found.from,
                        end_row: row,
                        end_col: found.to,
                    },
                })
            })
        })
        .flatten()
        .flatten()
    }

    pub fn word_at(&self, host: String, session: u64, row: u64, col: u16) -> Option<CellRange> {
        self.with_link_value(&host, |link| {
            link.showing(SessionId(session), |showing| {
                let replica = &showing.replica;
                let line = replica.line_at(row)?;
                let word =
                    Selection::start(Pos { row, col }, Side::Left, Granularity::Word, Some(line), replica.screen.cols);
                let (start, end) = word.range();
                Some(CellRange {
                    revision: replica.screen.history_revision,
                    start_row: start.row,
                    start_col: start.col,
                    end_row: end.row,
                    end_col: end.col,
                })
            })
        })
        .flatten()
        .flatten()
    }

    pub fn copy_selection(&self, host: String, session: u64, range: CellRange) -> Option<String> {
        let id = SessionId(session);
        let reached = self.with_link_value(&host, |link| link.client().zip(link.incarnation(id))).flatten();
        let Some((client, incarnation)) = reached else {
            self.inner.listener.notice(host, "failed".into());
            return None;
        };
        let call = Call::ReadSelection {
            session: id,
            incarnation,
            history_revision: range.revision,
            start: (range.start_row, range.start_col),
            end: (range.end_row, range.end_col),
        };
        match client.call_blocking(call, CONNECT_TIMEOUT) {
            CallResult::Text { text } => Some(text),
            CallResult::Error(error) => {
                self.inner.listener.notice(host, code_name(&error));
                None
            }
            _ => {
                self.inner.listener.notice(host, "failed".into());
                None
            }
        }
    }

    pub fn attach_image(&self, host: String, session: u64, data: Vec<u8>, format: String) -> bool {
        let id = SessionId(session);
        let bytes = data.len();
        let reached = self.with_link_value(&host, |link| link.client().zip(link.incarnation(id))).flatten();
        let Some((client, incarnation)) = reached else {
            tracing::warn!(session, bytes, "upload: no connection to the session's computer");
            self.inner.listener.notice(host, "failed".into());
            return false;
        };
        tracing::info!(session, bytes, format = %format, "upload: sending");
        let started = std::time::Instant::now();
        let answer = client.call_blocking(Call::Upload { data, extension: format }, UPLOAD_WAIT);
        let elapsed_ms = started.elapsed().as_millis() as u64;
        match answer {
            CallResult::Text { text } => {
                tracing::info!(session, bytes, elapsed_ms, path = %text, "upload: kept, pasting the path");
                client.input(id, incarnation, InputEvent::Paste { data: text.into_bytes() });
                true
            }
            CallResult::Error(error) => {
                tracing::warn!(session, bytes, elapsed_ms, code = %code_name(&error), "upload: refused: {error}");
                self.inner.listener.notice(host, code_name(&error));
                false
            }
            other => {
                tracing::warn!(session, bytes, elapsed_ms, ?other, "upload: unexpected answer");
                self.inner.listener.notice(host, "failed".into());
                false
            }
        }
    }
}

const UPLOAD_WAIT: std::time::Duration = std::time::Duration::from_secs(120);

/// A selection taken for copying (`Core::selection_take`): opaque to
/// Kotlin, which only hands it back.
#[derive(uniffi::Object)]
pub struct SelectionRead(crate::host::SelectionRead);
