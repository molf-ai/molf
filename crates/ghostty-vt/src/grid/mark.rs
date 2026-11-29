//! A row of history the engine keeps track of (D330): a pin that scrolling,
//! a reflow on resize and the pruning of history move along with its row,
//! and that reports nothing once the row is gone. What the daemon hangs a
//! mark on — "earlier output came back here" — so that the mark stays on
//! its row without the daemon learning every way the engine renumbers.
//!
//! A child of `grid` for the same reason as `HistoryWatch` is in it: the
//! point, the tracked reference and their C mirrors are `grid`'s.

use super::{
    DATA_CURSOR_Y, POINT_ACTIVE, POINT_SCREEN, Point, PointCoordinate, SCREEN_PRIMARY, TrackedGridRef, active_screen,
    ghostty_terminal_get, ghostty_terminal_grid_ref_track, ghostty_tracked_grid_ref_free,
    ghostty_tracked_grid_ref_point,
};
use crate::{SUCCESS, Term};

/// One tracked row of the primary screen. Dropped before its terminal:
/// freed while the terminal lives, it unregisters itself from it.
pub struct TrackedRow {
    pin: TrackedGridRef,
}

// A raw pointer into the engine, touched only with the terminal in hand
// (every method takes it), so under whatever serialises the terminal itself.
unsafe impl Send for TrackedRow {}

impl Term {
    /// A pin on absolute row `row` of the primary screen, counted from the
    /// top of its history as `Pos` is; `None` when there is no such row —
    /// and while the alternate screen is on view: the engine pins rows only
    /// of the screen on view, and a full-screen program's screen has no
    /// history to mark.
    pub fn track_primary_row(&self, row: u64) -> Option<TrackedRow> {
        if !self.primary_on_view() {
            return None;
        }
        let mut pin: TrackedGridRef = std::ptr::null_mut();
        let point = Point::new(POINT_SCREEN, 0, u32::try_from(row).ok()?);
        let rc = unsafe { ghostty_terminal_grid_ref_track(self.raw, point, &mut pin) };
        (rc == SUCCESS && !pin.is_null()).then_some(TrackedRow { pin })
    }

    /// The absolute row the cursor is on: where the next line written
    /// lands. `None` while the alternate screen is on view.
    pub fn cursor_row(&self) -> Option<u64> {
        if !self.primary_on_view() {
            return None;
        }
        let mut y: u16 = 0;
        let rc = unsafe { ghostty_terminal_get(self.raw, DATA_CURSOR_Y, &mut y as *mut u16 as *mut _) };
        if rc != SUCCESS {
            return None;
        }
        let mut pin: TrackedGridRef = std::ptr::null_mut();
        let rc =
            unsafe { ghostty_terminal_grid_ref_track(self.raw, Point::new(POINT_ACTIVE, 0, u32::from(y)), &mut pin) };
        if rc != SUCCESS || pin.is_null() {
            return None;
        }
        let pin = TrackedRow { pin };
        pin.row(self)
    }

    /// Whether the primary screen is the one on view: no full-screen
    /// program holds the alternate one.
    pub fn primary_on_view(&self) -> bool {
        active_screen(self.raw) == SCREEN_PRIMARY
    }
}

impl TrackedRow {
    /// Where the row is now, numbered on the primary screen whichever
    /// screen is on view — the number a capture or a snapshot of the
    /// primary history uses; `None` once the row has left history.
    pub fn row(&self, _term: &Term) -> Option<u64> {
        let mut out = PointCoordinate::default();
        let rc = unsafe { ghostty_tracked_grid_ref_point(self.pin, POINT_SCREEN, &mut out) };
        (rc == SUCCESS).then_some(u64::from(out.y))
    }

    /// Where the row is on view: `None` while a full-screen program holds
    /// the alternate screen, and once the row is gone.
    pub fn shown(&self, term: &Term) -> Option<u64> {
        if !term.primary_on_view() {
            return None;
        }
        self.row(term)
    }

    /// The row was pruned or erased with the history it was in: it will
    /// not come back, and whatever hangs on it can go.
    pub fn is_gone(&self, term: &Term) -> bool {
        self.row(term).is_none()
    }
}

