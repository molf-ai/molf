//! A picture that moves ahead of the daemon's viewport.
//!
//! The viewport is the daemon's, and a move of it is a round trip: under a
//! finger on a phone a network away, or a trackpad that moves by pixels, a
//! picture that waits for it moves in jumps of a row, late. A client keeps
//! rows beyond its viewport (`Attach::overscan`) and moves its own picture
//! over them by any fraction of a row, at once; the daemon is asked for the
//! whole row the picture has reached, and its answer brings the next rows
//! in. What happens while the hand is off the picture — output, a search,
//! another window scrolling — is the daemon's again.

use super::ScreenReplica;
use molf_proto::{ScrollTo, Scrollbar};

/// Rows a client keeps beyond each edge of a viewport `rows` tall
/// (`Attach::overscan`): a screen's worth. A fling runs at up to a couple
/// of hundred rows a second, and the daemon's answer takes a few tens of
/// milliseconds on a home network and a couple of hundred across the world;
/// a screen covers either without the picture running into rows it does not
/// have. Over a local socket a fraction of a row would do, and a screen
/// costs the daemon a tenth of a millisecond a frame.
pub fn overscan(rows: u16) -> u16 {
    rows
}

/// Where to draw from: the absolute row at the top edge, and how much of it
/// is already scrolled past, in `0.0..1.0` of a row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub top: u64,
    pub fraction: f32,
}

impl View {
    /// The row of the program's own screen that is drawn `down` rows below
    /// the top edge; negative for a row of the history, which is not the
    /// program's to be clicked on.
    pub fn program_row(&self, scrollback: Scrollbar, down: f32) -> f32 {
        (self.top as i64 - scrollback.screen_top() as i64) as f32 + self.fraction + down
    }
}

#[derive(Debug, Default)]
pub struct Scroller {
    /// The picture's top edge in absolute rows, while it is the client's.
    /// `None` is the daemon's viewport.
    top: Option<f64>,
    /// The row numbering `top` speaks in: a new one makes it meaningless.
    revision: u64,
    /// What the daemon was last asked for, so a row is asked for once.
    asked: Option<ScrollTo>,
    /// The hand is off, and the daemon's viewport stood here when it let
    /// go. Once the daemon moves — to the row asked for, or anywhere else
    /// someone sent it since — the picture follows the daemon again.
    settled: Option<u64>,
}

impl Scroller {
    pub fn new() -> Self {
        Self::default()
    }

    /// Where the picture is. Hands it back to the daemon when there is
    /// nothing of the client's left in it.
    pub fn view(&mut self, replica: &ScreenReplica) -> View {
        let screen = &replica.screen;
        if self.revision != screen.history_revision {
            self.revision = screen.history_revision;
            self.release();
        }
        let offset = screen.scrollback.offset;
        if self.settled.is_some_and(|from| from != offset || self.top == Some(offset as f64)) {
            self.release();
        }
        match self.top {
            None => View { top: screen.scrollback.offset, fraction: 0.0 },
            Some(top) => View { top: top.floor() as u64, fraction: top.fract() as f32 },
        }
    }

    /// The hand moved the picture by `rows`, negative towards older output.
    /// Returns where it is now, and what to ask the daemon for, if anything.
    pub fn by(&mut self, replica: &ScreenReplica, rows: f64) -> (View, Option<ScrollTo>) {
        self.view(replica);
        self.settled = None;
        let bar = replica.screen.scrollback;
        let bottom = self.bottom(replica);
        let top = (self.top.unwrap_or(bar.offset as f64) + rows).clamp(0.0, bottom);
        let target = if top >= bottom {
            // At the bottom the picture is the daemon's: it follows output
            // there, which no row number would.
            self.top = None;
            ScrollTo::Bottom
        } else {
            self.top = Some(top);
            ScrollTo::Row { row: top.floor() as u64 }
        };
        let ask = self.ask(target, bar.at_bottom());
        (self.view(replica), ask)
    }

    /// The hand let go and nothing carries the picture on: it comes to rest
    /// on a whole row, which the daemon is asked for.
    pub fn settle(&mut self, replica: &ScreenReplica) -> (View, Option<ScrollTo>) {
        self.view(replica);
        let Some(top) = self.top else { return (self.view(replica), None) };
        let row = top.round().min(self.bottom(replica));
        self.top = Some(row);
        self.settled = Some(replica.screen.scrollback.offset);
        let ask = self.ask(ScrollTo::Row { row: row as u64 }, replica.screen.scrollback.at_bottom());
        (self.view(replica), ask)
    }

    /// The highest the top edge can be: a screen above the end of history.
    fn bottom(&self, replica: &ScreenReplica) -> f64 {
        let screen = &replica.screen;
        screen.scrollback.total.saturating_sub(screen.rows.len() as u64) as f64
    }

