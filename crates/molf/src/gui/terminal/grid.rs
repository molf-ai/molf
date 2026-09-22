//! A row of the screen copy as cells.
//!
//! The wire carries runs of text (PR9); the mouse, the selection and link
//! detection think in columns. This is the one place that maps between the
//! two, and it counts a wide character as the two columns it occupies.

use molf_proto::Span;
use unicode_width::UnicodeWidthChar;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub col: u16,
    pub width: u8,
    /// Index of the span the character came from.
    pub span: usize,
}

pub fn cells(row: &[Span]) -> Vec<Cell> {
    let mut out = Vec::new();
    let mut col = 0u16;
    for (index, span) in row.iter().enumerate() {
        for ch in span.text().chars() {
            let width = ch.width().unwrap_or(0) as u8;
            if width == 0 {
                // A combining mark rides on the cell before it.
                continue;
            }
            out.push(Cell { ch, col, width, span: index });
            col += width as u16;
        }
    }
    out
}

pub fn text(row: &[Span]) -> String {
    row.iter().map(Span::text).collect()
}

/// The text between two columns, inclusive, with a wide character taken whole
/// if either of its columns is inside.
pub fn slice(row: &[Span], from: u16, to: u16) -> String {
    cells(row)
        .into_iter()
        .filter(|cell| cell.col + cell.width as u16 > from && cell.col <= to)
        .map(|cell| cell.ch)
        .collect()
}

/// Columns the row's text occupies, trailing blanks not counted.
pub fn used_width(row: &[Span]) -> u16 {
    cells(row).iter().rev().find(|c| c.ch != ' ').map(|c| c.col + c.width as u16).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wide_character_takes_two_columns_and_is_never_cut_in_half() {
        let row = vec![Span::plain("a日b")];
        let cols: Vec<(char, u16)> = cells(&row).into_iter().map(|c| (c.ch, c.col)).collect();
        assert_eq!(cols, vec![('a', 0), ('日', 1), ('b', 3)]);
        assert_eq!(slice(&row, 2, 3), "日b", "the second half of a wide cell selects the whole character");
        assert_eq!(used_width(&[Span::plain("привет   ")]), 6);
    }
}
