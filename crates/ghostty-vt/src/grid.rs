//! Reading what the terminal holds beyond the viewport: a range of text, a
//! search, the hyperlinks of the viewport — and knowing when the row
//! numbers all of those speak in have stopped meaning what they meant.
//!
//! Rows here are absolute: counted from the oldest line of history, the same
//! space as [`Scrollbar`](crate::Scrollbar)'s `total` and `offset`, so a
//! window can turn "viewport row 3" into an address by adding the offset it
//! already has.

use std::ffi::c_void;
use std::os::raw::c_int;

use crate::{
    Cells, Colour, DATA_ACTIVE_SCREEN, DATA_COLOR_PALETTE_DEFAULT, Result_, Rgb, SUCCESS, Scroll, Span, Style,
    StyleColor, Term, Terminal, apply_style, ghostty_free, ghostty_terminal_get, push_cell,
};

mod output;
pub use output::{Capture, SavedOutput};
mod mark;
pub use mark::TrackedRow;

/// A cell by absolute row and column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub row: u64,
    pub col: u16,
}

impl From<(u64, u16)> for Pos {
    fn from((row, col): (u64, u16)) -> Self {
        Self { row, col }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Towards older output.
    Backward,
    Forward,
}

/// Where a search starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchAnchor {
    /// A first search: from the edge of the viewport the direction leaves
    /// behind, so what is on screen is found before anything else.
    Viewport,
    /// The query changed under a standing match: the match may stay where it
    /// is if it still fits, which is what typing one more letter expects.
    At(Pos),
    /// Next or previous: strictly past the standing match.
    Past(Pos),
}

/// A match, already scrolled into view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchMatch {
    /// Where it is in history, for continuing from it.
    pub pos: Pos,
    /// Where it is in the viewport now.
    pub row: u16,
    pub col: u16,
    /// Cells in reading order. A match that runs over a soft wrap continues
    /// at column zero of the next row, so `len` may exceed what is left of
    /// the first one.
    pub len: u16,
}

type TrackedGridRef = *mut c_void;

/// A stretch of one viewport row under one OSC 8 hyperlink.
pub(crate) struct LinkRun {
    pub(crate) row: u16,
    pub(crate) first: u16,
    pub(crate) last: u16,
    pub(crate) uri: String,
}

// GhosttyPointTag
const POINT_ACTIVE: c_int = 0;
const POINT_VIEWPORT: c_int = 1;
const POINT_SCREEN: c_int = 2;

// GhosttyFormatterFormat
const FORMAT_PLAIN: c_int = 0;

// GhosttyRowData
const ROW_DATA_WRAP: c_int = 1;
const ROW_DATA_HYPERLINK: c_int = 5;
const ROW_DATA_SEMANTIC_PROMPT: c_int = 6;

// GhosttyRowSemanticPrompt
const ROW_SEMANTIC_PROMPT: c_int = 1;

// GhosttyTerminalData: the cursor's row within the active area.
const DATA_CURSOR_Y: c_int = 4;

// GhosttyCellData
const CELL_DATA_CODEPOINT: c_int = 1;
const CELL_DATA_CONTENT_TAG: c_int = 2;
const CELL_DATA_WIDE: c_int = 3;
const CELL_DATA_HAS_STYLING: c_int = 5;
const CELL_DATA_HAS_HYPERLINK: c_int = 7;
const CELL_DATA_COLOR_PALETTE: c_int = 10;
const CELL_DATA_COLOR_RGB: c_int = 11;

// GhosttyCellContentTag
const CELL_CONTENT_CODEPOINT_GRAPHEME: c_int = 1;
const CELL_CONTENT_BG_COLOR_PALETTE: c_int = 2;
const CELL_CONTENT_BG_COLOR_RGB: c_int = 3;

// GhosttyStyleColorTag, a byte in the struct.
const STYLE_COLOR_PALETTE: u8 = 1;
const STYLE_COLOR_RGB: u8 = 2;

// GhosttyTerminalData: each colour as it stands, a program's override
// included, and the default under it.
const DATA_COLOR_FOREGROUND: c_int = 18;
const DATA_COLOR_BACKGROUND: c_int = 19;
const DATA_COLOR_PALETTE: c_int = 21;
const DATA_COLOR_FOREGROUND_DEFAULT: c_int = 22;
const DATA_COLOR_BACKGROUND_DEFAULT: c_int = 23;

// GhosttyCellWide
const CELL_WIDE_WIDE: c_int = 1;
const CELL_WIDE_SPACER_TAIL: c_int = 2;
const CELL_WIDE_SPACER_HEAD: c_int = 3;

/// `GhosttyPointCoordinate`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct PointCoordinate {
    x: u16,
    y: u32,
}

/// `GhosttyPointValue`: padded to sixteen bytes like the scroll union, and
/// dangerous in the same way if built narrower.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) union PointValue {
    coordinate: PointCoordinate,
    _padding: [u64; 2],
}

/// `GhosttyPoint`.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Point {
    tag: c_int,
    value: PointValue,
}

impl Point {
    fn new(tag: c_int, x: u16, y: u32) -> Self {
        let mut value = PointValue { _padding: [0, 0] };
        value.coordinate = PointCoordinate { x, y };
        Self { tag, value }
    }
}

/// `GhosttyGridRef`: a page and a cell inside it, valid until the terminal
/// is next written to. The fields are public in the header, and moving `x`
/// along a row is how a row is walked without resolving every cell from the
/// top of history again.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct GridRef {
    node: *mut c_void,
    x: u16,
    y: u16,
}

