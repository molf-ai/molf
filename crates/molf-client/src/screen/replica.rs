//! The client's copy of the picture.

use std::{collections::BTreeMap, sync::Arc};

use molf_proto::{Around, Line, Row, Screen, ScreenDelta};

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
        if let Some((fg, bg)) = delta.colours {
            (self.screen.fg, self.screen.bg) = (fg, bg);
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
        // The whole set on the rows this copy holds, when it changed (D330).
        if let Some(marks) = &delta.marks {
            self.screen.marks = marks.clone();
        }
        // And the pictures, likewise (D363).
        if let Some(images) = &delta.images {
            self.screen.images = images.clone();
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
