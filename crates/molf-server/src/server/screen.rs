//! The calls about one showing of a session: attaching and letting go, its
//! size, scrolling, search and reading a selection — everything that speaks
//! about the picture this connection holds.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use molf_proto::{
    CallError, CallResult, CellPixels, ErrorCode, RefusedReason, ScrollTo, SearchDirection, SearchMatch, SessionId,
    Update,
};
use molf_session::Size;

use super::{Attachment, Connection};
use crate::{
    convert,
    entry::{Entry, Watcher},
    tracker::ScreenTracker,
};

/// The smallest pty a showing may give a session. A window folded to a
/// strip, or one caught mid-resize, asks for one row, and an agent's TUI
/// then redraws a single line for ever (Claude Code under tmux at 145×1,
/// research/remote-ssh §4). Below this the showing draws a corner of a
/// larger screen instead (T3).
const LEAST_COLS: u16 = 20;
const LEAST_ROWS: u16 = 4;

/// The largest a showing may be. An 8K display in a six-pixel font is
/// 1280 columns; nobody shows more, and a number sent by mistake — or on
/// purpose — must not make a pty a program cannot draw or an engine that
/// allocates for sixty-five thousand columns.
const MOST_COLS: u16 = 1500;
const MOST_ROWS: u16 = 500;

/// The largest side of a cell a showing may name, in device pixels: a
/// quarter of a 4K display for one character is nobody's font, and the
/// engine multiplies it by the columns.
const MOST_CELL: u16 = 1024;

/// A showing's size within bounds: no smaller than a program can draw in,
/// no larger than anybody shows, and no more cells than a message carries
/// (`tracker::MOST_CELLS`) — it becomes the pty's size, and with it every
/// other showing's screen. Its cell is the one it named; a client that
/// draws nothing names none, and a zero is no cell: both show in the
/// nominal one.
pub(super) fn sane_size(cols: u16, rows: u16, cell: Option<CellPixels>) -> Size {
    let cols = cols.clamp(LEAST_COLS, MOST_COLS);
    let fits = (crate::tracker::MOST_CELLS / usize::from(cols)).min(usize::from(MOST_ROWS)) as u16;
    let cell = match cell {
        Some(CellPixels(width, height)) if width > 0 && height > 0 => {
            molf_session::CellPixels { width: width.min(MOST_CELL), height: height.min(MOST_CELL) }
        }
        _ => molf_session::CellPixels::NOMINAL,
    };
    Size::new(cols, rows.clamp(LEAST_ROWS, fits)).with_cell(cell)
}

impl Connection {
    pub(super) fn detach(&mut self, session: SessionId) -> CallResult {
        if let Some(attachment) = self.attachments.remove(&session) {
            attachment.entry.remove_watcher(self.client);
            // A phone that goes to the background detaches (MB7); the live
            // layer reads it here.
            if self.peer.is_some() {
                tracing::info!(session = session.0, "phone detached");
            }
        }
        CallResult::Ok
    }

    pub(super) fn resize(&mut self, session: SessionId, size: Size, overscan: u16) -> Result<(), CallError> {
        let (hub, client) = (self.hub.clone(), self.client);
        let attachment = self.interactive(session)?;
        // How many of them go is settled when a screen is sent, by the
        // screen as it is then (`tracker::fitting_overscan`).
        let overscan = overscan.min(MOST_ROWS);
        attachment.size = size;
        attachment.entry.set_overscan(client, overscan);
        hub.resize(&attachment.entry, size);
        // A reflow reads every page back.
        hub.read_history(&attachment.entry);
        // The geometry moved, so whatever the client holds cannot be
        // patched. A new tracker turns the next update into a full one.
        attachment.tracker = ScreenTracker::with_overscan(overscan);
        attachment.seen_generation = None;
        Ok(())
    }

    pub(super) fn scroll(&mut self, session: SessionId, to: ScrollTo) -> Result<(), CallError> {
        let hub = self.hub.clone();
        let attachment = self.interactive(session)?;
        if let Some(live) = attachment.entry.live() {
            live.scroll(convert::scroll(to));
        }
        hub.read_history(&attachment.entry);
        // Rendered right here rather than on the next frame: this is the one
        // call a person makes with their hand on a wheel.
        attachment.entry.render_now();
        Ok(())
    }