    fn ask(&mut self, target: ScrollTo, at_bottom: bool) -> Option<ScrollTo> {
        if self.asked == Some(target) || (self.asked.is_none() && target == ScrollTo::Bottom && at_bottom) {
            return None;
        }
        self.asked = Some(target);
        Some(target)
    }

    /// The daemon's viewport is the picture again: something moved it on
    /// purpose — a page key, a search, the scrollbar.
    pub fn release(&mut self) {
        self.top = None;
        self.asked = None;
        self.settled = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use molf_proto::{Screen, Scrollbar};

    use crate::screen::testing::screen;

    /// A replica whose viewport of `len` rows stands at `offset` in a
    /// history of `total`.
    fn at(offset: u64, total: u64, len: usize) -> ScreenReplica {
        let lines: Vec<String> = (0..len).map(|i| format!("row {}", offset + i as u64)).collect();
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let screen = Screen { scrollback: Scrollbar { total, offset, len: len as u64 }, ..screen(&refs) };
        ScreenReplica { screen, ..ScreenReplica::default() }
    }

    #[test]
    fn the_picture_moves_by_fractions_and_asks_for_each_whole_row_once() {
        let mut scroller = Scroller::new();
        let replica = at(90, 100, 10);
        assert_eq!(scroller.view(&replica), View { top: 90, fraction: 0.0 });

        let (view, ask) = scroller.by(&replica, -0.25);
        assert_eq!(view, View { top: 89, fraction: 0.75 });
        assert_eq!(ask, Some(ScrollTo::Row { row: 89 }));
        let (view, ask) = scroller.by(&replica, -0.25);
        assert_eq!(view, View { top: 89, fraction: 0.5 });
        assert_eq!(ask, None, "the same row is not asked for twice");
        let (_, ask) = scroller.by(&replica, -1.0);
        assert_eq!(ask, Some(ScrollTo::Row { row: 88 }));
    }

    #[test]
    fn the_picture_stops_at_both_ends_and_the_bottom_is_the_daemons() {
        let mut scroller = Scroller::new();
        let replica = at(5, 100, 10);
        let (view, _) = scroller.by(&replica, -50.0);
        assert_eq!(view, View { top: 0, fraction: 0.0 });

        let replica = at(88, 100, 10);
        let (view, ask) = scroller.by(&replica, 500.0);
        assert_eq!(view, View { top: 88, fraction: 0.0 }, "the daemon's viewport until it answers");
        assert_eq!(ask, Some(ScrollTo::Bottom));
        let replica = at(90, 100, 10);
        assert_eq!(scroller.view(&replica), View { top: 90, fraction: 0.0 });
        let (_, ask) = scroller.by(&replica, 3.0);
        assert_eq!(ask, None, "already at the bottom");
    }

    #[test]
    fn at_rest_the_picture_is_the_daemons_again() {
        let mut scroller = Scroller::new();
        let replica = at(90, 100, 10);
        // 87.6: row 87 is asked for on the way, and the rest is nearer 88.
        scroller.by(&replica, -2.4);
        let (view, ask) = scroller.settle(&replica);
        assert_eq!(view, View { top: 88, fraction: 0.0 }, "a whole row");
        assert_eq!(ask, Some(ScrollTo::Row { row: 88 }));

        // The daemon still stands where it was: the picture stays put.
        assert_eq!(scroller.view(&replica), View { top: 88, fraction: 0.0 });
        // It arrives; from here on another window's scrolling shows.
        assert_eq!(scroller.view(&at(88, 100, 10)), View { top: 88, fraction: 0.0 });
        assert_eq!(scroller.view(&at(40, 100, 10)), View { top: 40, fraction: 0.0 });
    }

    /// Someone else moved the viewport before the row asked for came: that
    /// is where the daemon is, and the picture goes there rather than wait
    /// for a screen that may have been skipped.
    #[test]
    fn at_rest_another_move_of_the_daemons_wins() {
        let mut scroller = Scroller::new();
        scroller.by(&at(90, 100, 10), -2.4);
        scroller.settle(&at(90, 100, 10));
        assert_eq!(scroller.view(&at(30, 100, 10)), View { top: 30, fraction: 0.0 });
    }

    #[test]
    fn a_new_row_numbering_hands_the_picture_back() {
        let mut scroller = Scroller::new();
        let mut replica = at(90, 100, 10);
        scroller.by(&replica, -30.5);
        replica.screen.history_revision = 1;
        assert_eq!(scroller.view(&replica), View { top: 90, fraction: 0.0 });
    }

    #[test]
    fn a_screen_with_no_history_does_not_move() {
        let mut scroller = Scroller::new();
        let replica = at(0, 10, 10);
        let (view, ask) = scroller.by(&replica, -3.0);
        assert_eq!(view, View { top: 0, fraction: 0.0 });
        assert_eq!(ask, None);
    }
}
