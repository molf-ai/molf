//! Marks on rows of a session's history (D330): something the daemon says
//! about a row — "the output before this came back after a restart" —
//! that is not written into it. A mark hangs on a row the engine tracks,
//! so scrolling, a reflow and pruned history move it or take it away
//! without the daemon following; a viewer is told the row and the kind,
//! and words it in its own language.
//!
//! The engine's snapshot does not keep tracked rows, so the holder is
//! handed the marks beside it, in the same blob: a daemon that adopts the
//! session puts them back on the rows they were on.

use ghostty_vt::{Term, TrackedRow};

use crate::Session;

/// What a mark says. Data only: the words are the viewer's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkKind {
    /// The output above this row came back after the daemon was gone —
    /// a reboot, a shutdown (D328). `written` is when it was written, in
    /// seconds since the Unix epoch; `None` when it could not be read
    /// back and nothing came.
    Restored { written: Option<i64> },
}

/// The marks of one session: under their own lock, always taken after the
/// engine's, since a tracked row is only read with the terminal in hand.
pub(crate) type Marks = Vec<(TrackedRow, MarkKind)>;

impl Session {
    /// Puts a mark on absolute row `row` of the history, numbered as
    /// `Pos` and the scrollbar are. `false` when there is no such row.
    /// Not output — no event is told, nothing counts as new — so asking
    /// for a frame afterwards is the caller's part, as after `scroll`.
    pub fn mark(&self, row: u64, kind: MarkKind) -> bool {
        let term = self.shared.term.lock().unwrap();
        let Some(pin) = term.track_row(row) else { return false };
        self.shared.marks.lock().unwrap().push((pin, kind));
        true
    }

    /// The absolute row the cursor is on: where the next line fed lands.
    pub fn cursor_row(&self) -> Option<u64> {
        self.shared.term.lock().unwrap().cursor_row()
    }

    /// The last `lines` of output for the disk (plan restore.md, step 2)
    /// and the kinds of the marks on them, in the order of the lines the
    /// capture gives them. Under the engine's lock only text is read; a
    /// full-screen program's snapshot is decoded by `Capture::finish`, by
    /// whoever calls this, after the lock is gone. `None` when the engine
    /// could not take its snapshot.
    pub fn capture_output(&self, lines: u64) -> Option<(ghostty_vt::Capture, Vec<MarkKind>)> {
        let term = self.shared.term.lock().unwrap();
        let marks = on_view(&term, &mut self.shared.marks.lock().unwrap());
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

    /// Every mark on view now, by absolute row; marks whose rows left the
    /// history are forgotten on the way.
    pub fn marks(&self) -> Vec<(u64, MarkKind)> {
        let term = self.shared.term.lock().unwrap();
        on_view(&term, &mut self.shared.marks.lock().unwrap())
    }
}

/// The marks on view, by row, in the order of the rows; gone ones dropped.
pub(crate) fn on_view(term: &Term, marks: &mut Marks) -> Vec<(u64, MarkKind)> {
    marks.retain(|(pin, _)| !pin.is_gone(term));
    let mut rows: Vec<(u64, MarkKind)> =
        marks.iter().filter_map(|(pin, kind)| pin.row(term).map(|row| (row, *kind))).collect();
    rows.sort_by_key(|(row, _)| *row);
    rows
}

/// Marks put back on a restored terminal, at the rows they had when the
/// snapshot was taken. One whose row is not there is not put back.
pub(crate) fn place(term: &Term, saved: Vec<(u64, MarkKind)>) -> Marks {
    saved.into_iter().filter_map(|(row, kind)| term.track_row(row).map(|pin| (pin, kind))).collect()
}

/// Ahead of the engine's own blob when there are marks; without it the
/// blob is the engine's alone, as a session that never had a mark leaves.
/// The engine's blob starts with its commit, never with this.
const MAGIC: &[u8] = b"molf-marks\0";
/// Row, kind, whether there is a time, the time.
const ENTRY: usize = 8 + 1 + 1 + 8;
const RESTORED: u8 = 0;

/// The engine's snapshot with the marks beside it, for the holder.
pub(crate) fn wrap(blob: Vec<u8>, marks: &[(u64, MarkKind)]) -> Vec<u8> {
    if marks.is_empty() {
        return blob;
    }
    let mut out = Vec::with_capacity(MAGIC.len() + 4 + marks.len() * ENTRY + blob.len());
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
    out.extend_from_slice(&blob);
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
        let wrapped = wrap(b"engine".to_vec(), &marks);
        assert_eq!(unwrap(&wrapped), (&b"engine"[..], marks.to_vec()));
        assert_eq!(wrap(b"engine".to_vec(), &[]), b"engine");
        assert_eq!(unwrap(b"engine"), (&b"engine"[..], Vec::new()));
    }

    /// A mark put back on a restored terminal sits on the row it was on.
    #[test]
    fn marks_come_back_on_their_rows_after_a_snapshot() {
        let mut term = Term::new(40, 6, 1000);
        for n in 0..20 {
            term.feed(format!("line {n}\r\n").as_bytes());
        }
        let mut marks: Marks = vec![(term.track_row(4).unwrap(), MarkKind::Restored { written: Some(5) })];
        let blob = wrap(term.snapshot().unwrap(), &on_view(&term, &mut marks));
        drop(marks);
        let (engine, saved) = unwrap(&blob);
        let restored = Term::restore(engine, 1000).unwrap();
        let mut back = place(&restored, saved);
        assert_eq!(on_view(&restored, &mut back), [(4, MarkKind::Restored { written: Some(5) })]);
        drop(back);
    }
}
