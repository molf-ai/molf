//! A screen as plain text: what a script reads off a session to tell an
//! agent's empty input box from a draft, a question or a dialog.

use molf_client::ScreenReplica;
use molf_proto::Line;

/// The text of a session's screen, the history above it first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenText {
    /// One string per row, spaces at the end taken off; blank rows below
    /// both the last text and the cursor left out.
    pub lines: Vec<String>,
    /// The cursor, as an index into `lines` and a column; `None` while the
    /// program hides it, or when it stands above the rows kept.
    pub cursor: Option<(usize, u16)>,
    /// The viewport is scrolled back into history — by a window, since
    /// `ctl` attaches as an observer — so its last row is not the newest.
    pub scrolled_back: bool,
}

fn text(line: &Line) -> String {
    let mut out: String = line.iter().map(|span| span.text.as_str()).collect();
    out.truncate(out.trim_end().len());
    out
}

/// The rows of history the replica holds right above the viewport, then the
/// viewport; the last `want` of them when `want` says.
pub fn read(replica: &ScreenReplica, want: Option<usize>) -> ScreenText {
    let screen = &replica.screen;
    let offset = screen.scrollback.offset;
    // Only rows that join the viewport without a gap: a hole would put text
    // next to text that was never next to it.
    let mut above: Vec<&Line> = Vec::new();
    let mut row = offset;
    while let Some(line) = row.checked_sub(1).and_then(|r| replica.around.get(&r)) {
        above.push(line);
        row -= 1;
    }
    above.reverse();
    let mut lines: Vec<String> = above.iter().map(|line| text(line)).chain(screen.rows.iter().map(text)).collect();
    let mut cursor = screen.cursor.at().map(|at| (above.len() + at.row as usize, at.col));
    let keep = lines.iter().rposition(|line| !line.is_empty()).map_or(0, |last| last + 1);
    let keep = keep.max(cursor.map_or(0, |(row, _)| row + 1)).min(lines.len());
    lines.truncate(keep);
    if let Some(want) = want
        && lines.len() > want
    {
        let cut = lines.len() - want;
        lines.drain(..cut);
        cursor = cursor.and_then(|(row, col)| row.checked_sub(cut).map(|row| (row, col)));
    }
    ScreenText { lines, cursor, scrolled_back: !screen.scrollback.at_bottom() }
}

/// Whether anything at all is on the screen: a shell that has drawn its
/// prompt.
pub fn drawn(replica: &ScreenReplica) -> bool {
    replica.screen.rows.iter().any(|line| line.iter().any(|span| !span.text.trim().is_empty()))
}

#[cfg(test)]
mod tests {
    use molf_client::screen::testing::{line, screen};
    use molf_proto::{Cell, Cursor, Scrollbar};

    use super::*;

    fn replica(rows: &[&str], cursor: Option<(u16, u16)>) -> ScreenReplica {
        let mut picture = screen(rows);
        picture.cursor = match cursor {
            Some((col, row)) => Cursor::Shown { at: Cell { col, row }, shape: None, blink: false },
            None => Cursor::Hidden,
        };
        ScreenReplica { screen: picture, ..ScreenReplica::default() }
    }

    #[test]
    fn rows_lose_trailing_spaces_and_the_blank_below() {
        let read = read(&replica(&["$ ls  ", "a b   ", "", "", ""], Some((2, 2))), None);
        assert_eq!(read.lines, ["$ ls", "a b", ""]);
        assert_eq!(read.cursor, Some((2, 2)), "the row the cursor is on stays though blank");
        let read = super::read(&replica(&["x", "", ""], None), None);
        assert_eq!(read.lines, ["x"]);
        assert_eq!(read.cursor, None);
    }

    #[test]
    fn history_above_comes_first_and_only_without_a_gap() {
        let mut copy = replica(&["one", "two"], Some((0, 1)));
        copy.screen.scrollback = Scrollbar { total: 12, offset: 10, len: 2 };
        copy.around.insert(9, line("nine"));
        copy.around.insert(8, line("eight"));
        copy.around.insert(5, line("five, not adjacent"));
        let read = read(&copy, None);
        assert_eq!(read.lines, ["eight", "nine", "one", "two"]);
        assert_eq!(read.cursor, Some((3, 0)));
        assert!(!read.scrolled_back);
    }

    #[test]
    fn the_last_lines_are_kept_with_the_cursor_moved_along() {
        let copy = replica(&["a", "b", "c", "d"], Some((1, 3)));
        let read = read(&copy, Some(2));
        assert_eq!(read.lines, ["c", "d"]);
        assert_eq!(read.cursor, Some((1, 1)));
        let read = super::read(&replica(&["a", "b", "c", "d"], Some((0, 0))), Some(2));
        assert_eq!(read.cursor, None, "above what is kept");
    }

    #[test]
    fn a_blank_screen_is_not_drawn() {
        assert!(!drawn(&replica(&["", "   "], None)));
        assert!(drawn(&replica(&["", "$"], None)));
    }
}
