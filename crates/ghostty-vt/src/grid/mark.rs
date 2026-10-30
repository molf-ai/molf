//! A row of history the engine keeps track of (D330): a pin that scrolling,
//! a reflow on resize and the pruning of history move along with its row,
//! and that reports nothing once the row is gone. What the daemon hangs a
//! mark on — "earlier output came back here" — so that the mark stays on
//! its row without the daemon learning every way the engine renumbers.
//!
//! A child of `grid` for the same reason as `HistoryWatch` is in it: the
//! point, the tracked reference and their C mirrors are `grid`'s.

use std::os::raw::c_int;

use super::{
    DATA_CURSOR_Y, POINT_ACTIVE, POINT_SCREEN, Point, PointCoordinate, TrackedGridRef, active_screen,
    ghostty_terminal_get, ghostty_terminal_grid_ref_track, ghostty_tracked_grid_ref_free,
    ghostty_tracked_grid_ref_point,
};
use crate::{SUCCESS, Term};

/// One tracked row. Dropped before its terminal: freed while the terminal
/// lives, it unregisters itself from it.
pub struct TrackedRow {
    pin: TrackedGridRef,
    /// The grid it was put on: the alternate screen is another grid, and
    /// while it is shown the row is not on view.
    screen: c_int,
}

// A raw pointer into the engine, touched only with the terminal in hand
// (`row` takes it), so under whatever serialises the terminal itself.
unsafe impl Send for TrackedRow {}

impl Term {
    /// A pin on absolute row `row` of the screen on view, counted from the
    /// top of history as `Pos` is; `None` when there is no such row.
    pub fn track_row(&self, row: u64) -> Option<TrackedRow> {
        self.track(Point::new(POINT_SCREEN, 0, u32::try_from(row).ok()?))
    }

    /// The absolute row the cursor is on: where the next line written
    /// lands.
    pub fn cursor_row(&self) -> Option<u64> {
        let mut y: u16 = 0;
        let rc = unsafe { ghostty_terminal_get(self.raw, DATA_CURSOR_Y, &mut y as *mut u16 as *mut _) };
        if rc != SUCCESS {
            return None;
        }
        let pin = self.track(Point::new(POINT_ACTIVE, 0, u32::from(y)))?;
        pin.coordinate()
    }

    fn track(&self, point: Point) -> Option<TrackedRow> {
        let mut pin: TrackedGridRef = std::ptr::null_mut();
        let rc = unsafe { ghostty_terminal_grid_ref_track(self.raw, point, &mut pin) };
        (rc == SUCCESS && !pin.is_null()).then(|| TrackedRow { pin, screen: active_screen(self.raw) })
    }
}

impl TrackedRow {
    /// Where the row is now; `None` while another screen is shown, or once
    /// the row has left history ([`is_gone`](Self::is_gone)).
    pub fn row(&self, term: &Term) -> Option<u64> {
        if active_screen(term.raw) != self.screen {
            return None;
        }
        self.coordinate()
    }

    /// The row was pruned or erased with the history it was in: it will
    /// not come back, and whatever hangs on it can go.
    pub fn is_gone(&self, _term: &Term) -> bool {
        self.coordinate().is_none()
    }

    fn coordinate(&self) -> Option<u64> {
        let mut out = PointCoordinate::default();
        let rc = unsafe { ghostty_tracked_grid_ref_point(self.pin, POINT_SCREEN, &mut out) };
        (rc == SUCCESS).then_some(u64::from(out.y))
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

    /// The row a mark hangs on keeps its text through more output, a
    /// narrower and a wider terminal — a reflow renumbers everything below
    /// a long line — and is found again where it went.
    #[test]
    fn a_tracked_row_follows_its_row_through_output_and_reflow() {
        let mut term = Term::new(40, 6, 1000);
        // Long lines first: at 10 columns each takes four rows.
        for n in 0..5 {
            term.feed(format!("{n} {}\r\n", "x".repeat(34)).as_bytes());
        }
        term.feed(b"\r\n");
        assert_eq!(term.cursor_row(), Some(6), "five lines and a blank one above it");
        let pin = term.track_row(4).expect("a row there");
        let marked = text(&term, 4);
        assert!(marked.starts_with("4 "), "{marked:?}");

        lines(&mut term, "after", 30);
        let row = pin.row(&term).expect("still there");
        assert_eq!(text(&term, row), marked);

        term.resize(10, 6);
        let narrow = pin.row(&term).expect("after the reflow");
        assert!(narrow > row, "long lines above took more rows");
        assert!(text(&term, narrow).starts_with("4 x"), "{:?}", text(&term, narrow));

        term.resize(80, 6);
        let wide = pin.row(&term).expect("after the second reflow");
        assert_eq!(text(&term, wide), marked);
    }

    /// History pruned past the row takes the row with it.
    #[test]
    fn a_tracked_row_goes_with_the_history_it_was_in() {
        let mut term = Term::new(40, 10, 200);
        lines(&mut term, "line", 20);
        let pin = term.track_row(3).expect("a row there");
        assert_eq!(text(&term, 3), "line 3");
        // The engine evicts by page: push well past the limit.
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
    /// not on view; it is back when the program leaves.
    #[test]
    fn the_alternate_screen_hides_a_tracked_row_and_gives_it_back() {
        let mut term = Term::new(40, 10, 1000);
        lines(&mut term, "line", 5);
        let pin = term.track_row(2).expect("a row there");
        term.feed(b"\x1b[?1049h");
        assert_eq!(pin.row(&term), None);
        assert!(!pin.is_gone(&term));
        term.feed(b"\x1b[?1049l");
        assert_eq!(pin.row(&term), Some(2));
    }
}
