//! One client's idea of one session's screen, so the next delta can be the
//! difference rather than the picture.

use std::{collections::HashMap, sync::Arc};

use molf_proto::{Around, Line, Mark, Placement, Row, Screen, ScreenDelta, SessionId};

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
    /// The marks on those rows the peer was told (D330).
    known_marks: Vec<Mark>,
    /// And the pictures (D363).
    known_images: Vec<Placement>,
    /// The peer is told its pictures with the next delta whether or not
    /// they differ from what it was told (`owe_images`).
    images_owed: bool,
}

impl ScreenTracker {
    pub fn with_overscan(overscan: u16) -> Self {
        Self { overscan, ..Self::default() }
    }

    /// Forgets what the peer knows. The next delta will be a full screen.
    pub fn reset(&mut self) {
        self.known = None;
        self.known_around.clear();
        self.known_marks.clear();
        self.known_images.clear();
    }

    /// The peer was told a picture is gone, and may have stopped waiting
    /// for one its screen still names: the next delta carries the set as
    /// it is, though nothing in it moved — the daemon's word that these
    /// are the pictures there are.
    pub fn owe_images(&mut self) {
        self.images_owed = true;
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
        // What the peer asked for around its viewport, within what a
        // message carries of the screen as it is now: its size is the
        // pty's, which follows whoever typed last, not this peer's own.
        let overscan = fitting_overscan(screen.cols, screen.rows.len(), self.overscan);
        for (row, line) in screen.around_for(overscan) {
            let held = if numbering_kept { self.known_around.get(&row).or_else(|| on_screen(row)) } else { None };
            if held.is_none_or(|held| !same(held, line)) {
                around.push(Around(row, line.clone()));
            }
            known_around.insert(row, line.clone());
        }
        let cursor_moved = known.is_none_or(|k| k.cursor != screen.cursor);
        let colours_moved = known.is_none_or(|k| (k.fg, k.bg) != (screen.fg, screen.bg));
        let scrollback_moved = known.is_none_or(|k| k.scrollback != screen.scrollback);
        let history_moved = known.is_none_or(|k| k.history_revision != screen.history_revision);
        let mouse_moved = known.is_none_or(|k| k.mouse != screen.mouse);
        // The marks on the rows the peer holds: few, so sent whole when
        // any of them differs.
        let (first, last) = held_rows(screen, overscan);
        let marks: Vec<Mark> =
            screen.marks.iter().filter(|Mark(row, _)| (first..last).contains(row)).copied().collect();
        let marks_moved = known.is_none() || full || marks != self.known_marks;
        // The pictures any of whose rows the peer holds, by the same rule:
        // few, in the order the session gave them, sent whole when the set
        // differs. A picture that only scrolled keeps its absolute row and
        // is not news.
        let images: Vec<Placement> = screen.images.iter().filter(|image| image.on_rows(first, last)).copied().collect();
        let images_moved = known.is_none() || full || self.images_owed || images != self.known_images;
        self.known_around = known_around;
        if indices.is_empty()
            && around.is_empty()
            && scroll == 0
            && !cursor_moved
            && !colours_moved
            && !scrollback_moved
            && !history_moved
            && !mouse_moved
            && !marks_moved
            && !images_moved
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
            colours: (colours_moved || full).then_some((screen.fg, screen.bg)),
            scrollback: (scrollback_moved || full).then_some(screen.scrollback),
            history_revision: (history_moved || full).then_some(screen.history_revision),
            mouse: (mouse_moved || full).then_some(screen.mouse),
            marks: marks_moved.then(|| marks.clone()),
            images: images_moved.then(|| images.clone()),
        };
        self.known_marks = marks;
        self.known_images = images;
        self.images_owed = false;
        self.known = Some(screen.clone());
        Some(delta)
    }
}

/// What a cell is planned to cost on the wire at the worst, in bytes.
/// Its own run with its own two colours, attributes and a character of
/// three bytes measures 35 in JSON, the larger of the two encodings
/// (`a_cell_at_its_worst_is_within_what_is_planned_for`); this is nearly
/// twice that. Not a bound: a run may also carry a link or a long
/// cluster, which is why a screen that does not fit a message after all
/// is dealt with too (`Attachment::not_sent`).
pub(crate) const CELL_BYTES: usize = 64;