    pub(super) fn search(
        &mut self,
        session: SessionId,
        incarnation: u32,
        query: &str,
        query_revision: u64,
        direction: SearchDirection,
    ) -> CallResult {
        let entry = match self.checked(session, incarnation) {
            Ok(entry) => entry,
            Err(error) => return CallResult::Error(error),
        };
        let found = entry
            .live()
            .and_then(|live| live.search(query, convert::direction(direction)))
            .map(|m| SearchMatch { row: m.row, col: m.col, len: m.len });
        self.hub.read_history(&entry);
        // The engine has moved the viewport to the match, and the match is in
        // that viewport's rows: the picture of it goes into the queue ahead
        // of the answer, or the window would mark the match on the rows it
        // had before the scroll.
        entry.render_now();
        self.flush_screen(session);
        CallResult::Match { query_revision, found }
    }

    pub(super) fn search_close(&self, session: SessionId) -> Result<(), CallError> {
        let entry = self.hub.find(session)?;
        if let Some(live) = entry.live() {
            live.search_close();
        }
        entry.invalidate();
        self.hub.request_pump();
        Ok(())
    }

    pub(super) fn read_selection(
        &self,
        session: SessionId,
        incarnation: u32,
        history_revision: u64,
        start: (u64, u16),
        end: (u64, u16),
    ) -> CallResult {
        let entry = match self.checked(session, incarnation) {
            Ok(entry) => entry,
            Err(error) => return CallResult::Error(error),
        };
        let Some(live) = entry.live() else {
            return CallResult::Error(CallError::new(ErrorCode::Missing));
        };
        // The revision is checked and the rows are read under one lock of the
        // engine: if rows have shifted since the person selected, copying
        // would copy other text, and an eviction cannot slip in between (T6).
        match live.read_text_at(history_revision, start, end) {
            Ok(text) => {
                self.hub.read_history(&entry);
                CallResult::Text { text }
            }
            Err(_) => {
                CallResult::Error(CallError::mismatch(ErrorCode::Stale, history_revision, live.history_revision()))
            }
        }
    }

    pub(super) fn attach(
        &mut self,
        session: SessionId,
        size: Size,
        interval_ms: Option<u32>,
        observer: bool,
        overscan: u16,
    ) -> Result<CallResult, CallError> {
        let entry = self.hub.find(session)?;
        // How many of them go is settled when a screen is sent, by the
        // screen as it is then (`tracker::fitting_overscan`).
        let overscan = overscan.min(MOST_ROWS);
        // One interactive showing per session, and it belongs to the GUI
        // (DM8). Anyone else looking while a GUI is there looks and does not
        // touch: no resize, no scroll, no typing.
        let observer = observer || self.hub.is_observer(self.client);
        let was = entry.size();
        if !observer {
            self.hub.resize(&entry, size);
        }
        // A session nobody has answered for yet — one a new daemon restored
        // (DM13) — answers in the theme of whoever looks at it first.
        if let Some(theme) = self.theme
            && entry.theme_owner() == 0
        {
            self.hub.set_theme(&entry, self.client, theme);
        }
        entry.add_watcher(Watcher { client: self.client, waker: Arc::downgrade(&self.outbox.waker()), overscan });
        entry.render_now();

        // A fresh tracker means the reply is a full screen, which is what
        // attaching is: the client has nothing, so patching is not on offer.
        // The screen, its generation and its incarnation are one reading: a
        // publish between separate reads would mark as seen a screen the
        // client never got.
        let mut tracker = ScreenTracker::with_overscan(overscan);
        let published = entry.published();
        let delta = tracker
            .delta(session, published.incarnation, &published.screen)
            .expect("a fresh tracker always yields a full screen");
        // A first screen larger than a message may be would not be sent
        // (`Connection::say`), and a client attached without it would be
        // sent changes to a screen it never got. Found out here, before
        // anything of the attaching stays: the pty goes back to the size
        // it had, and whatever this client was shown of the session
        // before is as it was.
        let result = CallResult::Screen { screen: delta };
        let fits = self.encoding.encode(&result).is_ok_and(|bytes| bytes.len() < molf_proto::MAX_MESSAGE);
        if !fits {
            if !self.attachments.contains_key(&session) {
                entry.remove_watcher(self.client);
            }
            if !observer && entry.size() != was {
                self.hub.resize(&entry, was);
            }
            return Err(CallError::new(ErrorCode::TooLarge));
        }
        self.attachments.insert(
            session,
            Attachment {
                entry,
                tracker,
                interval: Duration::from_millis(interval_ms.unwrap_or(0) as u64),
                last_sent: Instant::now(),
                awaiting: None,
                seen_generation: Some(published.generation),
                incarnation: published.incarnation,
                observer,
                size,
            },
        );
        Ok(result)
    }