impl GridRef {
    fn empty() -> Self {
        Self { node: std::ptr::null_mut(), x: 0, y: 0 }
    }
}

/// `GhosttySelection`.
#[repr(C)]
pub(crate) struct Selection {
    start: GridRef,
    end: GridRef,
    rectangle: bool,
}

type Formatter = *mut c_void;

// GhosttyFormatterOption. Trimming is on unless told otherwise.
const FORMATTER_OPT_EMIT: c_int = 1;
const FORMATTER_OPT_UNWRAP: c_int = 2;
const FORMATTER_OPT_SELECTION: c_int = 4;
const FORMATTER_OPT_EXTRAS: c_int = 5;

/// `GHOSTTY_FORMATTER_EXTRAS_NONE`: the text and its styles, and nothing of
/// the terminal around them.
const FORMATTER_EXTRAS_NONE: u32 = 0;

unsafe extern "C" {
    fn ghostty_terminal_grid_ref(terminal: Terminal, point: Point, out_ref: *mut GridRef) -> Result_;
    fn ghostty_terminal_grid_ref_track(terminal: Terminal, point: Point, out_ref: *mut TrackedGridRef) -> Result_;
    fn ghostty_tracked_grid_ref_free(tracked: TrackedGridRef);
    fn ghostty_tracked_grid_ref_point(tracked: TrackedGridRef, tag: c_int, out: *mut PointCoordinate) -> Result_;
    fn ghostty_tracked_grid_ref_set(tracked: TrackedGridRef, terminal: Terminal, point: Point) -> Result_;

    fn ghostty_grid_ref_cell(grid_ref: *const GridRef, out_cell: *mut u64) -> Result_;
    fn ghostty_grid_ref_row(grid_ref: *const GridRef, out_row: *mut u64) -> Result_;
    fn ghostty_grid_ref_graphemes(
        grid_ref: *const GridRef,
        buf: *mut u32,
        buf_len: usize,
        out_len: *mut usize,
    ) -> Result_;
    fn ghostty_grid_ref_hyperlink_uri(
        grid_ref: *const GridRef,
        buf: *mut u8,
        buf_len: usize,
        out_len: *mut usize,
    ) -> Result_;
    fn ghostty_grid_ref_style(grid_ref: *const GridRef, out_style: *mut Style) -> Result_;
    fn ghostty_cell_get(cell: u64, data: c_int, out: *mut c_void) -> Result_;
    fn ghostty_cell_get_multi(
        cell: u64,
        count: usize,
        keys: *const c_int,
        values: *mut *mut c_void,
        out_written: *mut usize,
    ) -> Result_;
    fn ghostty_row_get(row: u64, data: c_int, out: *mut c_void) -> Result_;

    fn ghostty_formatter_terminal_new(
        allocator: *const c_void,
        formatter: *mut Formatter,
        terminal: Terminal,
    ) -> Result_;
    fn ghostty_formatter_free(formatter: Formatter);
    fn ghostty_formatter_set(formatter: Formatter, option: c_int, value: *const c_void) -> Result_;
    fn ghostty_formatter_format_alloc(
        formatter: Formatter,
        allocator: *const c_void,
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
    ) -> Result_;
}

/// Notices when absolute row numbers shift under whoever holds one.
///
/// The engine has no such signal, so one is built from a tracked reference:
/// a pin the engine moves along with its cell through scrolling, pruning and
/// reflow. After every write the pin is put on the first row of the active
/// area and its absolute row is noted. While history only grows at the bottom
/// that row keeps its number however far it scrolls up. If rows above it go —
/// the oldest page evicted, the scrollback erased — its number drops; if its
/// own page goes, it reports no value. Either way the numbers held outside
/// are stale. Only a drop counts: nothing but a reflow can push a row's
/// number up, and a reflow is announced by `invalidate`.
///
/// What this cannot see is *how far* rows moved, only that they did, and only
/// once per `feed`: eviction in the middle of a 64 KB read is reported after
/// it. The engine evicts by page, not by line, so a revision is a coarse
/// event — a few hundred lines at a time — not one per line scrolled off.
pub(crate) struct HistoryWatch {
    pin: TrackedGridRef,
    row: u32,
    screen: c_int,
    revision: u64,
}

