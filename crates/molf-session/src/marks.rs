//! Marks on rows of a session's history (D330): something the daemon says
//! about a row — "the output before this came back after a restart" —
//! that is not written into it. A mark hangs on a row the engine tracks,
//! so scrolling, a reflow and pruned history move it or take it away
//! without the daemon following; a viewer is told the row and the kind,
//! and words it in its own language.
//!
//! Marks live on the primary screen, the one with history, and are kept by
//! their row there whichever screen is on view: a capture or a checkpoint
//! taken while vim holds the alternate screen keeps them all.
//!
//! The engine's snapshot does not keep tracked rows, so the holder is
//! handed the marks beside it, in the same blob: a daemon that adopts the
//! session puts them back on the rows they were on.

use ghostty_vt::{Term, TrackedRow};

use crate::Session;

/// What a mark says. Data only: the words are the viewer's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkKind {
    /// The output above this row came back after the daemon was gone — a
    /// reboot, a shutdown (D328), a takeover — or, with `written: None`,
    /// could not come back. `written` is when it was written, in seconds
    /// since the Unix epoch.
    Restored { written: Option<i64> },
}

/// The marks of one session: under their own lock, always taken after the
/// engine's, since a tracked row is only read with the terminal in hand.
#[derive(Default)]
pub(crate) struct Marks {
    placed: Vec<(TrackedRow, MarkKind)>,
    /// Marks a takeover found while a full-screen program held the
    /// alternate screen, by their row on the primary screen: the engine
    /// pins rows only of the screen on view, so they are pinned the moment
    /// the primary screen is on view again. Until then they keep the
    /// number the snapshot gave them; a resize in between reflows the
    /// primary history under them unseen (an assumption the spec states,
    /// daemon.md PR6a).
    waiting: Vec<(u64, MarkKind)>,
}

impl Marks {
    /// Marks put back on a restored terminal, at the rows they had when
    /// the snapshot was taken. One whose row is not there is not put back.
    pub(crate) fn place(term: &Term, saved: Vec<(u64, MarkKind)>) -> Self {
        let mut marks = Self { placed: Vec::new(), waiting: saved };
        marks.settle(term);
        marks
    }

    /// A mark on the row the cursor is on — under output brought back, or
    /// on a screen that starts clean. Nothing while the alternate screen
    /// is on view: no history there to mark.
    pub(crate) fn at_cursor(&mut self, term: &Term, kind: MarkKind) {
        if let Some(pin) = term.cursor_row().and_then(|row| term.track_primary_row(row)) {
            self.placed.push((pin, kind));
        }
    }

    /// Whether some marks wait for the primary screen.
    #[cfg(test)]
    pub(crate) fn waiting(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// The waiting marks pinned, if the primary screen is on view now.
    pub(crate) fn settle(&mut self, term: &Term) {
        if self.waiting.is_empty() || !term.primary_on_view() {
            return;
        }
        for (row, kind) in std::mem::take(&mut self.waiting) {
            if let Some(pin) = term.track_primary_row(row) {
                self.placed.push((pin, kind));
            }
        }
    }

    /// Every mark by its row on the primary screen, in the order of the
    /// rows, whichever screen is on view — what a capture for the disk and
    /// a checkpoint for the holder keep. Marks whose rows left the history
    /// are forgotten on the way.
    pub(crate) fn primary(&mut self, term: &Term) -> Vec<(u64, MarkKind)> {
        self.settle(term);
        self.placed.retain(|(pin, _)| !pin.is_gone(term));
        let mut rows: Vec<(u64, MarkKind)> =
            self.placed.iter().filter_map(|(pin, kind)| pin.row(term).map(|row| (row, *kind))).collect();
        rows.extend(self.waiting.iter().copied());
        rows.sort_by_key(|(row, _)| *row);
        rows
    }

    /// The marks a viewer sees now: none while a full-screen program holds
    /// the alternate screen.
    pub(crate) fn on_view(&mut self, term: &Term) -> Vec<(u64, MarkKind)> {
        if !term.primary_on_view() {
            return Vec::new();
        }
        self.primary(term)
    }
}

impl Session {
    /// The last `lines` of output for the disk (spec/daemon.md DM12a) and
    /// the kinds of the marks on them, in the order of the lines the
    /// capture gives them. Under the engine's lock only what must be read
    /// there is read (`Term::capture_output`); a full-screen program's
    /// snapshot is decoded by `Capture::finish`, by whoever calls this,
    /// after the lock is gone. `None` when the engine could not take its
    /// snapshot.
    pub fn capture_output(&self, lines: u64) -> Option<(ghostty_vt::Capture, Vec<MarkKind>)> {
        let term = self.shared.term.lock().unwrap();
        let marks = self.shared.marks.lock().unwrap().primary(&term);
        let rows: Vec<u64> = marks.iter().map(|(row, _)| *row).collect();
        let capture = term.capture_output(lines, &rows);
        drop(term);
        match capture {
            Ok(capture) => Some((capture, marks.into_iter().map(|(_, kind)| kind).collect())),
            Err(error) => {
                tracing::warn!(session = self.id.0, "the output could not be captured: {error}");
                None
            }
        }
    }
}

/// Ahead of the engine's own blob when there are marks; without it the
/// blob is the engine's alone, as a session that never had a mark leaves.
/// The engine's blob starts with its commit, never with this.
const MAGIC: &[u8] = b"molf-marks\0";
/// Row, kind, whether there is a time, the time.
const ENTRY: usize = 8 + 1 + 1 + 8;
const RESTORED: u8 = 0;

/// What goes in front of the engine's snapshot for the holder: the marks,
/// by their rows on the primary screen. Empty when there are none.
pub(crate) fn header(marks: &[(u64, MarkKind)]) -> Vec<u8> {
    if marks.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(MAGIC.len() + 4 + marks.len() * ENTRY);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(marks.len() as u32).to_le_bytes());
    for (row, kind) in marks {
        out.extend_from_slice(&row.to_le_bytes());
        match kind {
            MarkKind::Restored { written } => {
                out.push(RESTORED);
                out.push(u8::from(written.is_some()));
                out.extend_from_slice(&written.unwrap_or(0).to_le_bytes());
            }
        }
    }
    out
}

