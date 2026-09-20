//! The screen on the wire, and the only thing that is allowed to be frequent.
//!
//! The daemon owns the single terminal engine. What a client holds is a copy of
//! the picture, updated by the rows that changed. This is the mosh arrangement,
//! and the reason for it is not elegance: a client that has fallen behind wants
//! the *latest* screen, never the intermediate ones. A build that printed forty
//! thousand lines collapses into the handful of rows that survived on screen,
//! and nothing has to be dropped, marked as a gap, or explained to the user.
//!
//! The types here are positional tuples rather than named structs. A row of a
//! terminal is not a place where fields get added over time, and this is the
//! message that goes out sixty times a second.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::session::SessionId;

/// A run of cells that share colours: text, foreground, background.
///
/// `0xRRGGBB`, and `None` for "the screen default" — the default travels once
/// per delta instead of once per run, which on a plain shell prompt is most of
/// the row.
///
/// Then the attribute bits ([`attrs`]) and the OSC 8 address the run belongs
/// to, which only a client that named `screen.links` ever sees (T9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Span(pub String, pub Option<u32>, pub Option<u32>, pub u8, pub Option<String>);

/// Attribute bits of a [`Span`]. Inverse video is not here: the engine has
/// already swapped the colours by the time a span exists.
pub mod attrs {
    pub const BOLD: u8 = 1;
    pub const ITALIC: u8 = 2;
    pub const UNDERLINE: u8 = 4;
    pub const STRIKETHROUGH: u8 = 8;
    pub const FAINT: u8 = 16;
}

impl Span {
    pub fn plain(text: impl Into<String>) -> Self {
        Self(text.into(), None, None, 0, None)
    }

    pub fn text(&self) -> &str {
        &self.0
    }

    pub fn link(&self) -> Option<&str> {
        self.4.as_deref()
    }
}

/// One changed row: its index in the viewport, and what it now contains.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Row(pub u16, pub Vec<Span>);

/// The whole picture, as the daemon currently sees it. Never sent as such —
/// it is what deltas are computed from, and what a full delta carries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Screen {
    pub rows: Vec<Vec<Span>>,
    pub cursor: Option<(u16, u16)>,
    /// What the program asked for with DECSCUSR (T13): 0 — nothing, the
    /// window's own setting applies; 1 block, 2 bar, 3 underline.
    pub cursor_shape: u8,
    pub cursor_blink: bool,
    pub fg: u32,
    pub bg: u32,
    pub scrollback: crate::Scrollbar,
    pub history_revision: u64,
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ScreenDelta {
    pub session: SessionId,
    /// Which process drew this. A screen of the shell that was here before a
    /// restart must not be painted over the new one.
    #[serde(default)]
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
    /// Rows the viewport moved up before these rows were applied.
    ///
    /// Without this a scrolling terminal sends its whole screen on every line
    /// it prints, because every row did in fact change — this was measured on
    /// the first run and it made a forty-line trickle cost more than the raw
    /// bytes would have. The client shifts what it holds and then applies the
    /// rows below, which is the same trick a terminal plays on its own display.
    /// Only sent to a client that asked for `screen.scroll`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub scroll: u16,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<Row>,
    /// Absent means the cursor did not change. `[]` means it is hidden;
    /// otherwise `[x, y, shape, blink]` with the shape numbered as in
    /// [`Screen::cursor_shape`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<Vec<u16>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fg: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg: Option<u32>,
    /// Where the viewport sits now. Sent only when it moved, which on a
    /// session nobody is scrolling is never.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scrollback: Option<crate::Scrollbar>,
    /// Address-space revision captured with the cells, for selection reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_revision: Option<u64>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn is_zero(value: &u16) -> bool {
    *value == 0
}

fn wire_cursor(screen: &Screen) -> Option<Vec<u16>> {
    Some(match screen.cursor {
        Some((x, y)) => vec![x, y, screen.cursor_shape as u16, screen.cursor_blink as u16],
        None => Vec::new(),
    })
}

impl ScreenDelta {
    /// Number of cells' worth of text carried, for measurements.
    pub fn text_len(&self) -> usize {
        self.rows.iter().flat_map(|r| r.1.iter()).map(|s| s.0.len()).sum()
    }
}

/// Keeps one client's idea of one session's screen, so the next delta can be
/// the difference rather than the picture.
///
/// One of these per attachment, not per session: two clients of the same
/// session are at different generations, and a phone that just woke up must
/// not force a full screen on the laptop that never left.
#[derive(Debug, Default)]
pub struct ScreenTracker {
    known: Option<Screen>,
    generation: u64,
    scroll_allowed: bool,
    links_allowed: bool,
    sent_cols: Option<u16>,
    sent_rows: Option<u16>,
}