impl HistoryWatch {
    pub(crate) fn new(raw: Terminal) -> Self {
        let mut pin: TrackedGridRef = std::ptr::null_mut();
        let rc = unsafe { ghostty_terminal_grid_ref_track(raw, Point::new(POINT_ACTIVE, 0, 0), &mut pin) };
        assert_eq!(rc, SUCCESS, "ghostty_terminal_grid_ref_track");
        let mut watch = Self { pin, row: 0, screen: active_screen(raw), revision: 0 };
        watch.row = watch.pinned_row().unwrap_or(0);
        watch
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    fn pinned_row(&self) -> Option<u32> {
        let mut out = PointCoordinate::default();
        let rc = unsafe { ghostty_tracked_grid_ref_point(self.pin, POINT_SCREEN, &mut out) };
        (rc == SUCCESS).then_some(out.y)
    }

    /// Put the pin back on the first row of the active area: the row with
    /// the most history above it to lose, so there is no clearing or eviction
    /// it would not feel. A pin left at the top of history would sit at row
    /// zero and watch the scrollback go without its number changing.
    fn repin(&mut self, raw: Terminal) {
        let rc = unsafe { ghostty_tracked_grid_ref_set(self.pin, raw, Point::new(POINT_ACTIVE, 0, 0)) };
        debug_assert_eq!(rc, SUCCESS, "ghostty_tracked_grid_ref_set");
        self.row = self.pinned_row().unwrap_or(0);
        self.screen = active_screen(raw);
    }

    /// After anything that wrote to the terminal.
    pub(crate) fn check(&mut self, raw: Terminal) {
        // The alternate screen is another grid with no history; a row number
        // from one says nothing about the other.
        let moved = active_screen(raw) != self.screen || self.pinned_row().is_none_or(|row| row < self.row);
        if moved {
            self.revision += 1;
        }
        self.repin(raw);
    }

    /// A reflow renumbers rows below the pin without moving the pin, so a
    /// resize is reported on its own word.
    pub(crate) fn invalidate(&mut self, raw: Terminal) {
        self.revision += 1;
        self.repin(raw);
    }

    pub(crate) fn free(&mut self) {
        unsafe { ghostty_tracked_grid_ref_free(self.pin) };
        self.pin = std::ptr::null_mut();
    }
}

/// GhosttyTerminalScreen: the primary one; the alternate is 1.
const SCREEN_PRIMARY: c_int = 0;

fn active_screen(raw: Terminal) -> c_int {
    let mut out: c_int = 0;
    unsafe { ghostty_terminal_get(raw, DATA_ACTIVE_SCREEN, &mut out as *mut c_int as *mut c_void) };
    out
}

/// One row as the search sees it: the text lower-cased, where each cell's
/// text begins in it, and whether the line runs on into the next row.
struct RowText {
    text: String,
    /// `(byte offset into text, column, width in cells)` per cell with text
    /// or blank; spacer cells of wide characters are not listed.
    cells: Vec<(usize, u16, u16)>,
    wrap: bool,
}

/// A line as the program printed it: one row, or several joined over soft
/// wraps, so that a word broken by the right edge is still one word.
struct Line {
    first_row: u64,
    last_row: u64,
    text: String,
    /// `(byte offset, position, width)` per cell, in reading order.
    cells: Vec<(usize, Pos, u16)>,
}

impl Term {
    /// A counter that moves whenever absolute row numbers stop meaning what
    /// they meant: a resize, a cleared scrollback, a switch between the
    /// primary and the alternate screen, and the eviction of old history once
    /// scrollback is full. Anything addressed by row — a selection, a match —
    /// is only good for the revision it was taken at. See [`HistoryWatch`]
    /// for what the detection cannot promise.
    pub fn history_revision(&self) -> u64 {
        self.history.revision()
    }

    /// Text between two cells, both inclusive, in either order; `None` when a
    /// row is outside what the terminal holds. A column past the right edge
    /// means "to the end of the row". Soft-wrapped rows come back as the one
    /// line they are, and trailing blanks of a line are dropped — what a
    /// clipboard wants.
    pub fn read_text(&self, start: Pos, end: Pos) -> Option<String> {
        let (cols, _) = self.size();
        let (start, end) = if start <= end { (start, end) } else { (end, start) };
        let last_col = cols.saturating_sub(1);
        let selection = Selection {
            start: self.grid_ref(Pos { row: start.row, col: start.col.min(last_col) })?,
            end: self.grid_ref(Pos { row: end.row, col: end.col.min(last_col) })?,
            rectangle: false,
        };
        let text = self.format(&selection, FORMAT_PLAIN, true)?;
        Some(String::from_utf8_lossy(&text).into_owned())
    }

    /// What a selection holds, blanks at the end of its lines left out;
    /// `unwrap` joins rows over soft wraps into the lines they are.
    fn format(&self, selection: &Selection, emit: c_int, unwrap: bool) -> Option<Vec<u8>> {
        let mut formatter: Formatter = std::ptr::null_mut();
        if unsafe { ghostty_formatter_terminal_new(std::ptr::null(), &mut formatter, self.raw) } != SUCCESS {
            return None;
        }
        let (mut ptr, mut len) = (std::ptr::null_mut::<u8>(), 0usize);
        let formatted = unsafe {
            let set = |option: c_int, value: *const c_void| ghostty_formatter_set(formatter, option, value) == SUCCESS;
            let formatted = set(FORMATTER_OPT_EMIT, &emit as *const c_int as *const c_void)
                && set(FORMATTER_OPT_UNWRAP, &unwrap as *const bool as *const c_void)
                && set(FORMATTER_OPT_SELECTION, selection as *const Selection as *const c_void)
                && set(FORMATTER_OPT_EXTRAS, &FORMATTER_EXTRAS_NONE as *const u32 as *const c_void)
                && ghostty_formatter_format_alloc(formatter, std::ptr::null(), &mut ptr, &mut len) == SUCCESS;
            ghostty_formatter_free(formatter);
            formatted
        };
        if !formatted {
            return None;
        }
        let out = unsafe { crate::bytes(ptr, len) }.to_vec();
        if !ptr.is_null() {
            unsafe { ghostty_free(std::ptr::null(), ptr, len) };
        }
        Some(out)
    }

