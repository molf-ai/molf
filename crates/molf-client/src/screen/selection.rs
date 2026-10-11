//! Selection on a copy of the screen (T6). Entirely the client's: the daemon
//! hears about it only when the text is copied.
//!
//! Rows are absolute ([`Pos`]), so a selection stays on its text while the
//! view scrolls under it.

use super::grid::RowText;
use molf_proto::{Line, Pos, Span};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Granularity {
    Cell,
    /// Double click.
    Word,
    /// Triple click.
    Line,
}

/// Which half of its cell the pointer is over. A drag by cells runs between
/// the edges of cells, not over whole cells: the edge nearest the pointer is
/// where the selection ends, so it neither runs ahead of the pointer nor lags
/// behind where the drag began. Taking the cell under the pointer whole, as
/// the first version did, put either end up to a cell off the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    /// By words and rows, the first and last cell of the unit, inclusive. By
    /// cells, the edge the pointer was nearest, twice: column `c` is the edge
    /// before cell `c`, and `cols` the one after the last cell.
    anchor: (Pos, Pos),
    head: (Pos, Pos),
    granularity: Granularity,
    cols: u16,
}

/// What a word is made of besides letters and digits (T6): enough to take a
/// path or an identifier in one double click.
fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | '/')
}

/// The unit under a position: the nearest edge of a cell, the word around
/// it, or the whole row. `row` is the screen row the position is on, when it
/// is visible.
fn unit(at: Pos, side: Side, granularity: Granularity, row: Option<&[Span]>, cols: u16) -> (Pos, Pos) {
    match (granularity, row) {
        (Granularity::Cell, _) => {
            let edge = Pos { row: at.row, col: (at.col + (side == Side::Right) as u16).min(cols) };
            (edge, edge)
        }
        (_, None) => (at, at),
        (Granularity::Line, Some(_)) => (Pos { row: at.row, col: 0 }, Pos { row: at.row, col: cols.saturating_sub(1) }),
        (Granularity::Word, Some(row)) => {
            let text = RowText::new(row);
            let Some(index) = text.index_at_col(at.col) else { return (at, at) };
            let ch = text.first_char(index);
            let kind = is_word(ch);
            // A run of the same kind: a word, or the punctuation between two.
            let same = |i: usize| {
                let other = text.first_char(i);
                is_word(other) == kind && (kind || other == ch)
            };
            let mut start = index;
            while start > 0 && same(start - 1) {
                start -= 1;
            }
            let mut end = index;
            while end + 1 < text.cells.len() && same(end + 1) {
                end += 1;
            }
            (Pos { row: at.row, col: text.cells[start].col }, Pos { row: at.row, col: text.cells[end].last_col() })
        }
    }
}

impl Selection {
    pub fn start(at: Pos, side: Side, granularity: Granularity, row: Option<&[Span]>, cols: u16) -> Self {
        let first = unit(at, side, granularity, row, cols);
        Self { anchor: first, head: first, granularity, cols }
    }

    /// Dragging, or shift+click: the far end moves, by whole units.
    pub fn extend(&mut self, to: Pos, side: Side, row: Option<&[Span]>, cols: u16) {
        self.head = unit(to, side, self.granularity, row, cols);
    }

    /// A handle picked up on a touch screen: the other end stays exactly
    /// where it is, and this one moves by cells from now on, whatever unit
    /// the selection was made in — a long press takes a word, but a handle
    /// is for placing an end precisely. `end` is the later end in reading
    /// order. Dragged past the other end, the handle becomes the earlier
    /// end, as a text field's does.
    pub fn hold(&mut self, end: bool) {
        if self.is_empty() {
            return;
        }
        let (start, last) = self.range();
        let before = start;
        let after = Pos { row: last.row, col: last.col + 1 };
        let (anchor, head) = if end { (before, after) } else { (after, before) };
        self.anchor = (anchor, anchor);
        self.head = (head, head);
        self.granularity = Granularity::Cell;
    }

    /// The first and last selected cell, inclusive, in reading order. Only
    /// meaningful when the selection is not empty.
    pub fn range(&self) -> (Pos, Pos) {
        let (start, end) = (self.anchor.0.min(self.head.0), self.anchor.1.max(self.head.1));
        match self.edges() {
            Some((from, to)) if from < to => (self.cell(from), self.cell(to - 1)),
            _ => (start, end),
        }
    }

