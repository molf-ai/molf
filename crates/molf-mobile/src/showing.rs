//! A session the phone shows: the copy of its screen, the picture
//! under the finger ahead of the daemon's viewport, and the selection.
//! The phone's alone — the window draws its own — and pure: the host's
//! thread feeds it the daemon's screens, the interface its gestures.

use molf_client::{
    ScreenReplica, Scroller, View,
    images::{Rank, place},
    selection::{Granularity, Selection, Side},
};
use molf_proto::{Line, Pos, ScreenDelta, SessionId};

use crate::{
    pictures::Named,
    types::{CellSize, Grid},
};

/// One session the phone shows: the copy of its screen and the size the
/// phone asked for.
pub struct Showing {
    pub replica: ScreenReplica,
    /// The picture under the finger, ahead of the daemon's viewport.
    pub(crate) scroller: Scroller,
    /// Fractions of a row a swipe moved while the program had the mouse,
    /// until they make a whole wheel press.
    pub(crate) wheel_debt: f32,
    pub(crate) cols: u16,
    pub(crate) rows: u16,
    /// What a cell of the view measures: told to the daemon with
    /// the size, and what the screen's pictures are placed by. `None`
    /// until the view has said — and until then no picture is asked for:
    /// there is nowhere to draw it.
    pub(crate) cell: Option<CellSize>,
    /// How many times the daemon has said which pictures this screen has
    /// (`ScreenDelta::images`), over every copy this showing held: what a
    /// picture answered "gone" is measured against (`Wanted::set`).
    picture_sets: u64,
    /// An `Attach` is out; a delta that arrives meanwhile is for the copy
    /// the answer replaces, and is dropped.
    pub(crate) attaching: bool,
    /// `Detach` was sent for the background; the copy is kept for
    /// the return, which attaches again.
    pub(crate) detached: bool,
    /// What the person selected, by absolute row: it stays on its
    /// text while the picture scrolls, and goes when that text changes.
    pub selection: Option<Selection>,
}

/// What copying a selection needs once it has ended (`take_selection`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionRead {
    pub start: Pos,
    pub end: Pos,
    pub revision: u64,
    pub incarnation: Option<u32>,
    /// The text from the rows the phone held, when it held them all.
    pub here: Option<String>,
}

/// What a swipe comes to (`Showing::swipe`).
pub(crate) enum Swipe {
    /// Whole wheel presses for the program, negative for older, and the row
    /// of its screen they are over.
    Wheel(i32, f32),
    /// The picture moved; the daemon is asked for the row it reached.
    Moved(View, Option<molf_proto::ScrollTo>),
}

impl Showing {
    pub(crate) fn new(grid: Grid) -> Self {
        Self {
            replica: ScreenReplica::default(),
            scroller: Scroller::new(),
            wheel_debt: 0.0,
            cols: grid.cols,
            rows: grid.rows,
            cell: grid.cell,
            picture_sets: 0,
            attaching: false,
            detached: false,
            selection: None,
        }
    }

    /// The view's grid now. The answer is whether anything of it changed.
    pub(crate) fn fit(&mut self, grid: Grid) -> bool {
        // A size said without a cell — the first, before the view is laid
        // out — leaves the cell that was said before.
        let cell = grid.cell.or(self.cell);
        let changed = (self.cols, self.rows, self.cell) != (grid.cols, grid.rows, cell);
        (self.cols, self.rows, self.cell) = (grid.cols, grid.rows, cell);
        changed
    }

    /// A screen from the daemon is about to be taken into the copy: one
    /// that says its pictures is another telling of them.
    pub(crate) fn told(&mut self, delta: &ScreenDelta) {
        self.picture_sets += u64::from(delta.images.is_some());
    }

    /// The pictures on the rows held, each once: the sooner wanted
    /// those a row of which is in the picture now, and how closely each is
    /// drawn. None while the showing is let go for the background, and
    /// none before the view has said its cell.
    pub(crate) fn pictures(&mut self, session: SessionId) -> Vec<Named> {
        let Some(cell) = self.cell.filter(|_| !self.detached) else { return Vec::new() };
        let top = self.view().top;
        let screen = &self.replica.screen;
        let bottom = top + screen.rows.len() as u64;
        let mut named: Vec<Named> = Vec::new();
        for placement in &screen.images {
            let rank = if placement.on_rows(top, bottom) { Rank::OnView } else { Rank::Around };
            let detail = place::detail(placement, (cell.width, cell.height));
            match named.iter_mut().find(|named| named.image == placement.image) {
                // One placement on view makes the picture wanted now, and
                // the closest of them is how much of it is needed.
                Some(named) => {
                    named.rank = named.rank.min(rank);
                    named.detail = detail.map_or(named.detail, |detail| named.detail.min(detail));
                }
                None => named.push(Named {
                    session,
                    image: placement.image,
                    rank,
                    set: self.picture_sets,
                    // A placement that shows nothing asks nothing of the
                    // copy; alone, it gets the picture as it is.
                    detail: detail.unwrap_or(f32::INFINITY),
                }),
            }
        }
        for named in &mut named {
            if named.detail == f32::INFINITY {
                named.detail = 1.0;
            }
        }
        named
    }