    /// Case-insensitive substring search through history and screen, wrapping
    /// at either end. On a hit the viewport is moved so the match is visible
    /// — not at all if it already is, which keeps the screen still while the
    /// person types — and the match comes back in viewport coordinates.
    ///
    /// Rows are read through grid references one at a time and the search
    /// stops at the first hit, so nothing is copied beyond the lines it
    /// passes. A miss reads every row once.
    pub fn search(&mut self, query: &str, anchor: SearchAnchor, direction: Direction) -> Option<SearchMatch> {
        let needle = lowercase(query);
        if needle.is_empty() {
            return None;
        }
        let bar = self.scrollbar();
        let (cols, _) = self.size();
        if bar.total == 0 || cols == 0 {
            return None;
        }
        let last = Pos { row: bar.total - 1, col: cols - 1 };
        let from = match (anchor, direction) {
            (SearchAnchor::Viewport, Direction::Backward) => {
                Pos { row: (bar.offset + bar.len).clamp(1, bar.total) - 1, col: cols - 1 }
            }
            (SearchAnchor::Viewport, Direction::Forward) => Pos { row: bar.offset.min(last.row), col: 0 },
            (SearchAnchor::At(pos), _) => pos.min(last),
            (SearchAnchor::Past(pos), Direction::Forward) => {
                if pos >= last {
                    Pos { row: 0, col: 0 }
                } else if pos.col + 1 >= cols {
                    Pos { row: pos.row + 1, col: 0 }
                } else {
                    Pos { row: pos.row, col: pos.col + 1 }
                }
            }
            (SearchAnchor::Past(pos), Direction::Backward) => {
                if pos.row > last.row || pos == (Pos { row: 0, col: 0 }) {
                    last
                } else if pos.col == 0 {
                    Pos { row: pos.row - 1, col: cols - 1 }
                } else {
                    Pos { row: pos.row, col: pos.col - 1 }
                }
            }
        };

        let (pos, len) = self.find(&needle, from, direction, bar.total, cols)?;

        let visible = pos.row >= bar.offset && pos.row < bar.offset + bar.len;
        if !visible {
            // Centred, so the lines around the match give it a context.
            let top = pos.row.saturating_sub(bar.len / 2).min(bar.total.saturating_sub(bar.len));
            self.scroll(Scroll::Row(top));
        }
        let offset = self.scrollbar().offset;
        Some(SearchMatch { pos, row: pos.row.saturating_sub(offset) as u16, col: pos.col, len })
    }

    fn find(&self, needle: &str, from: Pos, direction: Direction, total: u64, cols: u16) -> Option<(Pos, u16)> {
        let origin = self.line_around(from.row, total)?;
        let forward = direction == Direction::Forward;

        // The line the search starts in is visited twice: first the part of
        // it ahead of `from`, and at the very end the part behind.
        let in_origin = |ahead: bool| {
            matches_in(&origin, needle, cols, forward).into_iter().find(|(pos, _)| {
                let is_ahead = if forward { *pos >= from } else { *pos <= from };
                is_ahead == ahead
            })
        };
        if let Some(hit) = in_origin(true) {
            return Some(hit);
        }

        // Every other line, away from the origin and around the end.
        let mut row = if forward { origin.last_row + 1 } else { origin.first_row.wrapping_sub(1) };
        loop {
            if row >= total {
                // Past the last row, or below zero on the way up.
                row = if forward { 0 } else { total - 1 };
            }
            if row >= origin.first_row && row <= origin.last_row {
                break;
            }
            let line = self.line_around(row, total)?;
            if let Some(hit) = matches_in(&line, needle, cols, forward).into_iter().next() {
                return Some(hit);
            }
            row = if forward { line.last_row + 1 } else { line.first_row.wrapping_sub(1) };
        }

        in_origin(false)
    }

    /// The whole logical line that `row` is part of.
    fn line_around(&self, row: u64, total: u64) -> Option<Line> {
        let mut first = row;
        while first > 0 && self.row_wraps(first - 1)? {
            first -= 1;
        }
        let mut line = Line { first_row: first, last_row: first, text: String::new(), cells: Vec::new() };
        let mut current = first;
        loop {
            let part = self.row_text(current)?;
            let base = line.text.len();
            line.cells
                .extend(part.cells.iter().map(|(at, col, width)| (base + at, Pos { row: current, col: *col }, *width)));
            line.text.push_str(&part.text);
            line.last_row = current;
            if !part.wrap || current + 1 >= total {
                return Some(line);
            }
            current += 1;
        }
    }

    fn grid_ref(&self, pos: Pos) -> Option<GridRef> {
        let mut out = GridRef::empty();
        let row = u32::try_from(pos.row).ok()?;
        let rc = unsafe { ghostty_terminal_grid_ref(self.raw, Point::new(POINT_SCREEN, pos.col, row), &mut out) };
        (rc == SUCCESS && !out.node.is_null()).then_some(out)
    }

    fn row_wraps(&self, row: u64) -> Option<bool> {
        let grid_ref = self.grid_ref(Pos { row, col: 0 })?;
        Some(wraps(&grid_ref))
    }

