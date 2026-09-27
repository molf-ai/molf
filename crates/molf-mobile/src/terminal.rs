//! A showing, as Kotlin sees it (MB-3): attaching a session, its copy of
//! the screen, keys and text into it, and the picture under the finger.

use molf_proto::{
    Call, CallResult, InputEvent, KeyAction, KeyInput, Pos, SessionId,
    selection::{Granularity, Selection, Side},
};

use crate::{
    api::{Core, code_name},
    host::CONNECT_TIMEOUT,
    types::{CellRange, ExtraKeyInfo, ExtraKeyRow, ScreenSnapshot, ScrollPosition, engine_key},
};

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
}
