//! The screen on the wire, and the only thing that is allowed to be frequent.
//!
//! The daemon owns the single terminal engine. What a client holds is a copy of
//! the picture, updated by the rows that changed. This is the mosh arrangement,
//! and the reason for it is not elegance: a client that has fallen behind wants
//! the *latest* screen, never the intermediate ones. A build that printed forty
//! thousand lines collapses into the handful of rows that survived on screen,
//! and nothing has to be dropped, marked as a gap, or explained to the user.
//!
//! Besides the wire types, the tracker that diffs for one client and the
//! replica that applies what it sends, this module holds what any client
//! does with a copy of a screen without drawing it: columns and text
//! ([`grid`]), selection, links, and matches of a search. A window and a
//! browser client need the same answers, and none of it needs a display to be
//! tested.

use std::sync::Arc;

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, IgnoredAny, SeqAccess, Visitor},
    ser::SerializeSeq,
};

use crate::session::SessionId;

pub mod grid;
pub mod links;
mod replica;
mod scroller;
pub mod search;
pub mod selection;
mod span;
mod tracker;

pub use replica::{Changes, Gap, ScreenReplica};
pub use scroller::{Scroller, View, overscan};
pub use span::{Cells, Span, attrs};
pub use tracker::ScreenTracker;

/// One row of the screen. Shared: a row that did not change between two
/// screens is the same allocation in both, which is what makes a copy of a
/// screen cheap and "did this row change" a pointer comparison first.
pub type Line = Arc<[Span]>;

/// A viewport cell: column and row on the screen as it is shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Cell {
    pub col: u16,
    pub row: u16,
}

/// A cell by absolute row — counted from the oldest line of history, the row
/// space of [`Scrollbar`](crate::Scrollbar) — so it stays on its text while
/// the viewport moves. `row` first, so that the derived order is reading
/// order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Pos {
    pub row: u64,
    pub col: u16,
}

/// One changed row: its index in the viewport, and what it now contains.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row(pub u16, pub Line);

/// A row beyond the viewport, by absolute row (the row space of the
/// scrollbar), for a client that asked for overscan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Around(pub u64, pub Line);

/// The shape a program asked for with DECSCUSR (T13).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CursorShape {
    Block,
    Bar,
    Underline,
}

/// Where the cursor is and what it looks like.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Cursor {
    /// The program hid it, or it is scrolled out of view.
    #[default]
    Hidden,
    Shown {
        at: Cell,
        /// `None`: the program asked for nothing, and the window's own
        /// setting applies. The engine cannot tell its default block from a
        /// block that was asked for, so a block arrives as `None` too.
        shape: Option<CursorShape>,
        blink: bool,
    },
}

impl Cursor {
    pub fn at(&self) -> Option<Cell> {
        match self {
            Cursor::Hidden => None,
            Cursor::Shown { at, .. } => Some(*at),
        }
    }
}

/// On the wire: `[]` for hidden, otherwise `[col, row, shape, blink]` with the
/// shape numbered 0 none, 1 block, 2 bar, 3 underline.
impl Serialize for Cursor {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Cursor::Hidden => serializer.serialize_seq(Some(0))?.end(),
            Cursor::Shown { at, shape, blink } => {
                let code: u16 = match shape {
                    None => 0,
                    Some(CursorShape::Block) => 1,
                    Some(CursorShape::Bar) => 2,
                    Some(CursorShape::Underline) => 3,
                };
                let mut seq = serializer.serialize_seq(Some(4))?;
                for value in [at.col, at.row, code, *blink as u16] {
                    seq.serialize_element(&value)?;
                }
                seq.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for Cursor {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct CursorVisitor;

        impl<'de> Visitor<'de> for CursorVisitor {
            type Value = Cursor;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a cursor: [] or [col, row, shape, blink]")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Cursor, A::Error> {
                let Some(col) = seq.next_element::<u16>()? else { return Ok(Cursor::Hidden) };
                let mut next = |at| seq.next_element::<u16>()?.ok_or_else(|| de::Error::invalid_length(at, &self));
                let row = next(1)?;
                let shape = match next(2)? {
                    0 => None,
                    1 => Some(CursorShape::Block),
                    2 => Some(CursorShape::Bar),
                    3 => Some(CursorShape::Underline),
                    code => {
                        return Err(de::Error::invalid_value(de::Unexpected::Unsigned(code.into()), &"a shape 0..=3"));
                    }
                };
                let blink = next(3)? != 0;
                if seq.next_element::<IgnoredAny>()?.is_some() {
                    return Err(de::Error::invalid_length(5, &self));
                }
                Ok(Cursor::Shown { at: Cell { col, row }, shape, blink })
            }
        }

        deserializer.deserialize_seq(CursorVisitor)
    }
}

/// The whole picture, as the daemon currently sees it. Never sent as such —
/// it is what deltas are computed from, and what a full delta carries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Screen {
    pub rows: Vec<Line>,
    /// The engine's width of the grid — not the longest row's, which is
    /// shorter than the grid whenever the right edge is blank.
    pub cols: u16,
    pub cursor: Cursor,
    pub fg: u32,
    pub bg: u32,
    pub accents: Accents,
    pub scrollback: crate::Scrollbar,
    pub history_revision: u64,
    /// The program has a mouse mode on, and the wheel and clicks are its
    /// (T5). Part of the picture, not an event beside it: a window that
    /// attached after the switch once never heard of it and scrolled a
    /// history the alternate screen does not have.
    pub mouse: bool,
    /// Rows of history right above the viewport, oldest first, and right
    /// below it when it is scrolled back: as many as the attached client
    /// that wants the most asked for (`Attach::overscan`). Each client is
    /// sent its own share of them by absolute row (`ScreenDelta::around`),
    /// never these vectors as they are.
    pub above: Vec<Line>,
    pub below: Vec<Line>,
}

