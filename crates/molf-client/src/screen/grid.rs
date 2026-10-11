//! A row as cells: where each cell's text lies in the row's text and which
//! columns it covers.
//!
//! The wire carries runs of text; the mouse, the selection, links and search
//! think in columns. This is the one place that maps between the two, and it
//! takes the columns from the spans ([`Cells`]) — the engine's answer — never
//! from measuring characters.

use std::ops::Range;

use molf_proto::{Cells, Span};

/// One cell of a row: its text is `text[at..]` up to the next cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cluster {
    /// Byte offset of the cell's text in [`RowText::text`].
    pub at: usize,
    pub col: u16,
    /// Columns: 1, or 2 for a wide cell.
    pub width: u16,
    /// Index of the span the cell came from.
    pub span: usize,
}

impl Cluster {
    /// The last column the cell covers.
    pub fn last_col(&self) -> u16 {
        self.col + self.width - 1
    }
}

/// A row's text and its cells, in reading order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RowText {
    pub text: String,
    pub cells: Vec<Cluster>,
}

impl RowText {
    pub fn new(row: &[Span]) -> Self {
        let mut out = RowText { text: String::new(), cells: Vec::new() };
        let mut col = 0u16;
        for (index, span) in row.iter().enumerate() {
            let base = out.text.len();
            out.text.push_str(&span.text);
            let width = span.cells.width();
            let mut push = |at: usize| {
                out.cells.push(Cluster { at: base + at, col, width, span: index });
                col += width;
            };
            match span.cells {
                Cells::Cluster { .. } => push(0),
                Cells::Narrow | Cells::Wide => span.text.char_indices().for_each(|(at, _)| push(at)),
            }
        }
        out
    }

    /// Columns the row covers.
    pub fn width(&self) -> u16 {
        self.cells.last().map_or(0, |c| c.col + c.width)
    }

    /// Byte range of a cell's text.
    pub fn range(&self, index: usize) -> Range<usize> {
        let end = self.cells.get(index + 1).map_or(self.text.len(), |next| next.at);
        self.cells[index].at..end
    }

    pub fn cell_text(&self, index: usize) -> &str {
        &self.text[self.range(index)]
    }

    /// The first character of a cell: what decides whether it is part of a
    /// word, or of an address.
    pub fn first_char(&self, index: usize) -> char {
        self.text[self.cells[index].at..].chars().next().unwrap_or(' ')
    }

    /// The cell covering a column, if the row reaches that far.
    pub fn index_at_col(&self, col: u16) -> Option<usize> {
        let index = self.cells.partition_point(|c| c.col + c.width <= col);
        self.cells.get(index).filter(|c| c.col <= col).map(|_| index)
    }

    /// The cell a byte of the text belongs to.
    pub fn index_at_byte(&self, byte: usize) -> usize {
        self.cells.partition_point(|c| c.at <= byte).saturating_sub(1)
    }

    /// The text between two columns, inclusive, with a wide cell taken whole
    /// if either of its columns is inside.
    pub fn slice(&self, from: u16, to: u16) -> &str {
        let first = self.cells.partition_point(|c| c.col + c.width <= from);
        let last = self.cells.partition_point(|c| c.col <= to);
        if first >= last {
            return "";
        }
        &self.text[self.cells[first].at..self.range(last - 1).end]
    }
}

/// The row's text, all of it.
pub fn text(row: &[Span]) -> String {
    row.iter().map(|span| span.text.as_str()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(text: &str, cells: Cells) -> Span {
        Span { text: text.into(), cells, ..Span::default() }
    }

    #[test]
    fn a_wide_character_takes_two_columns_and_is_never_cut_in_half() {
        let row = [span("a", Cells::Narrow), span("日", Cells::Wide), span("b", Cells::Narrow)];
        let text = RowText::new(&row);
        let cols: Vec<(&str, u16)> = (0..text.cells.len()).map(|i| (text.cell_text(i), text.cells[i].col)).collect();
        assert_eq!(cols, vec![("a", 0), ("日", 1), ("b", 3)]);
        assert_eq!(text.slice(2, 3), "日b", "the second half of a wide cell selects the whole character");
        assert_eq!(text.index_at_col(2), Some(1));
        assert_eq!(text.index_at_col(4), None);
    }

    /// The engine's widths, not the characters': a family emoji is five
    /// characters and seven code points wide by `unicode_width`, and one cell
    /// of two columns on screen.
    #[test]
    fn a_cluster_is_one_cell_however_many_characters_it_has() {
        let family = "👨\u{200d}👩\u{200d}👧";
        let heart = "❤\u{fe0f}";
        let row = [
            span(family, Cells::Cluster { wide: true }),
            span(heart, Cells::Cluster { wide: true }),
            span("e\u{301}", Cells::Cluster { wide: false }),
            span("x", Cells::Narrow),
        ];
        let text = RowText::new(&row);
        let cols: Vec<(&str, u16)> = (0..text.cells.len()).map(|i| (text.cell_text(i), text.cells[i].col)).collect();
        assert_eq!(cols, vec![(family, 0), (heart, 2), ("e\u{301}", 4), ("x", 5)]);
        assert_eq!(text.width(), 6);
        assert_eq!(text.slice(3, 4), format!("{heart}e\u{301}"));
    }
}