    fn row_text(&self, row: u64) -> Option<RowText> {
        let (cols, _) = self.size();
        let mut grid_ref = self.grid_ref(Pos { row, col: 0 })?;
        let mut out = RowText { text: String::with_capacity(cols as usize), cells: Vec::new(), wrap: wraps(&grid_ref) };

        let keys = [CELL_DATA_CODEPOINT, CELL_DATA_CONTENT_TAG, CELL_DATA_WIDE];
        let mut graphemes = [0u32; 16];
        for col in 0..cols {
            grid_ref.x = col;
            let mut cell = 0u64;
            let (mut codepoint, mut tag, mut wide) = (0u32, 0 as c_int, 0 as c_int);
            let mut values: [*mut c_void; 3] = [
                &mut codepoint as *mut u32 as *mut c_void,
                &mut tag as *mut c_int as *mut c_void,
                &mut wide as *mut c_int as *mut c_void,
            ];
            let ok = unsafe {
                ghostty_grid_ref_cell(&grid_ref, &mut cell) == SUCCESS
                    && ghostty_cell_get_multi(
                        cell,
                        keys.len(),
                        keys.as_ptr(),
                        values.as_mut_ptr(),
                        std::ptr::null_mut(),
                    ) == SUCCESS
            };
            if !ok || wide == CELL_WIDE_SPACER_TAIL || wide == CELL_WIDE_SPACER_HEAD {
                continue;
            }
            let width = if wide == CELL_WIDE_WIDE { 2 } else { 1 };
            out.cells.push((out.text.len(), col, width));
            if tag == CELL_CONTENT_CODEPOINT_GRAPHEME {
                let mut len = 0usize;
                let rc =
                    unsafe { ghostty_grid_ref_graphemes(&grid_ref, graphemes.as_mut_ptr(), graphemes.len(), &mut len) };
                // A cluster longer than the buffer keeps its base character,
                // which is enough to be found by.
                let cluster = if rc == SUCCESS { &graphemes[..len] } else { std::slice::from_ref(&codepoint) };
                for cp in cluster {
                    push_lowercase(&mut out.text, *cp);
                }
            } else {
                push_lowercase(&mut out.text, codepoint);
            }
        }
        Some(out)
    }

    /// Rows of history and screen by absolute row, drawn as the renderer
    /// draws the viewport: the same runs, colours already final. What lies
    /// just beyond the viewport, so that a client can move its picture by
    /// less than a row, or further than the daemon has answered yet, and
    /// still have something to show there. A row past the end is left out,
    /// so fewer rows may come back than were asked for.
    ///
    /// The render state only ever holds the viewport, and a second one would
    /// take the dirty flags the first one needs (render.zig: "we're the only
    /// consumer of dirty state"). So these rows are read through grid
    /// references, and their colours by the same rule as the viewport's
    /// (`Colours`).
    pub fn rows_at(&self, first: u64, count: usize) -> Vec<Vec<Span>> {
        let (cols, _) = self.size();
        let colours = Colours::of(self.raw);
        let mut graphemes = vec![0u32; 16];
        let mut uri = vec![0u8; 256];
        let mut out = Vec::with_capacity(count);
        for row in first..first.saturating_add(count as u64) {
            let Some(mut grid_ref) = self.grid_ref(Pos { row, col: 0 }) else { break };
            let mut spans: Vec<Span> = Vec::new();
            let mut text = String::new();
            for col in 0..cols {
                grid_ref.x = col;
                let mut cell = 0u64;
                if unsafe { ghostty_grid_ref_cell(&grid_ref, &mut cell) } != SUCCESS {
                    continue;
                }
                let width = width(cell);
                if width == Width::Spacer {
                    continue;
                }
                let (mut codepoint, mut tag, mut styled, mut linked) = (0u32, 0 as c_int, false, false);
                unsafe {
                    ghostty_cell_get(cell, CELL_DATA_CODEPOINT, &mut codepoint as *mut u32 as *mut c_void);
                    ghostty_cell_get(cell, CELL_DATA_CONTENT_TAG, &mut tag as *mut c_int as *mut c_void);
                    ghostty_cell_get(cell, CELL_DATA_HAS_STYLING, &mut styled as *mut bool as *mut c_void);
                    ghostty_cell_get(cell, CELL_DATA_HAS_HYPERLINK, &mut linked as *mut bool as *mut c_void);
                }

                text.clear();
                if tag == CELL_CONTENT_CODEPOINT_GRAPHEME {
                    let mut len = 0usize;
                    let mut rc = unsafe {
                        ghostty_grid_ref_graphemes(&grid_ref, graphemes.as_mut_ptr(), graphemes.len(), &mut len)
                    };
                    if rc == crate::OUT_OF_SPACE {
                        graphemes.resize(len, 0);
                        rc = unsafe {
                            ghostty_grid_ref_graphemes(&grid_ref, graphemes.as_mut_ptr(), graphemes.len(), &mut len)
                        };
                    }
                    let cluster = if rc == SUCCESS { &graphemes[..len] } else { std::slice::from_ref(&codepoint) };
                    text.extend(cluster.iter().filter_map(|&cp| char::from_u32(cp)));
                } else if let Some(c) = char::from_u32(codepoint).filter(|&c| c != '\0') {
                    text.push(c);
                }
                if text.is_empty() {
                    text.push(' ');
                }

                let mut style = Style::default();
                let styled = styled && unsafe { ghostty_grid_ref_style(&grid_ref, &mut style) } == SUCCESS;
                let style = styled.then_some(&style);
                let (fg, bg) = colours.cell(cell, tag, style);
                let (attrs, fg, bg) = match style {
                    Some(style) => apply_style(style, fg, bg),
                    None => (0, fg, bg),
                };

                let mut link = None;
                if linked {
                    let mut len = 0usize;
                    let mut rc =
                        unsafe { ghostty_grid_ref_hyperlink_uri(&grid_ref, uri.as_mut_ptr(), uri.len(), &mut len) };
                    if rc == crate::OUT_OF_SPACE {
                        uri.resize(len, 0);
                        rc =
                            unsafe { ghostty_grid_ref_hyperlink_uri(&grid_ref, uri.as_mut_ptr(), uri.len(), &mut len) };
                    }
                    if rc == SUCCESS && len > 0 {
                        link = Some(String::from_utf8_lossy(&uri[..len]).into_owned());
                    }
                }

                let wide = width == Width::Wide;
                let cells = if text.chars().nth(1).is_some() {
                    Cells::Cluster { wide }
                } else if wide {
                    Cells::Wide
                } else {
                    Cells::Narrow
                };
                push_cell(&mut spans, &text, fg, bg, attrs, link.as_deref(), cells);
            }
            out.push(spans);
        }
        out
    }

