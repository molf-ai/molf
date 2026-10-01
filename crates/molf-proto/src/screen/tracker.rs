//! One client's idea of one session's screen, so the next delta can be the
//! difference rather than the picture.

use std::{collections::HashMap, sync::Arc};

use super::{Around, Line, Row, Screen, ScreenDelta};
use crate::session::SessionId;

/// One of these per attachment, not per session: two clients of the same
/// session are at different generations, and a phone that just woke up must
/// not force a full screen on the laptop that never left.
#[derive(Debug, Default)]
pub struct ScreenTracker {
    /// What the peer holds, shared with whoever published it: keeping it
    /// costs a reference, not a copy of the screen per client per delta.
    known: Option<Arc<Screen>>,
    generation: u64,
    /// Rows the peer wants beyond each edge of the viewport.
    overscan: u16,
    /// The rows around the viewport the peer holds, by absolute row.
    known_around: HashMap<u64, Line>,
}

impl ScreenTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_overscan(overscan: u16) -> Self {
        Self { overscan, ..Self::default() }
    }

    /// Forgets what the peer knows. The next delta will be a full screen.
    pub fn reset(&mut self) {
        self.known = None;
        self.known_around.clear();
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Produces the update to send, or `None` when nothing changed at all —
    /// which is the common case once a shell is sitting at a prompt, and the
    /// reason an idle session costs nothing on the wire.
    pub fn delta(&mut self, session: SessionId, incarnation: u32, screen: &Arc<Screen>) -> Option<ScreenDelta> {
        let rows_total = screen.rows.len() as u16;

        let (indices, full, scroll) = match &self.known {
            // Nothing known, or the geometry moved under us: the cheapest
            // correct answer is the whole thing, and geometry moves rarely.
            None => ((0..screen.rows.len()).collect(), true, 0),
            Some(known) if known.rows.len() != screen.rows.len() || known.cols != screen.cols => {
                ((0..screen.rows.len()).collect(), true, 0)
            }
            Some(known) => {
                let scroll = best_scroll(&known.rows, &screen.rows);
                (changed_rows(&known.rows, &screen.rows, scroll), false, scroll)
            }
        };

        let known = self.known.as_deref();
        // A full screen or a new row numbering and the peer starts its rows
        // around the viewport over (the replica's rule); otherwise it gets
        // those it lacks or holds different. What it held on screen it
        // keeps by absolute row as the viewport leaves it, so a row that
        // scrolled off an edge is not sent back to it.
        let numbering_kept = !full && known.is_some_and(|k| k.history_revision == screen.history_revision);
        let on_screen = |row: u64| {
            let known = known?;
            let index = usize::try_from(row.checked_sub(known.scrollback.offset)?).ok()?;
            known.rows.get(index)
        };
        let mut around = Vec::new();
        let mut known_around = HashMap::new();
        for (row, line) in screen.around_for(self.overscan) {
            let held = if numbering_kept { self.known_around.get(&row).or_else(|| on_screen(row)) } else { None };
            if held.is_none_or(|held| !same(held, line)) {
                around.push(Around(row, line.clone()));
            }
            known_around.insert(row, line.clone());
        }
        let cursor_moved = known.is_none_or(|k| k.cursor != screen.cursor);
        let colours_moved = known.is_none_or(|k| (k.fg, k.bg) != (screen.fg, screen.bg));
        let accents_moved = known.is_none_or(|k| k.accents != screen.accents);
        let scrollback_moved = known.is_none_or(|k| k.scrollback != screen.scrollback);
        let history_moved = known.is_none_or(|k| k.history_revision != screen.history_revision);
        let mouse_moved = known.is_none_or(|k| k.mouse != screen.mouse);
        self.known_around = known_around;
        if indices.is_empty()
            && around.is_empty()
            && scroll == 0
            && !cursor_moved
            && !colours_moved
            && !accents_moved
            && !scrollback_moved
            && !history_moved
            && !mouse_moved
        {
            return None;
        }

        self.generation += 1;
        let rows = indices.into_iter().map(|index| Row(index as u16, screen.rows[index].clone())).collect();
        let delta = ScreenDelta {
            session,
            incarnation,
            generation: self.generation,
            cols: full.then_some(screen.cols),
            rows_total: full.then_some(rows_total),
            full,
            scroll,
            rows,
            around,
            cursor: (cursor_moved || full).then_some(screen.cursor),
            fg: (colours_moved || full).then_some(screen.fg),
            bg: (colours_moved || full).then_some(screen.bg),
            accents: (accents_moved || full).then_some(screen.accents),
            scrollback: (scrollback_moved || full).then_some(screen.scrollback),
            history_revision: (history_moved || full).then_some(screen.history_revision),
            mouse: (mouse_moved || full).then_some(screen.mouse),
        };
        self.known = Some(screen.clone());
        Some(delta)
    }
}

/// Rows are shared between screens that did not change them
/// ([`Screen::share_rows_with`]), so most comparisons end at the pointer.
fn same(a: &Line, b: &Line) -> bool {
    Arc::ptr_eq(a, b) || a == b
}

