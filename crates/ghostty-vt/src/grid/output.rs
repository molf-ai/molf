//! A session's recent output as text, for bringing it back after a reboot
//! (D334, D335; spec/daemon.md DM12a).
//!
//! Two halves, split by the terminal's lock. [`Term::capture_output`] runs
//! under it and only reads. On the primary screen that is the last lines as
//! VT, already final. While a full-screen program holds the alternate
//! screen it is more: the program's frame and a snapshot of the whole
//! engine — the primary history is not on view, and the engine formats
//! only the screen on view (write-cost.md: 6.4 ms for the snapshot of a
//! busy session). No cache instead: `:!cmd` in vim writes to the primary
//! screen and returns within one chunk of output, which no "screen
//! changed" flag sees (D335). [`Capture::finish`] runs anywhere else: it
//! owns nothing of the terminal, so the expensive part — decoding the
//! snapshot, leaving the alternate screen in a copy, formatting its
//! primary history, 17 ms — never makes the session's output wait.
//!
//! A child of `grid` rather than a module of its own: the selection, the grid
//! references and the formatter call are `grid`'s, and a second copy of
//! those C mirrors would be a second place for the ABI to drift.

use std::os::raw::c_int;

use super::{Selection, SelectionFormatOptions, ghostty_terminal_selection_format_alloc};
use crate::{Pos, SUCCESS, SnapshotError, Term, ghostty_free};

// GhosttyFormatterFormat
const FORMAT_VT: c_int = 1;

/// Resets every mode of the alternate screen family, so it brings back the
/// primary screen whichever of `?47`, `?1047` or `?1049` the program used.
const LEAVE_ALTERNATE: &[u8] = b"\x1b[?1049l";

/// After the frame: a program that left a background on stopped mid-row,
/// and whatever comes under the frame must not inherit it.
const STYLE_RESET: &[u8] = b"\x1b[0m";

/// The history limit of the copy a snapshot is decoded into. Generous on
/// purpose: a limit below what the snapshot holds could prune the oldest
/// rows and shift every absolute row number, the marks' with them. Only a
/// ceiling — the copy holds what the snapshot has, not this.
const COPY_SCROLLBACK: usize = 1 << 20;

/// What came out from under the lock. Owns plain bytes only — no pointer
/// into the terminal — so the lock can be dropped, and the terminal with
/// it, before [`finish`](Self::finish).
#[derive(Debug, Clone)]
pub enum Capture {
    /// The primary screen was active: the text is already final.
    Primary(SavedOutput),
    /// A full-screen program was on: its frame, and the whole terminal to
    /// find the primary history in — the one capture that takes a snapshot
    /// under the lock. Snapshotted every time rather than cached: `:!cmd`
    /// in vim writes to the primary screen and returns within one chunk of
    /// output, which no "screen changed" counter sees.
    Alternate { frame: Vec<u8>, snapshot: Vec<u8>, lines: u64, marks: Vec<u64> },
}

/// A session's recent output, ready to be written down.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SavedOutput {
    /// The last lines of the primary screen as VT: styles kept, no modes,
    /// soft wraps joined so that a terminal of another width wraps the lines
    /// again its own way.
    pub history: Vec<u8>,
    /// A full-screen program's last frame as VT, row by row, blank rows at
    /// the bottom left out, a style reset after it.
    pub frame: Option<Vec<u8>>,
    /// For each row asked about, the line of `history` it falls on, counted
    /// from zero; `None` for a row above what was kept or past the end.
    pub marks: Vec<Option<u32>>,
}

impl Term {
    /// The part of saving output that needs the terminal: the last `lines`
    /// lines, or the frame and a snapshot. Takes `&self` — nothing here
    /// writes to the terminal or makes it compress again.
    ///
    /// `marks` are absolute rows of the primary screen (the rows the
    /// `Restored` captions sit on, `TrackedRow::row`), whichever screen is
    /// on view; their lines in the history come back in the same order.
    pub fn capture_output(&self, lines: u64, marks: &[u64]) -> Result<Capture, SnapshotError> {
        if self.primary_on_view() {
            return Ok(Capture::Primary(self.primary_tail(lines, marks)));
        }
        let (_, rows) = self.size();
        let total = self.scrollbar().total;
        let mut frame = self.format_vt(total.saturating_sub(u64::from(rows)), total, false);
        frame.extend_from_slice(STYLE_RESET);
        Ok(Capture::Alternate { frame, snapshot: self.snapshot()?, lines, marks: marks.to_vec() })
    }