    /// A long press: the word under the finger. Over a blank — past the
    /// end of a line, between words — the one cell, so that a press
    /// always shows something to take the handles from.
    pub(crate) fn select_word(&mut self, at: Pos, side: Side) {
        let cols = self.replica.screen.cols;
        let row = self.replica.line_at(at.row).cloned();
        let blank = row.as_deref().is_none_or(|row| {
            let text = molf_client::grid::RowText::new(row);
            text.index_at_col(at.col).is_none_or(|index| text.first_char(index).is_whitespace())
        });
        self.selection = Some(if blank {
            let mut cell = Selection::start(at, Side::Left, Granularity::Cell, row.as_deref(), cols);
            cell.extend(at, Side::Right, row.as_deref(), cols);
            cell
        } else {
            Selection::start(at, side, Granularity::Word, row.as_deref(), cols)
        });
    }

    /// The address of the link under `at`, if the phone may open it:
    /// an OSC 8 address or a URL in the text, by the window's rules. A
    /// `file://` address never is: it names a file on the daemon's disk,
    /// and the phone is never that machine.
    pub(crate) fn link_at(&self, at: Pos) -> Option<String> {
        let row = self.replica.line_at(at.row)?;
        molf_client::links::link_at(row, at.col, "")
            .map(|link| link.url)
            .filter(|url| !url.get(..7).is_some_and(|scheme| scheme.eq_ignore_ascii_case("file://")))
    }

    pub(crate) fn select_extend(&mut self, to: Pos, side: Side) {
        let cols = self.replica.screen.cols;
        let row = self.replica.line_at(to.row).cloned();
        if let Some(selection) = self.selection.as_mut() {
            selection.extend(to, side, row.as_deref(), cols);
        }
    }

    /// The rows of the selection, when the phone holds every one of them:
    /// the text without the daemon, for when it cannot be asked.
    pub(crate) fn selected_here(&self) -> Option<String> {
        let selection = self.selection.as_ref().filter(|s| !s.is_empty())?;
        let (first, last) = selection.rows();
        let rows: Vec<Line> = (first..=last).map(|row| self.replica.line_at(row).cloned()).collect::<Option<_>>()?;
        Some(molf_client::selection::text_from_screen(selection, &rows, first, self.replica.screen.cols))
    }

    /// After the copy changed: a selection whose rows were renumbered or
    /// rewritten goes rather than copy other text than it shows.
    pub(crate) fn keep_selection(&mut self, revision: u64, touched: impl FnOnce(u64, u64) -> bool) {
        let Some(selection) = &self.selection else { return };
        let (first, last) = selection.rows();
        if revision != self.replica.screen.history_revision || touched(first, last) {
            self.selection = None;
        }
    }

    /// Where the picture is drawn from now.
    pub fn view(&mut self) -> View {
        self.scroller.view(&self.replica)
    }

    /// A swipe of `rows`, any fraction of one. While the program has the
    /// mouse the history it is looking at is its own — the
    /// alternate screen has none to scroll — so the swipe reaches it as
    /// wheel presses, one a row, as the window's trackpad does. Otherwise
    /// the picture moves ahead of the daemon's viewport over the rows the
    /// phone holds around it.
    /// `down` is how far below the top edge the finger is, in rows.
    pub(crate) fn swipe(&mut self, rows: f32, down: f32) -> Swipe {
        if self.replica.screen.mouse {
            self.wheel_debt += rows;
            let whole = self.wheel_debt.trunc();
            self.wheel_debt -= whole;
            let row = self.view().program_row(self.replica.screen.scrollback, down);
            return Swipe::Wheel(whole as i32, row);
        }
        let (view, ask) = self.scroller.by(&self.replica, f64::from(rows));
        Swipe::Moved(view, ask)
    }

    /// The row of the program's screen drawn `down` rows below the top edge,
    /// while the program has the mouse; `None` too for a row of the history.
    pub(crate) fn program_row(&mut self, down: f32) -> Option<f32> {
        let row = self.view().program_row(self.replica.screen.scrollback, down);
        (self.replica.screen.mouse && row >= 0.0).then_some(row)
    }

    /// The finger is off: the picture rests on a whole row.
    pub(crate) fn settle(&mut self) -> (View, Option<molf_proto::ScrollTo>) {
        self.wheel_debt = 0.0;
        self.scroller.settle(&self.replica)
    }
}