    /// The newest picture of one attached session, queued now — so that a
    /// reply queued after it reaches the client after the screen it speaks
    /// about. Only this attachment, and only through the queue: moving every
    /// screen ahead of replies would overtake the answer to `Attach`, which
    /// must arrive before the deltas that patch it.
    ///
    /// It does not wait for the last screen's ack: the answer must not speak
    /// of a picture the client does not have. One more screen in flight,
    /// and only on a search.
    fn flush_screen(&mut self, session: SessionId) {
        // Through the outbox, to stand before the answer in it; if it
        // proves too large to send, `Connection::say` tells the showing.
        if let Some(attachment) = self.attachments.get_mut(&session)
            && let Some(delta) = attachment.catch_up(session, Instant::now())
        {
            self.outbox.update(Update::Screen { delta });
        }
    }

    fn interactive(&mut self, session: SessionId) -> Result<&mut Attachment, CallError> {
        match self.attachments.get_mut(&session) {
            Some(attachment) if attachment.observer => Err(CallError::refused(RefusedReason::Observer)),
            Some(attachment) => Ok(attachment),
            None => Err(CallError::new(ErrorCode::NoSuchSession).with_message("not attached")),
        }
    }

    fn checked(&self, session: SessionId, incarnation: u32) -> Result<Arc<Entry>, CallError> {
        let entry = self.hub.find(session)?;
        let current = entry.incarnation();
        if current != incarnation {
            return Err(CallError::mismatch(ErrorCode::StaleIncarnation, incarnation, current));
        }
        Ok(entry)
    }
}

#[cfg(test)]
mod size_tests {
    use super::*;

    /// Whatever is asked for, a showing — and so the pty — stays within
    /// the cells a message carries and no smaller than a program can draw
    /// in; what real windows ask for is untouched.
    #[test]
    fn a_showing_is_within_bounds_whatever_it_asks_for() {
        for (cols, rows) in [(u16::MAX, u16::MAX), (1500, 500), (20, 500), (1, 1)] {
            let Size { cols, rows, .. } = sane_size(cols, rows, None);
            assert!(usize::from(cols) * usize::from(rows) <= crate::tracker::MOST_CELLS, "{cols}x{rows}");
            assert!(cols >= LEAST_COLS && rows >= LEAST_ROWS);
        }
        for (cols, rows) in [(80, 24), (550, 150), (1280, 160)] {
            assert_eq!(sane_size(cols, rows, None), Size::new(cols, rows));
        }
    }

    /// The cell is the showing's own when it names one a font could have;
    /// otherwise the nominal one — never a zero for the engine to divide
    /// by.
    #[test]
    fn a_showing_without_a_cell_has_the_nominal_one() {
        use molf_session::CellPixels as Cell;
        assert_eq!(sane_size(80, 24, None).cell, Cell::NOMINAL);
        assert_eq!(sane_size(80, 24, Some(CellPixels(0, 20))).cell, Cell::NOMINAL);
        assert_eq!(sane_size(80, 24, Some(CellPixels(9, 19))).cell, Cell { width: 9, height: 19 });
        assert_eq!(sane_size(80, 24, Some(CellPixels(u16::MAX, 19))).cell, Cell { width: MOST_CELL, height: 19 });
    }
}