impl Drop for TrackedRow {
    fn drop(&mut self) {
        unsafe { ghostty_tracked_grid_ref_free(self.pin) };
    }
}

#[cfg(test)]
mod tests {
    use crate::{Pos, Term};

    fn text(term: &Term, row: u64) -> String {
        term.read_text(Pos { row, col: 0 }, Pos { row, col: u16::MAX }).unwrap_or_default()
    }

    fn lines(term: &mut Term, prefix: &str, count: usize) {
        for n in 0..count {
            term.feed(format!("{prefix} {n}\r\n").as_bytes());
        }
    }

    /// The row a mark hangs on keeps its text while output prunes the
    /// history above it — every absolute row number moves down — and
    /// through a narrower and a wider terminal, where a reflow renumbers
    /// everything below a long line.
    #[test]
    fn a_tracked_row_follows_its_row_through_pruning_and_reflow() {
        // History of a few pages: the engine evicts a page at a time, and
        // where a page ends is its business — pins in an evicted page go,
        // and the ones in the pages after it move up.
        let mut term = Term::new(40, 6, 3_000);
        // A pin on every fiftieth line, a long one — at 10 columns it takes
        // four rows.
        let mut pins = Vec::new();
        for n in 0..12_000 {
            if n % 50 == 0 {
                term.feed(format!("{n} {}\r\n", "x".repeat(34)).as_bytes());
                let row = term.cursor_row().unwrap() - 1;
                pins.push((term.track_primary_row(row).expect("a row there"), row, text(&term, row)));
            } else {
                term.feed(format!("line {n}\r\n").as_bytes());
            }
        }
        assert!(pins.iter().any(|(pin, ..)| pin.is_gone(&term)), "nothing was pruned");
        let (pin, was, marked) = pins
            .iter()
            .find(|(pin, was, _)| pin.row(&term).is_some_and(|now| now < *was))
            .expect("pruning moved a row that stayed");
        let moved = pin.row(&term).unwrap();
        assert!(moved < *was);
        assert_eq!(&text(&term, moved), marked, "the same row, renumbered");

        term.resize(10, 6, crate::CellPixels::NOMINAL);
        let narrow = pin.row(&term).expect("after the reflow");
        assert!(text(&term, narrow).starts_with(marked.split(' ').next().unwrap()), "{:?}", text(&term, narrow));
        term.resize(80, 6, crate::CellPixels::NOMINAL);
        let wide = pin.row(&term).expect("after the second reflow");
        assert_eq!(&text(&term, wide), marked);
    }

    /// History pruned past the row takes the row with it.
    #[test]
    fn a_tracked_row_goes_with_the_history_it_was_in() {
        let mut term = Term::new(40, 10, 200);
        lines(&mut term, "line", 20);
        let pin = term.track_primary_row(3).expect("a row there");
        assert_eq!(text(&term, 3), "line 3");
        let mut gone = false;
        for n in 0..5000 {
            term.feed(format!("more {n}\r\n").as_bytes());
            if pin.is_gone(&term) {
                gone = true;
                break;
            }
            let row = pin.row(&term).expect("there until it is gone");
            assert_eq!(text(&term, row), "line 3");
        }
        assert!(gone, "never pruned");
        assert_eq!(pin.row(&term), None);
    }

    /// While a full-screen program holds the alternate screen the row is
    /// not on view, and still has its number on the primary screen — what
    /// a capture and a snapshot taken under vim need. No new row can be
    /// pinned then: there is no history on the alternate screen.
    #[test]
    fn under_the_alternate_screen_a_row_keeps_its_primary_number() {
        let mut term = Term::new(40, 10, 1000);
        lines(&mut term, "line", 5);
        let pin = term.track_primary_row(2).expect("a row there");
        term.feed(b"\x1b[?1049h");
        assert_eq!(pin.shown(&term), None);
        assert_eq!(pin.row(&term), Some(2));
        assert!(term.track_primary_row(2).is_none());
        assert_eq!(term.cursor_row(), None);
        term.feed(b"\x1b[?1049l");
        assert_eq!(pin.shown(&term), Some(2));
    }
}