    /// Whether a shell waits on the line its prompt began: the prompt
    /// marks (OSC 133) put the cursor at a prompt, and its row is the
    /// prompt's own. The engine marks every row after a prompt as its
    /// continuation until the shell says a command started (133;C), so a
    /// shell that never says it — cmd, our PowerShell — would leave a
    /// script it runs "at the prompt" for good; Enter always moves to a new
    /// row. A prompt of two lines reads as busy: a question too many,
    /// not a program ended unasked.
    pub fn at_prompt_line(&self) -> bool {
        if !self.cursor_at_prompt() {
            return false;
        }
        let mut y = 0u16;
        let mut grid_ref = GridRef::empty();
        let mut row = 0u64;
        let mut semantic: c_int = 0;
        unsafe {
            ghostty_terminal_get(self.raw, DATA_CURSOR_Y, &mut y as *mut u16 as *mut c_void) == SUCCESS
                && ghostty_terminal_grid_ref(self.raw, Point::new(POINT_ACTIVE, 0, y as u32), &mut grid_ref) == SUCCESS
                && !grid_ref.node.is_null()
                && ghostty_grid_ref_row(&grid_ref, &mut row) == SUCCESS
                && ghostty_row_get(row, ROW_DATA_SEMANTIC_PROMPT, &mut semantic as *mut c_int as *mut c_void) == SUCCESS
                && semantic == ROW_SEMANTIC_PROMPT
        }
    }

    /// Hyperlinks of the rows on screen. Rows say whether they may hold one,
    /// so a screen without links — nearly every screen — costs a few calls
    /// per row and no walk over cells.
    pub(crate) fn viewport_links(&self) -> Vec<LinkRun> {
        let (cols, rows) = self.size();
        let mut runs: Vec<LinkRun> = Vec::new();
        let mut uri = vec![0u8; 256];
        for y in 0..rows {
            let mut grid_ref = GridRef::empty();
            let rc =
                unsafe { ghostty_terminal_grid_ref(self.raw, Point::new(POINT_VIEWPORT, 0, y as u32), &mut grid_ref) };
            if rc != SUCCESS || grid_ref.node.is_null() {
                continue;
            }
            let mut row = 0u64;
            let mut linked = false;
            unsafe {
                ghostty_grid_ref_row(&grid_ref, &mut row);
                ghostty_row_get(row, ROW_DATA_HYPERLINK, &mut linked as *mut bool as *mut c_void);
            }
            if !linked {
                continue;
            }
            for x in 0..cols {
                grid_ref.x = x;
                let mut cell = 0u64;
                let mut has = false;
                unsafe {
                    ghostty_grid_ref_cell(&grid_ref, &mut cell);
                    ghostty_cell_get(cell, CELL_DATA_HAS_HYPERLINK, &mut has as *mut bool as *mut c_void);
                }
                if !has {
                    continue;
                }
                let mut len = 0usize;
                let mut rc =
                    unsafe { ghostty_grid_ref_hyperlink_uri(&grid_ref, uri.as_mut_ptr(), uri.len(), &mut len) };
                if rc == crate::OUT_OF_SPACE {
                    uri.resize(len, 0);
                    rc = unsafe { ghostty_grid_ref_hyperlink_uri(&grid_ref, uri.as_mut_ptr(), uri.len(), &mut len) };
                }
                if rc != SUCCESS || len == 0 {
                    continue;
                }
                let text = String::from_utf8_lossy(&uri[..len]);
                match runs.last_mut() {
                    Some(run) if run.row == y && run.last + 1 == x && run.uri == text => run.last = x,
                    _ => runs.push(LinkRun { row: y, first: x, last: x, uri: text.into_owned() }),
                }
            }
        }
        runs
    }
}

/// How wide a cell is, as the engine laid it out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Width {
    Narrow,
    Wide,
    /// The cells that stand in for the other half of a wide character: the
    /// tail right after it, and the head a row ends with when the character
    /// did not fit and went to the next row. Neither holds text of its own.
    Spacer,
}

pub(crate) fn width(cell: u64) -> Width {
    let mut wide: c_int = 0;
    let rc = unsafe { ghostty_cell_get(cell, CELL_DATA_WIDE, &mut wide as *mut c_int as *mut c_void) };
    match wide {
        _ if rc != SUCCESS => Width::Narrow,
        CELL_WIDE_WIDE => Width::Wide,
        CELL_WIDE_SPACER_TAIL | CELL_WIDE_SPACER_HEAD => Width::Spacer,
        _ => Width::Narrow,
    }
}

fn wraps(grid_ref: &GridRef) -> bool {
    let mut row = 0u64;
    let mut wrap = false;
    unsafe {
        ghostty_grid_ref_row(grid_ref, &mut row) == SUCCESS
            && ghostty_row_get(row, ROW_DATA_WRAP, &mut wrap as *mut bool as *mut c_void) == SUCCESS
            && wrap
    }
}

