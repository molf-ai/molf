//! alacritty_terminal driven exactly the way its own reference tests drive it
//! (`alacritty_terminal/tests/ref.rs`): a `Term` plus `ansi::Processor`, no PTY.

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Grid};
use alacritty_terminal::term::cell::Cell;
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi;

#[derive(Copy, Clone)]
pub struct Silent;

impl EventListener for Silent {
    fn send_event(&self, _event: Event) {}
}

pub struct Engine {
    term: Term<Silent>,
    parser: ansi::Processor,
}

impl Engine {
    pub fn new(cols: u16, rows: u16, scrollback_lines: usize) -> Self {
        let size = TermSize::new(cols as usize, rows as usize);
        let config = Config { scrolling_history: scrollback_lines, ..Default::default() };
        Self { term: Term::new(config, &size, Silent), parser: ansi::Processor::new() }
    }

    pub fn feed(&mut self, data: &[u8]) {
        self.parser.advance(&mut self.term, data);
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.term.resize(TermSize::new(cols as usize, rows as usize));
    }

    pub fn scrollback_rows(&self) -> usize {
        self.term.grid().total_lines() - self.term.grid().screen_lines()
    }

    pub fn total_rows(&self) -> usize {
        self.term.grid().total_lines()
    }

    /// The only state alacritty_terminal can hand over: its grid, via serde.
    /// Modes, tabstops, charsets, the parser's unfinished input and the
    /// alternate screen are not part of it — see log.md.
    ///
    /// JSON is what the rest of molf already writes (D7); postcard is here so
    /// the comparison against ghostty's binary snapshot is not a comparison of
    /// encodings.
    pub fn snapshot(&self, binary: bool) -> Vec<u8> {
        if binary {
            postcard::to_allocvec(self.term.grid()).expect("grid serialization")
        } else {
            serde_json::to_vec(self.term.grid()).expect("grid serialization")
        }
    }

    /// Puts a decoded grid back into a fresh `Term`. Everything a `Term` holds
    /// besides the grid starts at its default — that is the finding, not a
    /// shortcut.
    pub fn restore(bytes: &[u8], binary: bool, cols: u16, rows: u16, scrollback_lines: usize) -> Self {
        let grid: Grid<Cell> = if binary {
            postcard::from_bytes(bytes).expect("grid deserialization")
        } else {
            serde_json::from_slice(bytes).expect("grid deserialization")
        };
        let mut engine = Self::new(cols, rows, scrollback_lines);
        *engine.term.grid_mut() = grid;
        engine
    }

    pub fn dump(&self) -> String {
        let grid = self.term.grid();
        let mut out = String::new();
        for line in 0..grid.screen_lines() {
            let row = &grid[alacritty_terminal::index::Line(line as i32)];
            for col in 0..grid.columns() {
                out.push(row[alacritty_terminal::index::Column(col)].c);
            }
            out.push('\n');
        }
        out
    }
}