    /// The tail of the active screen, which the caller knows is the primary.
    fn primary_tail(&self, lines: u64, marks: &[u64]) -> SavedOutput {
        let total = self.scrollbar().total;
        let first = total.saturating_sub(lines);
        SavedOutput {
            history: self.format_vt(first, total, true),
            frame: None,
            marks: self.lines_of(first, total, marks),
        }
    }

    /// Rows `first..end` as VT. The formatter always leaves out blank lines
    /// at the bottom and the blanks that end a line; `unwrap` joins rows
    /// over soft wraps into the lines they are.
    fn format_vt(&self, first: u64, end: u64, unwrap: bool) -> Vec<u8> {
        if first >= end {
            return Vec::new();
        }
        let (cols, _) = self.size();
        let (Some(start), Some(last)) = (
            self.grid_ref(Pos { row: first, col: 0 }),
            self.grid_ref(Pos { row: end - 1, col: cols.saturating_sub(1) }),
        ) else {
            return Vec::new();
        };
        let selection = Selection { size: std::mem::size_of::<Selection>(), start, end: last, rectangle: false };
        let options = SelectionFormatOptions {
            size: std::mem::size_of::<SelectionFormatOptions>(),
            emit: FORMAT_VT,
            unwrap,
            trim: true,
            selection: &selection,
        };
        let (mut ptr, mut len) = (std::ptr::null_mut::<u8>(), 0usize);
        let rc =
            unsafe { ghostty_terminal_selection_format_alloc(self.raw, std::ptr::null(), options, &mut ptr, &mut len) };
        if rc != SUCCESS {
            return Vec::new();
        }
        let out = unsafe { crate::bytes(ptr, len) }.to_vec();
        if !ptr.is_null() {
            unsafe { ghostty_free(std::ptr::null(), ptr, len) };
        }
        out
    }

    /// The line each row falls on when rows from `first` are joined over
    /// soft wraps, as the formatter joins them with `unwrap`. One pass down
    /// to the furthest row asked about, and none when no row is in range.
    fn lines_of(&self, first: u64, end: u64, rows: &[u64]) -> Vec<Option<u32>> {
        let in_range = |row: u64| row >= first && row < end;
        let Some(furthest) = rows.iter().copied().filter(|row| in_range(*row)).max() else {
            return vec![None; rows.len()];
        };
        let mut line_of = Vec::with_capacity((furthest - first + 1) as usize);
        let mut line = 0u32;
        for row in first..=furthest {
            line_of.push(line);
            if !self.row_wraps(row).unwrap_or(false) {
                line += 1;
            }
        }
        rows.iter().map(|row| in_range(*row).then(|| line_of[(row - first) as usize])).collect()
    }
}