/// The most cells a peer may be sent at once — a screen and the rows
/// asked for around it — so that a full screen fits the largest message.
pub(crate) const MOST_CELLS: usize = molf_proto::MAX_MESSAGE / CELL_BYTES;

/// The rows around a screen of `cols` by `rows` that a peer may be sent:
/// what it asked for, and no more than leaves the whole within
/// [`MOST_CELLS`]. Not also "no more than the screen is tall": the screen
/// is the pty's, and a showing taller than it keeps a showing's worth
/// around (`ScreenReplica::around_window`) — sent fewer, it would hold
/// rows the daemon no longer keeps up to date. Real showings are far inside
/// it: a 4K display in a small font is 550 by 150, with its rows around
/// two fifths of it. One that is not gets fewer rows around it
/// than it asked for, and finds rows missing sooner when scrolled fast,
/// as it does on a slow link.
pub(crate) fn fitting_overscan(cols: u16, rows: usize, overscan: u16) -> u16 {
    let room = (MOST_CELLS / usize::from(cols.max(1))).saturating_sub(rows) / 2;
    usize::from(overscan).min(room) as u16
}

/// The absolute rows a peer with `overscan` holds: the viewport and that
/// many on either side.
fn held_rows(screen: &Screen, overscan: u16) -> (u64, u64) {
    let offset = screen.scrollback.offset;
    let n = u64::from(overscan);
    (offset.saturating_sub(n), offset + screen.rows.len() as u64 + n)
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
    use molf_client::ScreenReplica;
    use molf_proto::{Cells, Span};

    use molf_client::screen::testing::screen;

    use super::*;

    fn delta(tracker: &mut ScreenTracker, lines: &[&str]) -> Option<ScreenDelta> {
        tracker.delta(SessionId(1), 1, &Arc::new(screen(lines)))
    }

    /// D330: a mark goes to a client once, with the rows it holds; a mark
    /// off those rows stays home, and one that goes is told by a set
    /// without it.
    #[test]
    fn marks_are_told_once_and_only_on_rows_the_client_holds() {
        use molf_proto::MarkKind;
        let mut tracker = ScreenTracker::default();
        let mut replica = ScreenReplica::default();
        let mut picture = screen(&["$ ls", "", "$"]);
        let restored = Mark(1, MarkKind::Restored { written: Some(60) });
        picture.marks = vec![restored, Mark(40, MarkKind::Restored { written: None })];
        let first = tracker.delta(SessionId(1), 1, &Arc::new(picture.clone())).unwrap();
        assert_eq!(first.marks, Some(vec![restored]), "only the one on a row the client holds");
        replica.apply(&first).unwrap();
        assert_eq!(replica.screen.marks, [restored]);

        assert!(tracker.delta(SessionId(1), 1, &Arc::new(picture.clone())).is_none(), "nothing new");

        picture.marks.clear();
        let gone = tracker.delta(SessionId(1), 1, &Arc::new(picture)).unwrap();
        assert_eq!(gone.marks, Some(Vec::new()));
        replica.apply(&gone).unwrap();
        assert!(replica.screen.marks.is_empty());
    }

    /// D363: the pictures go to a client as the marks do — the whole set,
    /// once, and only those any of whose rows it holds. Output that
    /// scrolls a picture up changes no absolute row and is not news; a
    /// picture that leaves the rows held is told by a set without it.
    #[test]
    fn pictures_are_told_once_and_only_on_rows_the_client_holds() {
        use molf_proto::{CellPixels, Placement, Scrollbar};
        let placed = |image: u64, row: i64, rows: u32| Placement {
            image,
            row,
            col: 0,
            cols: 4,
            rows,
            offset: (0, 0),
            size: (40, 20 * rows),
            source: (0, 0, 8, 8),
            z: 0,
            cell: CellPixels(10, 20),
        };
        let mut tracker = ScreenTracker::with_overscan(2);
        let mut replica = ScreenReplica { overscan: 2, ..ScreenReplica::default() };
        // Three rows on view from row 10, two held on either side: 8..15.
        let mut picture = screen(&["a", "b", "c"]);
        picture.scrollback = Scrollbar { total: 40, offset: 10, len: 3 };
        let on_view = placed(1, 11, 1);
        // Its top is above what is held; its last row is the first held.
        let reaching_in = placed(2, 5, 4);
        let (above, below) = (placed(3, 4, 4), placed(4, 15, 2));
        picture.images = vec![reaching_in, on_view, above, below];
        let first = tracker.delta(SessionId(1), 1, &Arc::new(picture.clone())).unwrap();
        assert_eq!(first.images, Some(vec![reaching_in, on_view]), "in the order given, those it holds a row of");
        replica.apply(&first).unwrap();
        assert_eq!(replica.screen.images, [reaching_in, on_view]);

        assert!(tracker.delta(SessionId(1), 1, &Arc::new(picture.clone())).is_none(), "nothing new");

        // A line of output: the viewport moves down one row, the pictures
        // stay on their rows — and one of them is no longer held.
        picture.scrollback = Scrollbar { total: 41, offset: 11, len: 3 };
        picture.rows = vec![picture.rows[1].clone(), picture.rows[2].clone(), molf_client::screen::testing::line("d")];
        let scrolled = tracker.delta(SessionId(1), 1, &Arc::new(picture.clone())).unwrap();
        assert_eq!(scrolled.images, Some(vec![on_view, below]), "the set as it is on the rows held now");
        replica.apply(&scrolled).unwrap();

        picture.images.retain(|image| image.image != 1);
        let gone = tracker.delta(SessionId(1), 1, &Arc::new(picture)).unwrap();
        assert_eq!(gone.images, Some(vec![below]));
        assert!(gone.rows.is_empty(), "and nothing else");
        replica.apply(&gone).unwrap();
        assert_eq!(replica.screen.images, [below]);

        // Told that a picture is gone, the client is owed the set once
        // more, as it is — and once only.
        let picture = Arc::new(screen(&["a"]));
        tracker.delta(SessionId(1), 1, &picture);
        assert!(tracker.delta(SessionId(1), 1, &picture).is_none());
        tracker.owe_images();
        let owed = tracker.delta(SessionId(1), 1, &picture).expect("a delta for the set alone");
        assert_eq!(owed.images, Some(Vec::new()));
        assert!(owed.rows.is_empty());
        assert!(tracker.delta(SessionId(1), 1, &picture).is_none());
    }

    #[test]
    fn a_new_row_address_space_is_sent_even_when_cells_are_identical() {
        let mut tracker = ScreenTracker::default();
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
        let mut tracker = ScreenTracker::default();
        let first = delta(&mut tracker, &["one", "two", "three"]).unwrap();
        assert!(first.full);
        assert_eq!(first.rows.len(), 3);
        assert_eq!(first.cols, Some(80), "the grid's width, not the longest row's");

        let second = delta(&mut tracker, &["one", "CHANGED", "three"]).unwrap();
        assert!(!second.full);
        assert_eq!(second.rows.len(), 1, "only the row that moved");
        assert_eq!(second.rows[0].0, 1);
    }

    /// A row whose text stays and whose link changes — an OSC 8 link put
    /// over printed text — is a changed row, and the client's replica ends
    /// up with the link.
    #[test]
    fn a_row_where_only_the_link_changed_travels_in_the_delta() {
        let mut tracker = ScreenTracker::default();
        let mut replica = ScreenReplica::default();
        let mut picture = screen(&["see docs", "below"]);
        replica.apply(&tracker.delta(SessionId(1), 1, &Arc::new(picture.clone())).unwrap()).unwrap();
        picture.rows[0] = Arc::from(vec![Span { link: Some("https://example.com".into()), ..Span::plain("see docs") }]);
        let delta = tracker.delta(SessionId(1), 1, &Arc::new(picture)).expect("a link is news");
        assert_eq!(delta.rows.len(), 1, "that row alone");
        assert_eq!(delta.rows[0].0, 0);
        replica.apply(&delta).unwrap();
        assert_eq!(replica.screen.rows[0][0].link.as_deref(), Some("https://example.com"));
    }

    #[test]
    fn an_idle_session_produces_nothing() {
        let mut tracker = ScreenTracker::default();
        let picture = Arc::new(screen(&["prompt$ "]));
        tracker.delta(SessionId(1), 1, &picture).unwrap();
        assert!(tracker.delta(SessionId(1), 1, &picture).is_none());
    }

    /// A program turning the mouse on changes no cell — Claude Code does it
    /// on a screen it has already drawn — and is still news.
    #[test]
    fn a_mouse_mode_alone_is_a_delta_and_a_replica_keeps_it() {
        let mut tracker = ScreenTracker::default();
        let mut replica = ScreenReplica::default();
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
        let mut tracker = ScreenTracker::default();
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
        let mut tracker = ScreenTracker::default();
        delta(&mut tracker, &["a", "b", "c"]).unwrap();
        let after = delta(&mut tracker, &["a", "b"]).unwrap();
        assert!(after.full);
    }

    #[test]
    fn geometry_goes_to_every_client_and_costs_no_copy() {
        let mut picture = screen(&["x"]);
        picture.rows[0] = Arc::from(vec![Span { text: "日本".into(), cells: Cells::Wide, ..Span::default() }]);
        let picture = Arc::new(picture);
        let sent = ScreenTracker::default().delta(SessionId(1), 1, &picture).unwrap();
        assert_eq!(sent.rows[0].1[0].cells, Cells::Wide);
        assert!(Arc::ptr_eq(&sent.rows[0].1, &picture.rows[0]), "nothing to strip, nothing copied");
    }

    /// Timing, not a check (A6, item 9 of the review): run with
    /// `cargo test -p molf-server --lib --release -- --ignored --nocapture bench`.
    #[test]
    #[ignore]
    fn bench_delta_of_a_scrolling_screen() {
        use molf_client::screen::testing::line;
        let rows = 40;
        let wide = |n: usize| -> Line {
            (0..12)
                .map(|w| Span {
                    text: format!("w{n:05}x{w:03} "),
                    fg: Some(molf_proto::Colour::Ansi(w as u8)),
                    ..Span::default()
                })
                .collect()
        };
        let mut picture = screen(&[""; 40]);
        picture.rows = (0..rows).map(wide).collect();
        let mut tracker = ScreenTracker::default();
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

/// The tracker's diffs applied by a client's replica: the two ends of the
/// screen's wire, tested together here because the daemon is where both
/// are at hand.
#[cfg(test)]
mod round_trip {
    use std::sync::Arc;

    use molf_client::{Gap, ScreenReplica};
    use molf_proto::{Around, Encoding, Screen, Scrollbar, ServerMessage, SessionId, Span, Update};

    use molf_client::screen::testing::{line, screen};

    use super::ScreenTracker;

    fn at(lines: &[String], offset: u64) -> Arc<Screen> {
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let mut picture = screen(&refs);
        picture.scrollback = Scrollbar { total: offset + lines.len() as u64, offset, len: lines.len() as u64 };
        Arc::new(picture)
    }

    #[test]
    fn a_replica_that_applies_every_delta_ends_up_with_the_daemons_picture() {
        let mut tracker = ScreenTracker::default();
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
        let mut tracker = ScreenTracker::default();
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
        let mut tracker = ScreenTracker::default();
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

    /// A selection must outlive a line printed at the bottom. Rows compared
    /// at the same viewport index would all differ, since after a scroll
    /// every index holds another row; they are compared by absolute row.
    #[test]
    fn rows_that_only_moved_are_not_changes() {
        let mut tracker = ScreenTracker::default();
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
        let mut tracker = ScreenTracker::default();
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
        picture.above = history[above].iter().map(|l| line(l)).collect();
        picture.below = history[below].iter().map(|l| line(l)).collect();
        Arc::new(picture)
    }

    fn holds_the_window(replica: &ScreenReplica, history: &[String], offset: u64, len: usize, overscan: u64) {
        let from = offset.saturating_sub(overscan);
        let to = (offset + len as u64 + overscan).min(history.len() as u64);
        for row in from..to {
            let kept = replica.line_at(row).unwrap_or_else(|| panic!("row {row} of {from}..{to} is missing"));
            assert_eq!(**kept, *line(&history[row as usize]), "row {row}");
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
        assert_eq!(delta.around, vec![Around(42, line("rewritten below"))]);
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
        let mut tracker = ScreenTracker::default();
        let delta = tracker.delta(SessionId(1), 1, &window(&history, 20, 10, 8)).unwrap();
        assert!(delta.around.is_empty());
    }

    /// Timing, not a check: what the window's connection thread pays per
    /// screen it reads. `cargo test -p molf-server --lib --release --
    /// --ignored --nocapture bench_decode`. Here rather than in `molf-proto`
    /// because the whole delta is the tracker's.
    #[test]
    #[ignore]
    fn bench_decode_of_a_whole_screen() {
        let mut picture = screen(&[""; 40]);
        picture.cols = 120;
        picture.rows = (0..40)
            .map(|n| {
                (0..12)
                    .map(|w| Span {
                        text: format!("w{n:05}x{w:03} "),
                        fg: Some(molf_proto::Colour::Ansi(w as u8)),
                        ..Span::default()
                    })
                    .collect()
            })
            .collect();
        let delta = ScreenTracker::default().delta(SessionId(1), 1, &Arc::new(picture)).unwrap();
        let message = ServerMessage::Update(Update::Screen { delta });
        for encoding in [Encoding::MessagePack, Encoding::Json] {
            let bytes = encoding.encode(&message).unwrap();
            let runs = 5000;
            let started = std::time::Instant::now();
            for _ in 0..runs {
                std::hint::black_box(encoding.decode::<ServerMessage>(&bytes).unwrap());
            }
            eprintln!(
                "{} decode of a 120x40 screen ({} bytes): {:?} each",
                encoding.name(),
                bytes.len(),
                started.elapsed() / runs
            );
        }
    }
}

#[cfg(test)]
mod budget_tests {
    use molf_client::screen::testing::screen;
    use molf_proto::{Cells, Span};

    use super::*;

    /// A screen at its worst that is planned for — every cell a run of its
    /// own, with its own colours — costs no more a cell than the budget
    /// takes it to, in either encoding. If the wire grows, this says so.
    #[test]
    fn a_cell_at_its_worst_is_within_what_is_planned_for() {
        use molf_proto::{Colour, Encoding, ServerMessage, Update};
        let (cols, rows) = (200usize, 50usize);
        let line = |row: usize| -> molf_proto::Line {
            (0..cols)
                .map(|col| Span {
                    text: "\u{20ac}".into(),
                    fg: Some(Colour::Rgb(0xabcdef - (row * cols + col) as u32)),
                    bg: Some(Colour::Rgb(0x123456 + (row * cols + col) as u32)),
                    attrs: 0xff,
                    link: None,
                    cells: Cells::Narrow,
                })
                .collect()
        };
        let mut worst = screen(&[]);
        worst.cols = cols as u16;
        worst.rows = (0..rows).map(line).collect();
        let delta = ScreenTracker::default().delta(SessionId(u64::MAX), u32::MAX, &Arc::new(worst)).unwrap();
        let message = ServerMessage::Update(Update::Screen { delta });
        for encoding in [Encoding::Json, Encoding::MessagePack] {
            let a_cell = encoding.encode(&message).unwrap().len() as f64 / (cols * rows) as f64;
            assert!(a_cell <= CELL_BYTES as f64, "{encoding:?}: {a_cell:.1} bytes a cell");
            assert!(a_cell * 2.0 > CELL_BYTES as f64 || encoding == Encoding::MessagePack, "{encoding:?}: {a_cell:.1}");
        }
    }

    /// Whatever screen there is and whatever was asked for around it, the
    /// whole stays within the cells a message carries — the screen being
    /// the pty's, which another showing may have made larger than this
    /// one's own; and what real windows ask for is untouched.
    #[test]
    fn the_rows_around_a_screen_fit_a_message_with_it() {
        for (cols, rows, asked) in [(1500u16, 436usize, 50u16), (1500, 436, u16::MAX), (20, 500, 500), (200, 50, 5000)]
        {
            let around = usize::from(fitting_overscan(cols, rows, asked));
            assert!(usize::from(cols) * (rows + 2 * around) <= MOST_CELLS.max(usize::from(cols) * rows));
        }
        for (cols, rows) in [(80u16, 24usize), (550, 150)] {
            assert_eq!(usize::from(fitting_overscan(cols, rows, rows as u16)), rows, "{cols}x{rows}");
        }
        // A showing taller than the pty it looks at keeps its own height
        // around, and is sent that.
        assert_eq!(fitting_overscan(80, 24, 60), 60);
    }
}