    /// A selection by cells as edges counted through the rows, so that the
    /// edge after a row's last cell is the edge before the next row's first.
    fn edges(&self) -> Option<(u64, u64)> {
        let cols = u64::from(self.cols.max(1));
        let edge = |at: Pos| at.row * cols + u64::from(at.col);
        (self.granularity == Granularity::Cell)
            .then(|| (edge(self.anchor.0.min(self.head.0)), edge(self.anchor.0.max(self.head.0))))
    }

    fn cell(&self, edge: u64) -> Pos {
        let cols = u64::from(self.cols.max(1));
        Pos { row: edge / cols, col: (edge % cols) as u16 }
    }

    /// A bare click selects nothing, and neither does a drag between two
    /// edges with no cell between them: the end of one row and the start of
    /// the next.
    pub fn is_empty(&self) -> bool {
        self.edges().is_some_and(|(from, to)| from == to)
    }

    /// The columns selected on one row, inclusive, if any.
    pub fn columns_on(&self, row: u64, cols: u16) -> Option<(u16, u16)> {
        if self.is_empty() {
            return None;
        }
        let (start, end) = self.range();
        if row < start.row || row > end.row {
            return None;
        }
        let from = if row == start.row { start.col } else { 0 };
        let to = if row == end.row { end.col } else { cols.saturating_sub(1) };
        Some((from, to))
    }

    /// First and last absolute row, inclusive.
    pub fn rows(&self) -> (u64, u64) {
        let (start, end) = self.range();
        (start.row, end.row)
    }
}

