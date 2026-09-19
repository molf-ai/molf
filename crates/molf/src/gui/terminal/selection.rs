//! Selection on the screen copy (T6). Entirely the window's: the daemon hears
//! about it only when the text is copied.
//!
//! Rows are absolute — viewport row plus the scrollbar's offset — so a
//! selection stays on its text while the view scrolls under it.

use molf_proto::Span;

use super::grid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub row: u64,
    pub col: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Granularity {
    Cell,
    /// Double click.
    Word,
    /// Triple click.
    Line,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    anchor: (Pos, Pos),
    head: (Pos, Pos),
    pub granularity: Granularity,
}

/// What a word is made of besides letters and digits (T6): enough to take a
/// path or an identifier in one double click.
fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | '/')
}

/// The unit under a position: the cell itself, the word around it, or the
/// whole row. `row` is the screen row the position is on, when it is visible.
fn unit(at: Pos, granularity: Granularity, row: Option<&[Span]>, cols: u16) -> (Pos, Pos) {
    match (granularity, row) {
        (Granularity::Cell, _) | (_, None) => (at, at),
        (Granularity::Line, Some(_)) => (Pos { row: at.row, col: 0 }, Pos { row: at.row, col: cols.saturating_sub(1) }),
        (Granularity::Word, Some(row)) => {
            let cells = grid::cells(row);
            let Some(index) = cells.iter().position(|c| c.col <= at.col && at.col < c.col + c.width as u16) else {
                return (at, at);
            };
            let kind = is_word(cells[index].ch);
            // A run of the same kind: a word, or the punctuation between two.
            let same = |c: &grid::Cell| is_word(c.ch) == kind && (kind || c.ch == cells[index].ch);
            let mut start = index;
            while start > 0 && same(&cells[start - 1]) {
                start -= 1;
            }
            let mut end = index;
            while end + 1 < cells.len() && same(&cells[end + 1]) {
                end += 1;
            }
            let last = &cells[end];
            (Pos { row: at.row, col: cells[start].col }, Pos { row: at.row, col: last.col + last.width as u16 - 1 })
        }
    }
}

impl Selection {
    pub fn start(at: Pos, granularity: Granularity, row: Option<&[Span]>, cols: u16) -> Self {
        let first = unit(at, granularity, row, cols);
        Self { anchor: first, head: first, granularity }
    }

    /// Dragging, or shift+click: the far end moves, by whole units.
    pub fn extend(&mut self, to: Pos, row: Option<&[Span]>, cols: u16) {
        self.head = unit(to, self.granularity, row, cols);
    }

    /// Both ends inclusive, in reading order.
    pub fn range(&self) -> (Pos, Pos) {
        (self.anchor.0.min(self.head.0), self.anchor.1.max(self.head.1))
    }

    /// A bare click selects nothing.
    pub fn is_empty(&self) -> bool {
        self.granularity == Granularity::Cell && self.anchor == self.head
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

    pub fn rows(&self) -> (u64, u64) {
        let (start, end) = self.range();
        (start.row, end.row)
    }
}

/// The selected text taken from the visible rows alone. The fallback for a
/// daemon without `session.selection`: soft-wrapped lines come out with a line
/// break at the wrap, which the daemon's own reading avoids (T6).
pub fn text_from_screen(selection: &Selection, rows: &[Vec<Span>], offset: u64, cols: u16) -> String {
    let mut lines = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        if let Some((from, to)) = selection.columns_on(offset + index as u64, cols) {
            lines.push(grid::slice(row, from, to).trim_end().to_string());
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(text: &str) -> Vec<Span> {
        vec![Span::plain(text)]
    }

    #[test]
    fn a_double_click_takes_a_path_whole_and_stops_at_a_space() {
        let line = row("cat ./src/main_file.rs | less");
        let selection = Selection::start(Pos { row: 5, col: 9 }, Granularity::Word, Some(&line), 80);
        assert_eq!(selection.columns_on(5, 80), Some((4, 21)));
        assert_eq!(text_from_screen(&selection, &[line], 5, 80), "./src/main_file.rs");
    }

    #[test]
    fn a_triple_click_takes_the_row_and_trailing_blanks_are_not_copied() {
        let line = row("hello world      ");
        let selection = Selection::start(Pos { row: 0, col: 3 }, Granularity::Line, Some(&line), 40);
        assert_eq!(text_from_screen(&selection, &[line], 0, 40), "hello world");
    }

    #[test]
    fn a_drag_upwards_selects_in_reading_order() {
        let rows = vec![row("first line"), row("second line")];
        let mut selection = Selection::start(Pos { row: 11, col: 5 }, Granularity::Cell, Some(&rows[1]), 20);
        assert!(selection.is_empty(), "a bare click selects nothing");
        selection.extend(Pos { row: 10, col: 6 }, Some(&rows[0]), 20);
        assert_eq!(text_from_screen(&selection, &rows, 10, 20), "line\nsecond");
    }

    #[test]
    fn extending_a_word_selection_moves_by_words() {
        let line = row("alpha beta gamma");
        let mut selection = Selection::start(Pos { row: 0, col: 1 }, Granularity::Word, Some(&line), 80);
        selection.extend(Pos { row: 0, col: 12 }, Some(&line), 80);
        assert_eq!(text_from_screen(&selection, &[line], 0, 80), "alpha beta gamma");
    }
}