/// The engine's snapshot and the marks a holder kept beside it. A blob
/// without marks is the engine's whole; one whose marks cannot be read
/// gives none rather than none of the screen.
pub(crate) fn unwrap(blob: &[u8]) -> (&[u8], Vec<(u64, MarkKind)>) {
    let Some(rest) = blob.strip_prefix(MAGIC) else { return (blob, Vec::new()) };
    let Some((count, rest)) = rest.split_first_chunk::<4>() else { return (blob, Vec::new()) };
    let count = u32::from_le_bytes(*count) as usize;
    let Some(table) = rest.get(..count.saturating_mul(ENTRY)) else { return (blob, Vec::new()) };
    let mut marks = Vec::with_capacity(count);
    for entry in table.chunks_exact(ENTRY) {
        let row = u64::from_le_bytes(entry[..8].try_into().expect("eight bytes"));
        let time = i64::from_le_bytes(entry[10..18].try_into().expect("eight bytes"));
        // A kind of a later build: its row is left unmarked.
        if entry[8] == RESTORED {
            marks.push((row, MarkKind::Restored { written: (entry[9] != 0).then_some(time) }));
        }
    }
    (&rest[table.len()..], marks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_marks_ride_beside_the_snapshot_and_a_bare_one_is_the_engines() {
        let marks =
            [(7, MarkKind::Restored { written: Some(1_793_378_520) }), (9, MarkKind::Restored { written: None })];
        let mut wrapped = header(&marks);
        wrapped.extend_from_slice(b"engine");
        assert_eq!(unwrap(&wrapped), (&b"engine"[..], marks.to_vec()));
        assert!(header(&[]).is_empty());
        assert_eq!(unwrap(b"engine"), (&b"engine"[..], Vec::new()));
    }

    fn lines(term: &mut Term, count: usize) {
        for n in 0..count {
            term.feed(format!("line {n}\r\n").as_bytes());
        }
    }

    /// A mark put back on a restored terminal sits on the row it was on —
    /// and one taken while vim holds the alternate screen is kept by its
    /// primary row, waits through a takeover under vim, and lands on its
    /// row once vim is gone.
    #[test]
    fn marks_come_back_on_their_rows_after_a_snapshot_even_under_a_full_screen_program() {
        let mut term = Term::new(40, 6, 1000);
        lines(&mut term, 20);
        let mut marks = Marks::default();
        term.feed(b"\x1b[3A");
        marks.at_cursor(&term, MarkKind::Restored { written: Some(5) });
        let row = term.cursor_row().unwrap();
        term.feed(b"\x1b[3B");
        term.feed(b"\x1b[?1049hvim's frame");
        assert_eq!(marks.on_view(&term), [], "not on view under vim");
        let kept = marks.primary(&term);
        assert_eq!(kept, [(row, MarkKind::Restored { written: Some(5) })], "but kept");

        let blob = term.snapshot_after(header(&kept)).unwrap();
        drop(marks);
        let (engine, saved) = unwrap(&blob);
        let mut restored = Term::restore(engine, 1000).unwrap();
        let mut back = Marks::place(&restored, saved);
        assert!(back.waiting(), "no history on view to pin it to");
        assert_eq!(back.primary(&restored), kept, "a second checkpoint keeps it too");
        restored.feed(b"\x1b[?1049l");
        back.settle(&restored);
        assert!(!back.waiting());
        assert_eq!(back.on_view(&restored), kept);
        let text = restored.read_text(ghostty_vt::Pos { row, col: 0 }, ghostty_vt::Pos { row, col: 39 }).unwrap();
        assert_eq!(text.trim(), "line 17");
        drop(back);
    }
}