impl ScreenTracker {
    /// Without `scroll`, deltas never carry a shift. That is not a tuning
    /// knob: a client that does not understand the field would apply the rows
    /// to an unshifted screen and draw something subtly wrong, which is worse
    /// than drawing something expensive. The capability list is what decides.
    pub fn new(scroll: bool) -> Self {
        Self {
            known: None,
            generation: 0,
            scroll_allowed: scroll,
            links_allowed: false,
            sent_cols: None,
            sent_rows: None,
        }
    }

    /// Link addresses go only to a client that said it understands them.
    pub fn with_links(mut self, links: bool) -> Self {
        self.links_allowed = links;
        self
    }

    /// Forgets what the peer knows. The next delta will be a full screen.
    pub fn reset(&mut self) {
        self.known = None;
        self.sent_cols = None;
        self.sent_rows = None;
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Produces the update to send, or `None` when nothing changed at all —
    /// which is the common case once a shell is sitting at a prompt, and the
    /// reason an idle session costs nothing on the wire.
    pub fn delta(&mut self, session: SessionId, incarnation: u32, screen: &Screen) -> Option<ScreenDelta> {
        let stripped;
        let screen = if self.links_allowed || !screen.rows.iter().flatten().any(|s| s.4.is_some()) {
            screen
        } else {
            let mut copy = screen.clone();
            for span in copy.rows.iter_mut().flatten() {
                span.4 = None;
            }
            stripped = copy;
            &stripped
        };
        let cols = screen.rows.iter().map(|r| row_width(r)).max().unwrap_or(0);
        let rows_total = screen.rows.len() as u16;

        let (rows, full, scroll) = match &self.known {
            // Nothing known, or the geometry moved under us: the cheapest
            // correct answer is the whole thing, and geometry moves rarely.
            None => (all_rows(screen), true, 0),
            Some(known) if known.rows.len() != screen.rows.len() => (all_rows(screen), true, 0),
            Some(known) => {
                let scroll =
                    if self.scroll_allowed { best_scroll(&known.rows, &screen.rows) } else { 0 };
                let changed = changed_rows(&known.rows, &screen.rows, scroll);
                (changed, false, scroll)
            }
        };

        let cursor_moved = self
            .known
            .as_ref()
            .map(|k| (k.cursor, k.cursor_shape, k.cursor_blink) != (screen.cursor, screen.cursor_shape, screen.cursor_blink))
            .unwrap_or(true);
        let colours_moved =
            self.known.as_ref().map(|k| k.fg != screen.fg || k.bg != screen.bg).unwrap_or(true);
        let geometry_moved = self.sent_cols != Some(cols) || self.sent_rows != Some(rows_total);
        let scrollback_moved =
            self.known.as_ref().map(|k| k.scrollback != screen.scrollback).unwrap_or(true);
        let history_moved = self.known.as_ref().is_none_or(|known| known.history_revision != screen.history_revision);
        if rows.is_empty()
            && scroll == 0
            && !cursor_moved
            && !colours_moved
            && !geometry_moved
            && !scrollback_moved
            && !history_moved
        {
            return None;
        }

        self.generation += 1;
        let delta = ScreenDelta {
            session,
            incarnation,
            generation: self.generation,
            cols: (geometry_moved || full).then_some(cols),
            rows_total: (geometry_moved || full).then_some(rows_total),
            full,
            scroll,
            rows,
            cursor: cursor_moved.then(|| wire_cursor(screen)).flatten(),
            fg: (colours_moved || full).then_some(screen.fg),
            bg: (colours_moved || full).then_some(screen.bg),
            scrollback: (scrollback_moved || full).then_some(screen.scrollback),
            history_revision: (history_moved || full).then_some(screen.history_revision),
        };
        self.known = Some(screen.clone());
        self.sent_cols = Some(cols);
        self.sent_rows = Some(rows_total);
        Some(delta)
    }
}

fn all_rows(screen: &Screen) -> Vec<Row> {
    screen.rows.iter().enumerate().map(|(i, row)| Row(i as u16, row.clone())).collect()
}

/// Rows that differ once the old screen is shifted up by `scroll`.
fn changed_rows(known: &[Vec<Span>], new: &[Vec<Span>], scroll: u16) -> Vec<Row> {
    let shift = scroll as usize;
    new.iter()
        .enumerate()
        .filter(|(i, row)| match known.get(i + shift) {
            Some(before) => before != *row,
            // Shifted in from below: nothing was there to compare against.
            None => true,
        })
        .map(|(i, row)| Row(i as u16, row.clone()))
        .collect()
}

/// How far the viewport moved, judged by which shift explains the new screen
/// with the fewest rows left over.
///
/// A scroll of `n` costs at least `n` rows — the ones that came in at the
/// bottom — so a candidate that already achieves that is as good as it gets
/// and the search stops. Comparing every shift is O(rows²) row comparisons in
/// the worst case, which for a forty-row screen is nothing next to sending
/// forty rows that did not need sending.
fn best_scroll(known: &[Vec<Span>], new: &[Vec<Span>]) -> u16 {
    let len = known.len();
    if len != new.len() || len < 2 {
        return 0;
    }
    let mut best = 0u16;
    let mut best_cost = count_changed(known, new, 0);
    if best_cost == 0 {
        return 0;
    }
    for shift in 1..len {
        let cost = count_changed(known, new, shift);
        // A shift can never explain more than it costs, so `cost == shift` is
        // a perfect scroll and nothing below it exists.
        if cost < best_cost {
            best = shift as u16;
            best_cost = cost;
            if cost <= shift {
                break;
            }
        }
    }
    best
}

fn count_changed(known: &[Vec<Span>], new: &[Vec<Span>], shift: usize) -> usize {
    new.iter()
        .enumerate()
        .filter(|(i, row)| match known.get(i + shift) {
            Some(before) => before != *row,
            None => true,
        })
        .count()
}

fn row_width(row: &[Span]) -> u16 {
    row.iter().map(|s| s.0.chars().count()).sum::<usize>() as u16
}

/// The client's copy of the picture. Applying a delta is the whole of what a
/// viewer does, and it is deliberately trivial: no parser, no terminal state
/// machine, nothing that can disagree with the daemon about what a byte meant.
#[derive(Debug, Clone, Default)]
pub struct ScreenReplica {
    pub screen: Screen,
    pub generation: u64,
    pub cols: u16,
}

impl ScreenReplica {
    /// `false` means the delta did not apply — a gap in generations, or rows
    /// outside the current geometry. The caller re-attaches to get a full
    /// screen instead of showing something subtly wrong.
    pub fn apply(&mut self, delta: &ScreenDelta) -> bool {
        let rows_total = delta.rows_total.unwrap_or(self.screen.rows.len() as u16) as usize;
        if delta.full {
            self.screen.rows = vec![Vec::new(); rows_total];
        } else if self.screen.rows.len() != rows_total || delta.generation != self.generation + 1 {
            return false;
        } else if delta.scroll > 0 {
            let shift = delta.scroll as usize;
            if shift >= self.screen.rows.len() {
                return false;
            }
            self.screen.rows.drain(..shift);
            self.screen.rows.resize(rows_total, Vec::new());
        }
        for Row(index, spans) in &delta.rows {
            let Some(slot) = self.screen.rows.get_mut(*index as usize) else {
                return false;
            };
            *slot = spans.clone();
        }
        // Absent fields mean unchanged, so nothing is written back for them.
        if let Some(cursor) = &delta.cursor {
            self.screen.cursor = match cursor.as_slice() {
                [x, y, rest @ ..] => {
                    self.screen.cursor_shape = rest.first().copied().unwrap_or(0) as u8;
                    self.screen.cursor_blink = rest.get(1).copied().unwrap_or(0) != 0;
                    Some((*x, *y))
                }
                _ => None,
            };
        }
        if let Some(fg) = delta.fg {
            self.screen.fg = fg;
        }
        if let Some(bg) = delta.bg {
            self.screen.bg = bg;
        }
        if let Some(cols) = delta.cols {
            self.cols = cols;
        }
        if let Some(scrollback) = delta.scrollback {
            self.screen.scrollback = scrollback;
        }
        if let Some(revision) = delta.history_revision {
            self.screen.history_revision = revision;
        }
        self.generation = delta.generation;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(lines: &[&str]) -> Screen {
        Screen {
            rows: lines.iter().map(|l| vec![Span::plain(*l)]).collect(),
            cursor: Some((0, 0)),
            cursor_shape: 0,
            cursor_blink: false,
            fg: 0xc0c0c0,
            bg: 0x000000,
            scrollback: Default::default(),
            history_revision: 0,
        }
    }

    #[test]
    fn a_new_row_address_space_is_sent_even_when_cells_are_identical() {
        let mut tracker = ScreenTracker::new(true);
        let mut picture = screen(&["unchanged"]);
        picture.history_revision = 3;
        let mut replica = ScreenReplica::default();
        assert!(replica.apply(&tracker.delta(SessionId(1), 1, &picture).unwrap()));
        assert_eq!(replica.screen.history_revision, 3);
        picture.history_revision = 4;
        let delta = tracker.delta(SessionId(1), 1, &picture).unwrap();
        assert!(delta.rows.is_empty());
        assert_eq!(delta.history_revision, Some(4));
        assert!(replica.apply(&delta));
        assert_eq!(replica.screen.history_revision, 4);
        assert!(tracker.delta(SessionId(1), 1, &picture).is_none());
    }

    #[test]
    fn the_first_delta_is_the_whole_screen_and_the_next_is_only_what_moved() {
        let mut tracker = ScreenTracker::new(true);
        let first = tracker.delta(SessionId(1), 1, &screen(&["one", "two", "three"])).unwrap();
        assert!(first.full);
        assert_eq!(first.rows.len(), 3);

        let second = tracker.delta(SessionId(1), 1, &screen(&["one", "CHANGED", "three"])).unwrap();
        assert!(!second.full);
        assert_eq!(second.rows.len(), 1, "only the row that moved");
        assert_eq!(second.rows[0].0, 1);
    }

    #[test]
    fn an_idle_session_produces_nothing() {
        let mut tracker = ScreenTracker::new(true);
        let picture = screen(&["prompt$ "]);
        tracker.delta(SessionId(1), 1, &picture).unwrap();
        assert!(tracker.delta(SessionId(1), 1, &picture).is_none());
    }

    #[test]
    fn a_replica_that_applies_every_delta_ends_up_with_the_daemons_picture() {
        let mut tracker = ScreenTracker::new(true);
        let mut replica = ScreenReplica::default();
        for step in 0..20 {
            let picture = screen(&["header", &format!("line {step}"), "footer"]);
            if let Some(delta) = tracker.delta(SessionId(1), 1, &picture) {
                assert!(replica.apply(&delta), "step {step}");
            }
            assert_eq!(replica.screen.rows, picture.rows, "step {step}");
        }
    }

    #[test]
    fn a_missed_delta_is_refused_rather_than_applied_out_of_order() {
        let mut tracker = ScreenTracker::new(true);
        let mut replica = ScreenReplica::default();
        replica.apply(&tracker.delta(SessionId(1), 1, &screen(&["a", "b"])).unwrap());
        let skipped = tracker.delta(SessionId(1), 1, &screen(&["a", "c"])).unwrap();
        let next = tracker.delta(SessionId(1), 1, &screen(&["a", "d"])).unwrap();
        drop(skipped);
        assert!(!replica.apply(&next), "a gap must be visible, not papered over");
    }

    /// The measurement that forced `scroll` into the protocol: a terminal that
    /// prints one line moves every row, so a row-level diff sends the whole
    /// screen for one line of output.
    #[test]
    fn one_printed_line_costs_one_row_not_a_screen() {
        let mut tracker = ScreenTracker::new(true);
        let before: Vec<String> = (0..40).map(|i| format!("line {i}")).collect();
        let refs: Vec<&str> = before.iter().map(String::as_str).collect();
        tracker.delta(SessionId(1), 1, &screen(&refs)).unwrap();

        let after: Vec<String> = (1..41).map(|i| format!("line {i}")).collect();
        let refs: Vec<&str> = after.iter().map(String::as_str).collect();
        let delta = tracker.delta(SessionId(1), 1, &screen(&refs)).unwrap();
        assert_eq!(delta.scroll, 1);
        assert_eq!(delta.rows.len(), 1, "only the row that came in from below");
    }

    #[test]
    fn a_client_that_did_not_ask_for_scroll_gets_whole_rows_instead_of_a_wrong_screen() {
        let mut tracker = ScreenTracker::new(false);
        let before: Vec<String> = (0..40).map(|i| format!("line {i}")).collect();
        let refs: Vec<&str> = before.iter().map(String::as_str).collect();
        tracker.delta(SessionId(1), 1, &screen(&refs)).unwrap();
        let after: Vec<String> = (1..41).map(|i| format!("line {i}")).collect();
        let refs: Vec<&str> = after.iter().map(String::as_str).collect();
        let delta = tracker.delta(SessionId(1), 1, &screen(&refs)).unwrap();
        assert_eq!(delta.scroll, 0);
        assert_eq!(delta.rows.len(), 40, "expensive, but never wrong");
    }

    #[test]
    fn a_replica_follows_a_scrolling_screen_exactly() {
        let mut tracker = ScreenTracker::new(true);
        let mut replica = ScreenReplica::default();
        let mut lines: Vec<String> = (0..24).map(|i| format!("line {i}")).collect();
        for step in 24..200 {
            lines.remove(0);
            lines.push(format!("line {step}"));
            let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
            let picture = screen(&refs);
            if let Some(delta) = tracker.delta(SessionId(1), 1, &picture) {
                assert!(replica.apply(&delta), "step {step}");
            }
            assert_eq!(replica.screen.rows, picture.rows, "step {step}");
        }
    }

    #[test]
    fn a_resize_falls_back_to_a_full_screen() {
        let mut tracker = ScreenTracker::new(true);
        tracker.delta(SessionId(1), 1, &screen(&["a", "b", "c"])).unwrap();
        let after = tracker.delta(SessionId(1), 1, &screen(&["a", "b"])).unwrap();
        assert!(after.full);
    }
}