/// Rows that differ once the old screen is shifted up by `scroll` (down, if
/// negative).
fn changed_rows(known: &[Line], new: &[Line], scroll: i16) -> Vec<usize> {
    (0..new.len())
        .filter(|&i| match shifted(known, i, scroll) {
            Some(before) => !same(before, &new[i]),
            // Shifted in from beyond an edge: nothing was there to compare
            // against.
            None => true,
        })
        .collect()
}

/// What stands at row `i` of the new screen once the old one is shifted.
fn shifted(known: &[Line], i: usize, scroll: i16) -> Option<&Line> {
    let from = i as isize + scroll as isize;
    usize::try_from(from).ok().and_then(|from| known.get(from))
}

/// How far the picture moved, judged by which shift explains the new screen
/// with the fewest rows left over.
///
/// Only a shift that puts some old row at the new top is tried upward, and
/// one that puts the old top at some new row downward: whatever else
/// happened, the edge row of a scrolled screen came from somewhere, and a
/// comparison of one row rules out nearly every candidate. A scroll of `n`
/// costs at least `n` rows — the ones that came in at the edge — so a
/// candidate that already achieves that is as good as it gets and the search
/// stops. Hashing every row to compare numbers instead was measured and lost:
/// at forty rows the hashing costs more than the comparisons it saves, which
/// mostly end at the first span's first byte.
///
/// Downward is reading back through history: without it every row of a
/// swipe up was sent whole, a screen per step.
fn best_scroll(known: &[Line], new: &[Line]) -> i16 {
    let len = known.len();
    if len != new.len() || len < 2 {
        return 0;
    }
    let cost = |shift: i16| (0..len).filter(|&i| shifted(known, i, shift).is_none_or(|k| !same(k, &new[i]))).count();
    let mut best = 0i16;
    let mut best_cost = cost(0);
    if best_cost == 0 {
        return 0;
    }
    let len = len.min(i16::MAX as usize);
    let up = (1..len).filter(|&shift| same(&known[shift], &new[0])).map(|shift| shift as i16);
    let down = (1..len).filter(|&shift| same(&known[0], &new[shift])).map(|shift| -(shift as i16));
    for shift in up.chain(down) {
        let cost = cost(shift);
        if cost < best_cost {
            best = shift;
            best_cost = cost;
            // A shift can never explain more than it costs, so `cost ==
            // |shift|` is a perfect scroll and nothing better exists.
            if cost <= shift.unsigned_abs() as usize {
                break;
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Span;
    use crate::screen::{Cells, ScreenReplica, testing::screen};

    fn delta(tracker: &mut ScreenTracker, lines: &[&str]) -> Option<ScreenDelta> {
        tracker.delta(SessionId(1), 1, &Arc::new(screen(lines)))
    }

    #[test]
    fn a_new_row_address_space_is_sent_even_when_cells_are_identical() {
        let mut tracker = ScreenTracker::new();
        let mut picture = screen(&["unchanged"]);
        picture.history_revision = 3;
        let mut replica = ScreenReplica::default();
        replica.apply(&tracker.delta(SessionId(1), 1, &Arc::new(picture.clone())).unwrap()).unwrap();
        assert_eq!(replica.screen.history_revision, 3);
        picture.history_revision = 4;
        let picture = Arc::new(picture);
        let delta = tracker.delta(SessionId(1), 1, &picture).unwrap();
        assert!(delta.rows.is_empty());
        assert_eq!(delta.history_revision, Some(4));
        replica.apply(&delta).unwrap();
        assert_eq!(replica.screen.history_revision, 4);
        assert!(tracker.delta(SessionId(1), 1, &picture).is_none());
    }

    #[test]
    fn the_first_delta_is_the_whole_screen_and_the_next_is_only_what_moved() {
        let mut tracker = ScreenTracker::new();
        let first = delta(&mut tracker, &["one", "two", "three"]).unwrap();
        assert!(first.full);
        assert_eq!(first.rows.len(), 3);
        assert_eq!(first.cols, Some(80), "the grid's width, not the longest row's");

        let second = delta(&mut tracker, &["one", "CHANGED", "three"]).unwrap();
        assert!(!second.full);
        assert_eq!(second.rows.len(), 1, "only the row that moved");
        assert_eq!(second.rows[0].0, 1);
    }

    #[test]
    fn an_idle_session_produces_nothing() {
        let mut tracker = ScreenTracker::new();
        let picture = Arc::new(screen(&["prompt$ "]));
        tracker.delta(SessionId(1), 1, &picture).unwrap();
        assert!(tracker.delta(SessionId(1), 1, &picture).is_none());
    }

    /// A program turning the mouse on changes no cell — Claude Code does it
    /// on a screen it has already drawn — and is still news.
    #[test]
    fn a_mouse_mode_alone_is_a_delta_and_a_replica_keeps_it() {
        let mut tracker = ScreenTracker::new();
        let mut replica = super::super::ScreenReplica::default();
        let mut picture = screen(&["prompt$ "]);
        replica.apply(&tracker.delta(SessionId(1), 1, &Arc::new(picture.clone())).unwrap()).unwrap();
        assert!(!replica.screen.mouse);

        picture.mouse = true;
        let on = tracker.delta(SessionId(1), 1, &Arc::new(picture)).unwrap();
        assert!(on.rows.is_empty() && !on.full);
        replica.apply(&on).unwrap();
        assert!(replica.screen.mouse);
    }

    /// The measurement that forced `scroll` into the protocol: a terminal that
    /// prints one line moves every row, so a row-level diff sends the whole
    /// screen for one line of output.
    #[test]
    fn one_printed_line_costs_one_row_not_a_screen() {
        let mut tracker = ScreenTracker::new();
        let before: Vec<String> = (0..40).map(|i| format!("line {i}")).collect();
        let refs: Vec<&str> = before.iter().map(String::as_str).collect();
        delta(&mut tracker, &refs).unwrap();

        let after: Vec<String> = (1..41).map(|i| format!("line {i}")).collect();
        let refs: Vec<&str> = after.iter().map(String::as_str).collect();
        let delta = delta(&mut tracker, &refs).unwrap();
        assert_eq!(delta.scroll, 1);
        assert_eq!(delta.rows.len(), 1, "only the row that came in from below");
    }

    #[test]
    fn a_resize_falls_back_to_a_full_screen() {
        let mut tracker = ScreenTracker::new();
        delta(&mut tracker, &["a", "b", "c"]).unwrap();
        let after = delta(&mut tracker, &["a", "b"]).unwrap();
        assert!(after.full);
    }

    #[test]
    fn geometry_goes_to_every_client_and_costs_no_copy() {
        let mut picture = screen(&["x"]);
        picture.rows[0] = Arc::from(vec![Span { text: "日本".into(), cells: Cells::Wide, ..Span::default() }]);
        let picture = Arc::new(picture);
        let sent = ScreenTracker::new().delta(SessionId(1), 1, &picture).unwrap();
        assert_eq!(sent.rows[0].1[0].cells, Cells::Wide);
        assert!(Arc::ptr_eq(&sent.rows[0].1, &picture.rows[0]), "nothing to strip, nothing copied");
    }

    /// Timing, not a check (A6, item 9 of the review): run with
    /// `cargo test -p molf-proto --release -- --ignored --nocapture bench`.
    #[test]
    #[ignore]
    fn bench_delta_of_a_scrolling_screen() {
        use crate::screen::testing::line;
        let rows = 40;
        let wide = |n: usize| -> Line {
            (0..12).map(|w| Span { text: format!("w{n:05}x{w:03} "), fg: Some(w as u32), ..Span::default() }).collect()
        };
        let mut picture = screen(&[""; 40]);
        picture.rows = (0..rows).map(wide).collect();
        let mut tracker = ScreenTracker::new();
        tracker.delta(SessionId(1), 1, &Arc::new(picture.clone())).unwrap();
        let runs = 2000;
        let started = std::time::Instant::now();
        for step in 0..runs {
            picture.rows.remove(0);
            picture.rows.push(wide(rows + step));
            // Every fifth frame the whole screen is new: a full-screen program
            // redrawing, where no shift explains anything.
            if step % 5 == 0 {
                picture.rows = (0..rows).map(|i| line(&format!("redraw {step} {i}"))).collect();
            }
            std::hint::black_box(tracker.delta(SessionId(1), 1, &Arc::new(picture.clone())));
        }
        eprintln!("tracker delta, 40 rows: {:?} each", started.elapsed() / runs as u32);

        // The alternative that was not taken: a hash of every row per delta.
        use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
        let started = std::time::Instant::now();
        for _ in 0..runs {
            for row in &picture.rows {
                std::hint::black_box(BuildHasherDefault::<DefaultHasher>::default().hash_one(&**row));
            }
        }
        eprintln!("hashing 40 rows: {:?} each", started.elapsed() / runs as u32);

        // The worst case for the search: every row alike, the last one new.
        let same: Line = Arc::from(vec![Span::plain("=".repeat(120))]);
        let mut flat = screen(&[""; 40]);
        flat.rows = vec![same.clone(); 40];
        tracker.reset();
        tracker.delta(SessionId(1), 1, &Arc::new(flat.clone())).unwrap();
        let started = std::time::Instant::now();
        for step in 0..runs {
            flat.rows[39] = line(&format!("step {step}"));
            // Fresh allocations, as a new frame from the engine has.
            flat.rows[..39].iter_mut().for_each(|row| *row = Arc::from(row.to_vec()));
            std::hint::black_box(tracker.delta(SessionId(1), 1, &Arc::new(flat.clone())));
        }
        eprintln!("tracker delta, 40 equal rows: {:?} each", started.elapsed() / runs as u32);
    }
}