/// What the engine's colours mean at one moment, read once per frame rather
/// than once per cell. A cell is sent as the program asked for it —
/// "ANSI colour 3", "the default" — and every client turns that into RGB
/// with its own theme. Resolved here instead, with the one palette the
/// engine holds, two desktops watching a session repainted each other's
/// tabs, the last to send its theme winning.
#[derive(Clone)]
pub(crate) struct Colours {
    palette: [Rgb; 256],
    /// Bit `i`: ANSI colour `i` is still the theme's, not one the program
    /// redefined with OSC 4. Told apart by value: a program that sets a
    /// colour to exactly what the theme has is not told from one that left
    /// it alone, and nothing shows the difference.
    themed: u16,
    /// The program's own text and background (OSC 10/11), told apart the
    /// same way; `None` while they are the watcher's.
    pub(crate) fg: Option<Rgb>,
    pub(crate) bg: Option<Rgb>,
}

impl Default for Colours {
    fn default() -> Self {
        Self { palette: [Rgb::default(); 256], themed: u16::MAX, fg: None, bg: None }
    }
}

impl Colours {
    pub(crate) fn of(raw: Terminal) -> Self {
        let palette = |data: c_int| {
            let mut palette = [Rgb::default(); 256];
            unsafe { ghostty_terminal_get(raw, data, palette.as_mut_ptr() as *mut c_void) };
            palette
        };
        let (current, default) = (palette(DATA_COLOR_PALETTE), palette(DATA_COLOR_PALETTE_DEFAULT));
        let themed = (0..16).filter(|&i| current[i] == default[i]).fold(0u16, |bits, i| bits | 1 << i);
        // Either may have no value: a session no window has spoken to yet
        // has no default at all.
        let colour = |data: c_int| {
            let mut rgb = Rgb::default();
            let rc = unsafe { ghostty_terminal_get(raw, data, &mut rgb as *mut Rgb as *mut c_void) };
            (rc == SUCCESS).then_some(rgb)
        };
        let own = |effective: c_int, default: c_int| colour(effective).filter(|&rgb| colour(default) != Some(rgb));
        Self {
            palette: current,
            themed,
            fg: own(DATA_COLOR_FOREGROUND, DATA_COLOR_FOREGROUND_DEFAULT),
            bg: own(DATA_COLOR_BACKGROUND, DATA_COLOR_BACKGROUND_DEFAULT),
        }
    }

    /// Palette entry `index`: by number while it is the theme's to say, as
    /// it stands otherwise. The cube and the grey ramp are no theme's.
    fn entry(&self, index: u8) -> Colour {
        if index < 16 && self.themed & (1 << index) != 0 {
            Colour::Ansi(index)
        } else {
            Colour::Rgb(self.palette[index as usize])
        }
    }

    fn style(&self, colour: &StyleColor) -> Option<Colour> {
        let [r, g, b] = colour.value;
        match colour.tag {
            STYLE_COLOR_PALETTE => Some(self.entry(r)),
            STYLE_COLOR_RGB => Some(Colour::Rgb(Rgb { r, g, b })),
            _ => None,
        }
    }

    /// A cell's text and background before inverse: what its style says,
    /// over the colour an erase left in the cell itself — a cell with no
    /// text may still be painted. `tag` is the cell's [`content_tag`], which
    /// the history's walk has in hand already.
    pub(crate) fn cell(&self, cell: u64, tag: c_int, style: Option<&Style>) -> (Option<Colour>, Option<Colour>) {
        let erased = match tag {
            CELL_CONTENT_BG_COLOR_PALETTE => {
                let mut index = 0u8;
                unsafe { ghostty_cell_get(cell, CELL_DATA_COLOR_PALETTE, &mut index as *mut u8 as *mut c_void) };
                Some(self.entry(index))
            }
            CELL_CONTENT_BG_COLOR_RGB => {
                let mut rgb = Rgb::default();
                unsafe { ghostty_cell_get(cell, CELL_DATA_COLOR_RGB, &mut rgb as *mut Rgb as *mut c_void) };
                Some(Colour::Rgb(rgb))
            }
            _ => None,
        };
        match style {
            Some(style) => (self.style(&style.fg_color), self.style(&style.bg_color).or(erased)),
            None => (None, erased),
        }
    }
}

/// What a cell holds: text, or only a colour an erase left (`GhosttyCellContentTag`).
pub(crate) fn content_tag(cell: u64) -> c_int {
    let mut tag: c_int = 0;
    unsafe { ghostty_cell_get(cell, CELL_DATA_CONTENT_TAG, &mut tag as *mut c_int as *mut c_void) };
    tag
}

/// An empty cell is a space: columns must keep their distance in the text,
/// or "a   b" on screen would be found by "ab".
fn push_lowercase(text: &mut String, codepoint: u32) {
    match char::from_u32(codepoint) {
        Some(c) if codepoint != 0 => text.extend(c.to_lowercase()),
        _ => text.push(' '),
    }
}

fn lowercase(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).collect()
}