impl Capture {
    /// The text to write down. For the alternate screen this decodes the
    /// snapshot into a copy, leaves the alternate screen there and reads the
    /// primary history from it — milliseconds, which is why it is done here
    /// and not under the lock (write-cost.md: 17 ms against 6.4 for the
    /// snapshot alone).
    pub fn finish(self) -> Result<SavedOutput, SnapshotError> {
        match self {
            Capture::Primary(saved) => Ok(saved),
            Capture::Alternate { frame, snapshot, lines, marks } => {
                let mut copy = Term::restore(&snapshot, COPY_SCROLLBACK)?;
                drop(snapshot);
                copy.feed(LEAVE_ALTERNATE);
                let mut saved = copy.primary_tail(lines, &marks);
                saved.frame = Some(frame);
                Ok(saved)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::Compression;

    const COLS: u16 = 120;
    const ROWS: u16 = 30;
    const KEEP: u64 = 2_000;

    /// Coloured lines of uneven width, Cyrillic and wide characters among
    /// them, some longer than the screen is wide.
    fn workload(lines: usize) -> Vec<u8> {
        let words = ["compiling", "проверка", "molf-session", "warning:", "src/lib.rs:42", "完成", "ok"];
        let mut out = Vec::new();
        for i in 0..lines {
            out.extend_from_slice(format!("\x1b[1;{}m{i:>6}\x1b[0m ", 31 + i % 7).as_bytes());
            let width = 20 + (i * 37) % 200;
            let (mut used, mut w) = (7, i);
            while used < width {
                let word = words[w % words.len()];
                w = w.wrapping_mul(31).wrapping_add(7);
                if w % 5 == 0 {
                    out.extend_from_slice(
                        format!("\x1b[38;2;{};{};{}m{word}\x1b[0m ", w % 255, w / 3 % 255, w / 7 % 255).as_bytes(),
                    );
                } else {
                    out.extend_from_slice(word.as_bytes());
                    out.push(b' ');
                }
                used += word.chars().count() + 1;
            }
            // No space before the line ends: the formatter trims it, and a
            // written blank and an empty cell are different cells.
            out.pop();
            out.extend_from_slice(b"\r\n");
        }
        out
    }

    /// A full-screen program painting `painted` rows, each to the edge with
    /// a background, as opencode does; the rows under them stay blank.
    fn program(painted: u16) -> Vec<u8> {
        let mut out = b"\x1b[?1049h\x1b[H\x1b[2J".to_vec();
        for r in 0..painted {
            out.extend_from_slice(format!("\x1b[{};1H\x1b[48;2;20;20;30m\x1b[38;5;{}m", r + 1, 100 + r).as_bytes());
            let text = format!("frame row {r:>2} правка");
            out.extend_from_slice(text.as_bytes());
            out.extend_from_slice(" ".repeat(COLS as usize - text.chars().count()).as_bytes());
            out.extend_from_slice(b"\x1b[0m");
        }
        out
    }

    fn filled(lines: usize) -> Term {
        let mut term = Term::new(COLS, ROWS, 10_000);
        term.feed(&workload(lines));
        term
    }

    fn compress(term: &mut Term) {
        while term.compress_step() == Compression::Pending {}
    }

    fn captured(term: &Term) -> SavedOutput {
        term.capture_output(KEEP, &[]).unwrap().finish().unwrap()
    }

    /// The text a terminal of `cols` columns shows after being fed `bytes`,
    /// line by line as printed (soft wraps joined), blanks at the end gone.
    fn lines_in(bytes: &[u8], cols: u16) -> Vec<String> {
        let mut term = Term::new(cols, ROWS, 100_000);
        term.feed(bytes);
        let total = term.scrollbar().total;
        let text = term.read_text(Pos { row: 0, col: 0 }, Pos { row: total - 1, col: cols - 1 }).unwrap();
        let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
        while lines.last().is_some_and(|line| line.trim().is_empty()) {
            lines.pop();
        }
        lines
    }

    fn last_rows(term: &Term, count: usize) -> Vec<Vec<crate::Span>> {
        let total = term.scrollbar().total;
        let (cols, _) = term.size();
        let mut last = total - 1;
        while last > 0
            && term.read_text(Pos { row: last, col: 0 }, Pos { row: last, col: cols - 1 }).unwrap().trim().is_empty()
        {
            last -= 1;
        }
        term.rows_at(last + 1 - count as u64, count)
    }

    #[test]
    fn the_history_comes_back_with_its_styles() {
        let term = filled(3_000);
        let saved = captured(&term);
        assert!(saved.frame.is_none());

        let mut back = Term::new(COLS, ROWS, 10_000);
        back.feed(&saved.history);
        assert_eq!(last_rows(&back, 200), last_rows(&term, 200), "text, colours and attributes as they were");
    }

    #[test]
    fn a_long_line_wraps_again_at_another_width() {
        let mut term = Term::new(COLS, ROWS, 1_000);
        let long: String = (0..300).map(|i| char::from(b'a' + (i % 26) as u8)).collect();
        term.feed(format!("before\r\n{long}\r\nafter\r\n").as_bytes());
        let saved = captured(&term);
        assert_eq!(lines_in(&saved.history, 50), ["before", long.as_str(), "after"]);
        assert_eq!(lines_in(&saved.history, 200), ["before", long.as_str(), "after"]);
    }

    #[test]
    fn the_primary_history_under_a_full_screen_program_is_what_was_before_it() {
        let mut term = filled(3_000);
        let before = captured(&term);
        term.feed(&program(10));

        let saved = captured(&term);
        assert_eq!(saved.history, before.history);
        let frame = saved.frame.expect("a frame while the program is on");
        assert!(frame.ends_with(STYLE_RESET));
        let rows = lines_in(&frame, COLS);
        assert_eq!(rows.len(), 10, "blank rows under the frame are left out: {rows:?}");
        assert!(rows[9].starts_with("frame row  9"), "{rows:?}");
    }

    #[test]
    fn a_command_run_from_the_program_within_one_chunk_is_in_the_history() {
        let mut term = filled(500);
        term.feed(&program(ROWS));
        // vim's `:!make`: back to the primary screen, the command's output,
        // and the program again — all in one read from the pty.
        let mut chunk = b"\x1b[?1049l".to_vec();
        chunk.extend_from_slice(b"\r\nmake: nothing to be done\r\n");
        chunk.extend_from_slice(&program(ROWS));
        term.feed(&chunk);

        let saved = captured(&term);
        let lines = lines_in(&saved.history, COLS);
        assert!(lines.last().unwrap().contains("make: nothing to be done"), "{:?}", &lines[lines.len() - 3..]);
        assert!(saved.frame.is_some());
    }

    #[test]
    fn compressed_history_reads_the_same() {
        let plain = filled(12_000);
        let mut cold = filled(12_000);
        compress(&mut cold);
        assert_eq!(captured(&cold), captured(&plain));

        let mut plain = plain;
        plain.feed(&program(ROWS));
        cold.feed(&program(ROWS));
        compress(&mut cold);
        assert_eq!(captured(&cold), captured(&plain), "under a full-screen program too");
    }

    #[test]
    fn marks_fall_on_their_lines_and_drop_off_above_the_tail() {
        let mut term = Term::new(20, ROWS, 1_000);
        // Row 0: "zero"; rows 1–2: one line of 30 cells, wrapped; row 3:
        // "three" — which is line 2 once the wrap is joined.
        term.feed(b"zero\r\n");
        term.feed(&[b'x'; 30]);
        term.feed(b"\r\nthree\r\n");
        let saved = term.capture_output(KEEP, &[3, 0, 1, 2, 999]).unwrap().finish().unwrap();
        assert_eq!(saved.marks, [Some(2), Some(0), Some(1), Some(1), None]);

        // The screen is 30 rows; keeping 28 starts at row 2.
        let tail = term.capture_output(28, &[0, 3]).unwrap().finish().unwrap();
        assert_eq!(tail.marks, [None, Some(1)], "a mark above the kept lines goes with them");
    }

    #[test]
    fn marks_under_a_full_screen_program_count_in_the_primary_history() {
        let mut term = Term::new(COLS, ROWS, 1_000);
        term.feed(b"one\r\ntwo\r\nthree\r\n");
        term.feed(&program(5));
        let saved = term.capture_output(KEEP, &[1]).unwrap().finish().unwrap();
        assert_eq!(saved.marks, [Some(1)]);
    }

    /// The property D335 rests on: under the lock, only reading. What comes
    /// out owns no part of the terminal — the rest is done after the lock
    /// is released and the terminal itself is gone.
    #[test]
    fn finishing_needs_neither_the_lock_nor_the_terminal() {
        fn owned<T: Send + 'static>(_: &T) {}
        let mut term = filled(1_000);
        term.feed(&program(ROWS));
        let shared = Mutex::new(term);
        let capture = shared.lock().unwrap().capture_output(KEEP, &[]).unwrap();
        owned(&capture);
        drop(shared);
        let saved = capture.finish().unwrap();
        assert!(!saved.history.is_empty() && saved.frame.is_some());
    }
}
