//! Matches of a search on a copy of the screen (T7).
//!
//! The daemon searches the history and scrolls to a match; a client marks the
//! other matches on the rows it shows. Both must agree on what matches, or a
//! window would mark words the daemon never stops at and miss ones it does.

use super::grid::RowText;
use molf_proto::Line;

/// A match by absolute row (the row space of the scrollbar), so it stays on
/// its text while the viewport moves. `len` is in cells and may run past the
/// end of the row onto the next one, where a soft-wrapped line continues.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Match {
    pub row: u64,
    pub col: u16,
    pub len: u16,
}

/// How text is compared: every character by its full lowercase — `İ` becomes
/// two characters, `Σ` one — which is what the daemon's engine search does to
/// every cell (`ghostty-vt`, `grid::push_lowercase`; the two are held
/// together by a test in the daemon, which sees both).
pub fn fold(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).collect()
}

/// Every occurrence of `query` in the visible rows, `offset` being the
/// absolute row of the first. Overlapping occurrences all count, as they do
/// for the daemon's "next".
pub fn visible_matches(rows: &[Line], offset: u64, query: &str) -> Vec<Match> {
    let needle = fold(query);
    if needle.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let text = RowText::new(row);
        // The row folded cell by cell, with where each cell begins in it.
        let mut folded = String::with_capacity(text.text.len());
        let mut starts = Vec::with_capacity(text.cells.len());
        for cell in 0..text.cells.len() {
            starts.push(folded.len());
            folded.extend(text.cell_text(cell).chars().flat_map(char::to_lowercase));
        }
        let cell_at = |byte: usize| starts.partition_point(|&start| start <= byte).saturating_sub(1);
        let mut at = 0;
        while let Some(found) = folded[at..].find(&needle) {
            let start = at + found;
            let (first, last) = (&text.cells[cell_at(start)], &text.cells[cell_at(start + needle.len() - 1)]);
            out.push(Match { row: offset + index as u64, col: first.col, len: last.col + last.width - first.col });
            at = start + folded[start..].chars().next().map_or(1, char::len_utf8);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::testing::line;

    #[test]
    fn matches_are_found_without_regard_to_case_and_in_absolute_rows() {
        let rows = [line("Error: an error"), line("no match here"), line("ERRORS")];
        let found = visible_matches(&rows, 100, "error");
        assert_eq!(
            found,
            vec![
                Match { row: 100, col: 0, len: 5 },
                Match { row: 100, col: 10, len: 5 },
                Match { row: 102, col: 0, len: 5 },
            ]
        );
    }

    /// The window used to fold each character to the first character of its
    /// lowercase, and compare cell by cell: `İ` lowers to two characters, and
    /// a query typed with it never matched what the daemon found.
    #[test]
    fn a_character_that_lowers_to_two_is_folded_whole() {
        assert_eq!(fold("İx"), "i\u{307}x");
        let found = visible_matches(&[line("aİb")], 0, "İb");
        assert_eq!(found, vec![Match { row: 0, col: 1, len: 2 }]);
    }

    #[test]
    fn overlapping_occurrences_all_count() {
        assert_eq!(visible_matches(&[line("aaa")], 0, "aa").len(), 2);
    }
}