/// Every match in a line as `(position, cells)`, nearest-first for the
/// direction given.
fn matches_in(line: &Line, needle: &str, cols: u16, forward: bool) -> Vec<(Pos, u16)> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(offset) = line.text[at..].find(needle) {
        let start = at + offset;
        let end = start + needle.len() - 1;
        let cell_at = |byte: usize| {
            let index = line.cells.partition_point(|(begin, _, _)| *begin <= byte);
            line.cells[index.saturating_sub(1)]
        };
        let (_, first, _) = cell_at(start);
        let (_, last, last_width) = cell_at(end);
        let cells = (last.row - first.row) * cols as u64 + last.col as u64 + last_width as u64 - first.col as u64;
        found.push((first, cells.min(u16::MAX as u64) as u16));
        // Overlapping matches are one step apart, not one needle apart.
        at = start + line.text[start..].chars().next().map_or(1, char::len_utf8);
    }
    if !forward {
        found.reverse();
    }
    found
}

#[cfg(test)]
pub(crate) mod layout {
    use super::*;

    pub(crate) fn sizes() -> Vec<(&'static str, usize)> {
        vec![
            ("GhosttyPointCoordinate", std::mem::size_of::<PointCoordinate>()),
            ("GhosttyPointValue", std::mem::size_of::<PointValue>()),
            ("GhosttyPoint", std::mem::size_of::<Point>()),
            ("GhosttyGridRef", std::mem::size_of::<GridRef>()),
            ("GhosttySelection", std::mem::size_of::<Selection>()),
        ]
    }

    pub(crate) fn offsets() -> Vec<(&'static str, &'static str, usize)> {
        vec![
            ("GhosttyPoint", "value", std::mem::offset_of!(Point, value)),
            ("GhosttyPointCoordinate", "y", std::mem::offset_of!(PointCoordinate, y)),
            ("GhosttyGridRef", "node", std::mem::offset_of!(GridRef, node)),
            ("GhosttyGridRef", "x", std::mem::offset_of!(GridRef, x)),
            ("GhosttyGridRef", "y", std::mem::offset_of!(GridRef, y)),
            ("GhosttySelection", "end", std::mem::offset_of!(Selection, end)),
            ("GhosttySelection", "rectangle", std::mem::offset_of!(Selection, rectangle)),
        ]
    }

    pub(crate) fn enum_values() -> Vec<(&'static str, &'static str, c_int)> {
        vec![
            ("GhosttyPointTag", "ACTIVE", POINT_ACTIVE),
            ("GhosttyPointTag", "VIEWPORT", POINT_VIEWPORT),
            ("GhosttyPointTag", "SCREEN", POINT_SCREEN),
            ("GhosttyFormatterFormat", "PLAIN", FORMAT_PLAIN),
            ("GhosttyFormatterOption", "EMIT", FORMATTER_OPT_EMIT),
            ("GhosttyFormatterOption", "UNWRAP", FORMATTER_OPT_UNWRAP),
            ("GhosttyFormatterOption", "SELECTION", FORMATTER_OPT_SELECTION),
            ("GhosttyFormatterOption", "EXTRAS", FORMATTER_OPT_EXTRAS),
            ("GhosttyRowData", "WRAP", ROW_DATA_WRAP),
            ("GhosttyRowData", "HYPERLINK", ROW_DATA_HYPERLINK),
            ("GhosttyRowData", "SEMANTIC_PROMPT", ROW_DATA_SEMANTIC_PROMPT),
            ("GhosttyRowSemanticPrompt", "PROMPT", ROW_SEMANTIC_PROMPT),
            ("GhosttyTerminalData", "CURSOR_Y", DATA_CURSOR_Y),
            ("GhosttyCellData", "CODEPOINT", CELL_DATA_CODEPOINT),
            ("GhosttyCellData", "CONTENT_TAG", CELL_DATA_CONTENT_TAG),
            ("GhosttyCellData", "WIDE", CELL_DATA_WIDE),
            ("GhosttyCellData", "HAS_HYPERLINK", CELL_DATA_HAS_HYPERLINK),
            ("GhosttyCellContentTag", "CODEPOINT_GRAPHEME", CELL_CONTENT_CODEPOINT_GRAPHEME),
            ("GhosttyCellContentTag", "BG_COLOR_PALETTE", CELL_CONTENT_BG_COLOR_PALETTE),
            ("GhosttyCellContentTag", "BG_COLOR_RGB", CELL_CONTENT_BG_COLOR_RGB),
            ("GhosttyCellData", "COLOR_PALETTE", CELL_DATA_COLOR_PALETTE),
            ("GhosttyCellData", "COLOR_RGB", CELL_DATA_COLOR_RGB),
            ("GhosttyStyleColorTag", "PALETTE", c_int::from(STYLE_COLOR_PALETTE)),
            ("GhosttyStyleColorTag", "RGB", c_int::from(STYLE_COLOR_RGB)),
            ("GhosttyTerminalData", "COLOR_FOREGROUND", DATA_COLOR_FOREGROUND),
            ("GhosttyTerminalData", "COLOR_BACKGROUND", DATA_COLOR_BACKGROUND),
            ("GhosttyTerminalData", "COLOR_PALETTE", DATA_COLOR_PALETTE),
            ("GhosttyTerminalData", "COLOR_FOREGROUND_DEFAULT", DATA_COLOR_FOREGROUND_DEFAULT),
            ("GhosttyTerminalData", "COLOR_BACKGROUND_DEFAULT", DATA_COLOR_BACKGROUND_DEFAULT),
            ("GhosttyCellWide", "WIDE", CELL_WIDE_WIDE),
            ("GhosttyCellWide", "SPACER_TAIL", CELL_WIDE_SPACER_TAIL),
            ("GhosttyCellWide", "SPACER_HEAD", CELL_WIDE_SPACER_HEAD),
        ]
    }
}
