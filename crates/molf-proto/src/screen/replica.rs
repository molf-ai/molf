//! The client's copy of the picture.

use std::{collections::BTreeMap, sync::Arc};

use super::{Around, Line, Row, Screen, ScreenDelta};

/// Applying a delta is the whole of what a viewer does, and it is
/// deliberately trivial: no parser, no terminal state machine, nothing that
/// can disagree with the daemon about what a byte meant.
#[derive(Debug, Clone, Default)]
pub struct ScreenReplica {
    pub screen: Screen,
    pub generation: u64,
    /// Rows this copy asked for beyond each edge of the viewport
    /// (`Attach::overscan`).
    pub overscan: u16,
    /// Those rows, by absolute row: what the picture shows while it moves
    /// ahead of the daemon's viewport. Kept to the overscan of wherever the
    /// viewport now is, as the daemon keeps its idea of them.
    pub around: BTreeMap<u64, Line>,
}

/// A delta that did not apply — a gap in generations, or rows outside the
/// current geometry. The caller re-attaches to get a full screen instead of
/// showing something subtly wrong. Nothing of the delta has been applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gap;

/// What a delta changed, by absolute row (the row space of the scrollbar).
///
/// A row that merely moved — the viewport scrolled, a line printed at the
/// bottom pushed the others up — keeps its absolute number and its text, and
/// is not here. Only a row whose text at the same absolute number is now
/// different is: what a selection over it would copy has changed under it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    rows: Vec<u64>,
}

impl Changes {
    pub fn rows(&self) -> &[u64] {
        &self.rows
    }

    /// Whether any changed row lies in `first..=last`.
    pub fn touches(&self, first: u64, last: u64) -> bool {
        self.rows.iter().any(|row| (first..=last).contains(row))
    }
}

impl ScreenReplica {
    pub fn apply(&mut self, delta: &ScreenDelta) -> Result<Changes, Gap> {
        let rows_total = delta.rows_total.map_or(self.screen.rows.len(), usize::from);
        let shift = delta.scroll.unsigned_abs() as usize;
        // Everything is checked before anything is written: a refused delta
        // leaves the copy as it was.
        if !delta.full
            && (self.screen.rows.len() != rows_total
                || delta.generation != self.generation + 1
                || (shift > 0 && shift >= rows_total))
        {
            return Err(Gap);
        }
        if delta.rows.iter().any(|Row(index, _)| *index as usize >= rows_total) {
            return Err(Gap);
        }

        let before = std::mem::take(&mut self.screen.rows);
        let before_offset = self.screen.scrollback.offset;
        let empty: Line = Arc::from([]);
        self.screen.rows = if delta.full {
            vec![empty; rows_total]
        } else if delta.scroll >= 0 {
            let mut rows: Vec<Line> = before.iter().skip(shift).cloned().collect();
            rows.resize(rows_total, empty);
            rows
        } else {
            let mut rows = vec![empty; shift];
            rows.extend(before.iter().take(rows_total - shift).cloned());
            rows
        };
        for Row(index, spans) in &delta.rows {
            self.screen.rows[*index as usize] = spans.clone();
        }

        // Absent fields mean unchanged, so nothing is written back for them.
        if let Some(cursor) = delta.cursor {
            self.screen.cursor = cursor;
        }
        if let Some(fg) = delta.fg {
            self.screen.fg = fg;
        }
        if let Some(bg) = delta.bg {
            self.screen.bg = bg;
        }
        if let Some(accents) = delta.accents {
            self.screen.accents = accents;
        }
        if let Some(cols) = delta.cols {
            self.screen.cols = cols;
        }
        if let Some(scrollback) = delta.scrollback {
            self.screen.scrollback = scrollback;
        }
        if delta.full || delta.history_revision.is_some_and(|r| r != self.screen.history_revision) {
            self.around.clear();
        } else if self.overscan > 0 {
            // Rows leaving the viewport stay, at the numbers they had: the
            // tracker counts on it and does not send them again.
            for (i, row) in before.iter().enumerate() {
                self.around.insert(before_offset + i as u64, row.clone());
            }
        }
        if let Some(revision) = delta.history_revision {
            self.screen.history_revision = revision;
        }
        if let Some(mouse) = delta.mouse {
            self.screen.mouse = mouse;
        }
        self.generation = delta.generation;
        for Around(row, line) in &delta.around {
            self.around.insert(*row, line.clone());
        }
        let (from, to) = self.around_window();
        let viewport = self.screen.scrollback.offset..self.screen.scrollback.offset + self.screen.rows.len() as u64;
        self.around.retain(|row, _| *row >= from && *row < to && !viewport.contains(row));

        // Every row on screen is looked at, not only the ones the delta
        // carries: a scroll moves rows without sending them, and when the
        // scrollback offset stays where it was — the alternate screen, a
        // scroll region: less, vim, an agent's interface — a moved row lands
        // on another absolute number and is different text there. A row
        // that is still the same shared line is passed over on its pointer.
        //
        // Rows that were not on screen before say nothing about what changed:
        // whatever they held was never shown here.
        let offset = self.screen.scrollback.offset;
        let rows = (0..self.screen.rows.len() as u64)
            .map(|index| offset + index)
            .filter(|&absolute| {
                let Some(old) = absolute.checked_sub(before_offset).and_then(|i| before.get(i as usize)) else {
                    return false;
                };
                let new = &self.screen.rows[(absolute - offset) as usize];
                !Arc::ptr_eq(old, new) && old != new
            })
            .collect();
        Ok(Changes { rows })
    }