impl Screen {
    /// Rows that did not change since `previous` become the same allocation
    /// as there, so everyone downstream — every client's tracker, the
    /// window's cache of drawn rows — can tell by a pointer.
    pub fn share_rows_with(&mut self, previous: &Screen) {
        for (row, old) in self.rows.iter_mut().zip(&previous.rows) {
            if !Arc::ptr_eq(row, old) && row == old {
                *row = old.clone();
            }
        }
        // Rows around the viewport are matched by absolute row, since the
        // two vectors start wherever each viewport stood.
        if self.history_revision == previous.history_revision {
            let old = previous.around_rows().collect::<std::collections::HashMap<u64, &Line>>();
            let (above_first, below_first) = self.around_starts();
            for (i, row) in self.above.iter_mut().enumerate() {
                share(row, old.get(&(above_first + i as u64)));
            }
            for (i, row) in self.below.iter_mut().enumerate() {
                share(row, old.get(&(below_first + i as u64)));
            }
        }
    }

    /// Absolute rows of `above[0]` and `below[0]`.
    fn around_starts(&self) -> (u64, u64) {
        let bar = self.scrollback;
        (bar.offset.saturating_sub(self.above.len() as u64), bar.offset + self.rows.len() as u64)
    }

    /// Every row around the viewport, by absolute row.
    pub fn around_rows(&self) -> impl Iterator<Item = (u64, &Line)> {
        let (above_first, below_first) = self.around_starts();
        let above = self.above.iter().enumerate().map(move |(i, row)| (above_first + i as u64, row));
        let below = self.below.iter().enumerate().map(move |(i, row)| (below_first + i as u64, row));
        above.chain(below)
    }

    /// The rows around the viewport a client with `overscan` holds: up to
    /// that many on either side.
    pub fn around_for(&self, overscan: u16) -> impl Iterator<Item = (u64, &Line)> {
        let (above_first, below_first) = self.around_starts();
        let from = self.scrollback.offset.saturating_sub(u64::from(overscan)).max(above_first);
        let to = below_first + u64::from(overscan);
        self.around_rows().filter(move |(row, _)| *row >= from && *row < to)
    }
}

fn share(row: &mut Line, old: Option<&&Line>) {
    if let Some(old) = old
        && !Arc::ptr_eq(row, old)
        && row == *old
    {
        *row = (*old).clone();
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Accents {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_text: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_bg: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_fg: Option<u32>,
}

impl Accents {
    pub fn is_empty(&self) -> bool {
        *self == Accents::default()
    }
}

/// What actually goes out.
///
/// `full` is not an optimisation switch, it is the recovery path: any time the
/// daemon cannot cheaply say what changed since what this client has, it sends
/// everything and the client throws its copy away. Resizes, attaches and a
/// client that missed too much all end up here.
/// Fields that do not change are left out, and absent means "keep what you
/// have" rather than "zero". Measured, not guessed: at forty lines of trickled
/// output the row text was a quarter of the traffic and the envelope was the
/// rest, because a delta repeated its geometry and colours sixty times a
/// second for nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenDelta {
    pub session: SessionId,
    /// Which process drew this. A screen of the shell that was here before a
    /// restart must not be painted over the new one.
    pub incarnation: u32,
    /// Increases by one per screen the daemon has produced for this session.
    /// The client echoes it back so the daemon knows what to diff against.
    pub generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cols: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows_total: Option<u16>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub full: bool,
    /// Rows the picture moved up before these rows were applied; negative
    /// is down, which is what reading back through history does.
    ///
    /// Without this a scrolling terminal sends its whole screen on every line
    /// it prints, because every row did in fact change — this was measured on
    /// the first run and it made a forty-line trickle cost more than the raw
    /// bytes would have. The client shifts what it holds and then applies the
    /// rows below, which is the same trick a terminal plays on its own display.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub scroll: i16,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<Row>,
    /// Rows around the viewport this client does not hold yet, or holds
    /// different. What it holds is the rows within its overscan of the
    /// viewport; everything further off it forgets, as the daemon does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub around: Vec<Around>,
    /// Absent means the cursor did not change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<Cursor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fg: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accents: Option<Accents>,
    /// Where the viewport sits now. Sent only when it moved, which on a
    /// session nobody is scrolling is never.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scrollback: Option<crate::Scrollbar>,
    /// Address-space revision captured with the cells, for selection reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mouse: Option<bool>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn is_zero(value: &i16) -> bool {
    *value == 0
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    pub fn line(text: &str) -> Line {
        Arc::from(vec![Span::plain(text)])
    }

    pub fn screen(lines: &[&str]) -> Screen {
        Screen {
            rows: lines.iter().map(|l| line(l)).collect(),
            cols: 80,
            cursor: Cursor::Shown { at: Cell::default(), shape: None, blink: false },
            fg: 0xc0c0c0,
            bg: 0x000000,
            scrollback: Default::default(),
            history_revision: 0,
            mouse: false,
            above: Vec::new(),
            below: Vec::new(),
            accents: Default::default(),
        }
    }
}
