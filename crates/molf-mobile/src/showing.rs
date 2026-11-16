//! A session the phone shows (MB-3): the copy of its screen, the picture
//! under the finger ahead of the daemon's viewport (T7), and the selection
//! (T5). The phone's alone — the window draws its own — and pure: the host's
//! thread feeds it the daemon's screens, the interface its gestures.

use molf_client::{
    ScreenReplica, Scroller, View,
    selection::{Granularity, Selection, Side},
};
use molf_proto::{Line, Pos};

/// One session the phone shows: the copy of its screen and the size the
/// phone asked for.
pub struct Showing {
    pub replica: ScreenReplica,
    /// The picture under the finger, ahead of the daemon's viewport (T7).
    pub(crate) scroller: Scroller,
    /// Fractions of a row a swipe moved while the program had the mouse,
    /// until they make a whole wheel press.
    pub(crate) wheel_debt: f32,
    pub(crate) cols: u16,
    pub(crate) rows: u16,
    /// An `Attach` is out; a delta that arrives meanwhile is for the copy
    /// the answer replaces, and is dropped.
    pub(crate) attaching: bool,
    /// `Detach` was sent for the background (MB7); the copy is kept for
    /// the return, which attaches again.
    pub(crate) detached: bool,
    /// What the person selected (T5), by absolute row: it stays on its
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
    /// Whole wheel presses for the program, negative for older.
    Wheel(i32),
    /// The picture moved; the daemon is asked for the row it reached.
    Moved(View, Option<molf_proto::ScrollTo>),
}

impl Showing {
    pub(crate) fn new(cols: u16, rows: u16) -> Self {
        Self {
            replica: ScreenReplica::default(),
            scroller: Scroller::new(),
            wheel_debt: 0.0,
            cols,
            rows,
            attaching: false,
            detached: false,
            selection: None,
        }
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

    /// The address of the link under `at`, if the phone may open it (T8):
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
    /// rewritten goes rather than copy other text than it shows (T6).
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
    /// mouse (D107) the history it is looking at is its own — the
    /// alternate screen has none to scroll — so the swipe reaches it as
    /// wheel presses, one a row, as the window's trackpad does. Otherwise
    /// the picture moves ahead of the daemon's viewport over the rows the
    /// phone holds around it (T7).
    pub(crate) fn swipe(&mut self, rows: f32) -> Swipe {
        if self.replica.screen.mouse {
            self.wheel_debt += rows;
            let whole = self.wheel_debt.trunc();
            self.wheel_debt -= whole;
            return Swipe::Wheel(whole as i32);
        }
        let (view, ask) = self.scroller.by(&self.replica, f64::from(rows));
        Swipe::Moved(view, ask)
    }

    /// The finger is off: the picture rests on a whole row.
    pub(crate) fn settle(&mut self) -> (View, Option<molf_proto::ScrollTo>) {
        self.wheel_debt = 0.0;
        self.scroller.settle(&self.replica)
    }
}