/// The selected text taken from the visible rows alone. The fallback for a
/// daemon without `session.selection`: soft-wrapped lines come out with a line
/// break at the wrap, which the daemon's own reading avoids (T6).
pub fn text_from_screen(selection: &Selection, rows: &[Line], offset: u64, cols: u16) -> String {
    let mut lines = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        if let Some((from, to)) = selection.columns_on(offset + index as u64, cols) {
            lines.push(RowText::new(row).slice(from, to).trim_end().to_string());
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::testing::line;

    #[test]
    fn a_double_click_takes_a_path_whole_and_stops_at_a_space() {
        let row = line("cat ./src/main_file.rs | less");
        let selection = Selection::start(Pos { row: 5, col: 9 }, Side::Left, Granularity::Word, Some(&row), 80);
        assert_eq!(selection.columns_on(5, 80), Some((4, 21)));
        assert_eq!(text_from_screen(&selection, &[row], 5, 80), "./src/main_file.rs");
    }

    #[test]
    fn a_triple_click_takes_the_row_and_trailing_blanks_are_not_copied() {
        let row = line("hello world      ");
        let selection = Selection::start(Pos { row: 0, col: 3 }, Side::Left, Granularity::Line, Some(&row), 40);
        assert_eq!(text_from_screen(&selection, &[row], 0, 40), "hello world");
    }

    #[test]
    fn a_drag_upwards_selects_in_reading_order() {
        let rows = vec![line("first line"), line("second line")];
        let mut selection =
            Selection::start(Pos { row: 11, col: 5 }, Side::Right, Granularity::Cell, Some(&rows[1]), 20);
        assert!(selection.is_empty(), "a bare click selects nothing");
        selection.extend(Pos { row: 10, col: 6 }, Side::Left, Some(&rows[0]), 20);
        assert_eq!(text_from_screen(&selection, &rows, 10, 20), "line\nsecond");
    }

    #[test]
    fn extending_a_word_selection_moves_by_words() {
        let row = line("alpha beta gamma");
        let mut selection = Selection::start(Pos { row: 0, col: 1 }, Side::Left, Granularity::Word, Some(&row), 80);
        selection.extend(Pos { row: 0, col: 12 }, Side::Right, Some(&row), 80);
        assert_eq!(text_from_screen(&selection, &[row], 0, 80), "alpha beta gamma");
    }

    /// A long press takes a word; then a handle moves one end by cells and
    /// leaves the other where the word put it, and past the other end it
    /// becomes the earlier one.
    #[test]
    fn a_held_handle_moves_its_end_by_cells() {
        let rows = vec![line("alpha beta gamma"), line("delta epsilon")];
        let mut selection = Selection::start(Pos { row: 0, col: 7 }, Side::Left, Granularity::Word, Some(&rows[0]), 20);
        assert_eq!(text_from_screen(&selection, &rows, 0, 20), "beta");

        selection.hold(true);
        selection.extend(Pos { row: 1, col: 2 }, Side::Left, Some(&rows[1]), 20);
        assert_eq!(text_from_screen(&selection, &rows, 0, 20), "beta gamma\nde");

        selection.hold(false);
        selection.extend(Pos { row: 0, col: 8 }, Side::Right, Some(&rows[0]), 20);
        assert_eq!(text_from_screen(&selection, &rows, 0, 20), "a gamma\nde");

        // The start dragged past the end: the end stays, the dragged edge
        // is the later one now.
        selection.hold(false);
        selection.extend(Pos { row: 1, col: 7 }, Side::Left, Some(&rows[1]), 20);
        assert_eq!(text_from_screen(&selection, &rows, 0, 20), "lta e");
    }

    #[test]
    fn a_word_after_an_emoji_sequence_is_where_the_engine_put_it() {
        use molf_proto::Cells;
        let row: Line = std::sync::Arc::from(vec![
            Span {
                text: "👨\u{200d}👩\u{200d}👧".into(), cells: Cells::Cluster { wide: true }, ..Span::default()
            },
            Span::plain(" word"),
        ]);
        let selection = Selection::start(Pos { row: 0, col: 4 }, Side::Left, Granularity::Word, Some(&row), 80);
        assert_eq!(selection.columns_on(0, 80), Some((3, 6)));
        assert_eq!(text_from_screen(&selection, &[row], 0, 80), "word");
    }

    /// Measured on the running window: a drag from the right edge of one
    /// cell to the left edge of another took both cells whole.
    #[test]
    fn a_drag_ends_at_the_edge_nearest_the_pointer() {
        let row = line("0123456789");
        let pos = |col| Pos { row: 0, col };
        // Right half of `2` to left half of `6`: the cells between the two
        // edges, `3` to `5`.
        let mut selection = Selection::start(pos(2), Side::Right, Granularity::Cell, Some(&row), 20);
        selection.extend(pos(6), Side::Left, Some(&row), 20);
        assert_eq!(text_from_screen(&selection, std::slice::from_ref(&row), 0, 20), "345");
        // Back to the left: the same edges, in reading order.
        let mut selection = Selection::start(pos(6), Side::Left, Granularity::Cell, Some(&row), 20);
        selection.extend(pos(2), Side::Right, Some(&row), 20);
        assert_eq!(selection.columns_on(0, 20), Some((3, 5)));
        // Within one cell, whichever half: nothing, until the pointer passes
        // the middle of the next.
        let mut selection = Selection::start(pos(2), Side::Left, Granularity::Cell, Some(&row), 20);
        selection.extend(pos(2), Side::Left, Some(&row), 20);
        assert!(selection.is_empty());
        selection.extend(pos(2), Side::Right, Some(&row), 20);
        assert_eq!(selection.columns_on(0, 20), Some((2, 2)));
        // From past the end of a row to before the start of the next.
        let mut selection = Selection::start(Pos { row: 0, col: 19 }, Side::Right, Granularity::Cell, None, 20);
        selection.extend(Pos { row: 1, col: 0 }, Side::Left, None, 20);
        assert!(selection.is_empty());
    }

    #[test]
    fn a_drag_to_the_start_of_a_row_ends_on_the_row_above() {
        let rows = vec![line("first line"), line("second line")];
        let mut selection = Selection::start(Pos { row: 0, col: 6 }, Side::Left, Granularity::Cell, Some(&rows[0]), 10);
        selection.extend(Pos { row: 1, col: 0 }, Side::Left, Some(&rows[1]), 10);
        assert_eq!(selection.columns_on(0, 10), Some((6, 9)));
        assert_eq!(selection.columns_on(1, 10), None);
        assert_eq!(text_from_screen(&selection, &rows, 0, 10), "line");
    }
}