    /// Absolute rows this copy keeps around its viewport: `from..to`, less
    /// the viewport itself.
    fn around_window(&self) -> (u64, u64) {
        let bar = self.screen.scrollback;
        let n = u64::from(self.overscan);
        let end = bar.offset + self.screen.rows.len() as u64;
        (bar.offset.saturating_sub(n), (end + n).min(bar.total.max(end)))
    }

    /// The row at absolute `row`, on screen or around it; `None` for a row
    /// this copy does not hold.
    pub fn line_at(&self, row: u64) -> Option<&Line> {
        let offset = self.screen.scrollback.offset;
        match row.checked_sub(offset) {
            Some(index) if (index as usize) < self.screen.rows.len() => self.screen.rows.get(index as usize),
            _ => self.around.get(&row),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Around, Scrollbar,
        screen::{ScreenTracker, testing::screen},
        session::SessionId,
    };

    fn at(lines: &[String], offset: u64) -> Arc<Screen> {
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let mut picture = screen(&refs);
        picture.scrollback = Scrollbar { total: offset + lines.len() as u64, offset, len: lines.len() as u64 };
        Arc::new(picture)
    }

    #[test]
    fn a_replica_that_applies_every_delta_ends_up_with_the_daemons_picture() {
        let mut tracker = ScreenTracker::new();
        let mut replica = ScreenReplica::default();
        for step in 0..20 {
            let picture = Arc::new(screen(&["header", &format!("line {step}"), "footer"]));
            if let Some(delta) = tracker.delta(SessionId(1), 1, &picture) {
                replica.apply(&delta).unwrap_or_else(|_| panic!("step {step}"));
            }
            assert_eq!(replica.screen.rows, picture.rows, "step {step}");
        }
    }

    #[test]
    fn a_missed_delta_is_refused_rather_than_applied_out_of_order() {
        let mut tracker = ScreenTracker::new();
        let mut replica = ScreenReplica::default();
        replica.apply(&tracker.delta(SessionId(1), 1, &Arc::new(screen(&["a", "b"]))).unwrap()).unwrap();
        let skipped = tracker.delta(SessionId(1), 1, &Arc::new(screen(&["a", "c"]))).unwrap();
        let next = tracker.delta(SessionId(1), 1, &Arc::new(screen(&["a", "d"]))).unwrap();
        drop(skipped);
        let before = replica.screen.clone();
        assert_eq!(replica.apply(&next), Err(Gap), "a gap must be visible, not papered over");
        assert_eq!(replica.screen, before, "and nothing of it applied");
    }

    #[test]
    fn a_replica_follows_a_scrolling_screen_exactly() {
        let mut tracker = ScreenTracker::new();
        let mut replica = ScreenReplica::default();
        let mut lines: Vec<String> = (0..24).map(|i| format!("line {i}")).collect();
        for step in 24..200 {
            lines.remove(0);
            lines.push(format!("line {step}"));
            let picture = at(&lines, step as u64 - 23);
            if let Some(delta) = tracker.delta(SessionId(1), 1, &picture) {
                replica.apply(&delta).unwrap_or_else(|_| panic!("step {step}"));
            }
            assert_eq!(replica.screen.rows, picture.rows, "step {step}");
        }
    }

    /// The selection used to be dropped on every line printed at the bottom:
    /// rows were compared at the same viewport index, and after a scroll every
    /// index holds another row.
    #[test]
    fn rows_that_only_moved_are_not_changes() {
        let mut tracker = ScreenTracker::new();
        let mut replica = ScreenReplica::default();
        let mut lines: Vec<String> = (0..10).map(|i| format!("line {i}")).collect();
        replica.apply(&tracker.delta(SessionId(1), 1, &at(&lines, 0)).unwrap()).unwrap();

        // Output at the bottom: history grows, everything moves up one row.
        lines.remove(0);
        lines.push("line 10".into());
        let changes = replica.apply(&tracker.delta(SessionId(1), 1, &at(&lines, 1)).unwrap()).unwrap();
        assert!(changes.rows().is_empty(), "{changes:?}");

        // The person scrolls back three rows: nothing at any absolute row changed.
        let back: Vec<String> = (0..10).map(|i| format!("line {i}")).collect();
        let changes = replica.apply(&tracker.delta(SessionId(1), 1, &at(&back, 0)).unwrap()).unwrap();
        assert!(changes.rows().is_empty(), "{changes:?}");

        // A program rewrites a row in place: that one is a change.
        let mut rewritten = back.clone();
        rewritten[4] = "rewritten".into();
        let changes = replica.apply(&tracker.delta(SessionId(1), 1, &at(&rewritten, 0)).unwrap()).unwrap();
        assert_eq!(changes.rows(), &[4]);
        assert!(changes.touches(2, 6) && !changes.touches(5, 9));
    }

    /// A scroll that leaves the scrollback offset where it was — the
    /// alternate screen, a scroll region — moves every row onto another
    /// absolute number: each of them is different text there now.
    #[test]
    fn rows_scrolled_under_an_unchanged_offset_are_changes() {
        let mut tracker = ScreenTracker::new();
        let mut replica = ScreenReplica::default();
        let mut lines: Vec<String> = (0..5).map(|i| format!("line {i}")).collect();
        replica.apply(&tracker.delta(SessionId(1), 1, &at(&lines, 0)).unwrap()).unwrap();

        lines.remove(0);
        lines.push("line 5".into());
        let delta = tracker.delta(SessionId(1), 1, &at(&lines, 0)).unwrap();
        assert_eq!(delta.scroll, 1, "the tracker sends this as a scroll");
        let changes = replica.apply(&delta).unwrap();
        assert_eq!(replica.screen.rows, at(&lines, 0).rows);
        assert_eq!(changes.rows(), &[0, 1, 2, 3, 4]);
    }

    /// A history of `total` lines as the daemon would picture it: `len`
    /// rows from `offset`, and up to `overscan` rows on either side.
    fn window(history: &[String], offset: u64, len: usize, overscan: usize) -> Arc<Screen> {
        let offset = offset as usize;
        let lines: Vec<String> = history[offset..offset + len].to_vec();
        let mut picture = (*at(&lines, offset as u64)).clone();
        picture.scrollback.total = history.len() as u64;
        let above = offset.saturating_sub(overscan)..offset;
        let below = offset + len..(offset + len + overscan).min(history.len());
        picture.above = history[above].iter().map(|l| crate::screen::testing::line(l)).collect();
        picture.below = history[below].iter().map(|l| crate::screen::testing::line(l)).collect();
        Arc::new(picture)
    }

    fn holds_the_window(replica: &ScreenReplica, history: &[String], offset: u64, len: usize, overscan: u64) {
        let from = offset.saturating_sub(overscan);
        let to = (offset + len as u64 + overscan).min(history.len() as u64);
        for row in from..to {
            let line = replica.line_at(row).unwrap_or_else(|| panic!("row {row} of {from}..{to} is missing"));
            assert_eq!(**line, *crate::screen::testing::line(&history[row as usize]), "row {row}");
        }
        assert!(replica.line_at(from.wrapping_sub(1)).is_none() || from == 0);
        assert!(replica.around.len() <= 2 * overscan as usize, "nothing beyond the window is kept");
    }

    /// The rows around the viewport follow it both ways — reading back
    /// through history, and returning — and a step back by one row costs
    /// one row on screen and one around it, not a screen.
    #[test]
    fn rows_around_the_viewport_follow_it_both_ways_one_row_at_a_time() {
        let history: Vec<String> = (0..200).map(|i| format!("line {i}")).collect();
        let (len, overscan) = (10usize, 6u16);
        // The daemon renders for the hungriest client; this one asked for less.
        let daemon = 9usize;
        let mut tracker = ScreenTracker::with_overscan(overscan);
        let mut replica = ScreenReplica { overscan, ..ScreenReplica::default() };
        let mut offset = 190u64;
        replica.apply(&tracker.delta(SessionId(1), 1, &window(&history, offset, len, daemon)).unwrap()).unwrap();
        holds_the_window(&replica, &history, offset, len, overscan as u64);

        for _ in 0..60 {
            offset -= 1;
            let delta = tracker.delta(SessionId(1), 1, &window(&history, offset, len, daemon)).unwrap();
            assert_eq!(delta.scroll, -1, "back through history is a shift down");
            assert_eq!(delta.rows.len(), 1, "the row that came in at the top");
            assert!(delta.around.len() <= 1, "and at most one new row above it");
            replica.apply(&delta).unwrap();
            holds_the_window(&replica, &history, offset, len, overscan as u64);
        }
        for jump in [7u64, 1, 25, 3] {
            offset += jump;
            let delta = tracker.delta(SessionId(1), 1, &window(&history, offset, len, daemon)).unwrap();
            replica.apply(&delta).unwrap();
            holds_the_window(&replica, &history, offset, len, overscan as u64);
        }
    }

    /// A row that changes around the viewport — output under a viewport
    /// scrolled back a little — is sent again; a new numbering starts the
    /// rows over.
    #[test]
    fn rows_around_are_resent_when_they_change_or_the_numbering_does() {
        let mut history: Vec<String> = (0..50).map(|i| format!("line {i}")).collect();
        let mut tracker = ScreenTracker::with_overscan(4);
        let mut replica = ScreenReplica { overscan: 4, ..ScreenReplica::default() };
        replica.apply(&tracker.delta(SessionId(1), 1, &window(&history, 30, 10, 4)).unwrap()).unwrap();

        history[42] = "rewritten below".into();
        let delta = tracker.delta(SessionId(1), 1, &window(&history, 30, 10, 4)).unwrap();
        assert_eq!(delta.around, vec![Around(42, crate::screen::testing::line("rewritten below"))]);
        replica.apply(&delta).unwrap();
        holds_the_window(&replica, &history, 30, 10, 4);

        let mut renumbered = (*window(&history, 30, 10, 4)).clone();
        renumbered.history_revision = 1;
        let delta = tracker.delta(SessionId(1), 1, &Arc::new(renumbered)).unwrap();
        assert_eq!(delta.around.len(), 8, "all of them again");
        replica.apply(&delta).unwrap();
        holds_the_window(&replica, &history, 30, 10, 4);
    }

    /// A client that asked for nothing around the viewport is sent nothing
    /// of it, whatever the daemon renders for others.
    #[test]
    fn no_overscan_no_rows_around() {
        let history: Vec<String> = (0..50).map(|i| format!("line {i}")).collect();
        let mut tracker = ScreenTracker::new();
        let delta = tracker.delta(SessionId(1), 1, &window(&history, 20, 10, 8)).unwrap();
        assert!(delta.around.is_empty());
    }
}
