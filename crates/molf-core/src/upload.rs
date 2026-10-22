//! How much of a file is on its way to a daemon at once (D458).
//!
//! A file goes in pieces on the connection that also carries keystrokes,
//! screens and the chat (D364): whatever is on its way ahead of a keystroke
//! is what it waits behind. On a link that carries 50 KB a second up, a
//! megabyte on its way is twenty seconds of a window that does not answer.
//! So about a second of what the link has carried so far is on its way, in
//! two pieces or more: one being answered while the next travels keeps a
//! link far away busy. A link not yet measured gets [`FIRST`].
//!
//! Not an automaton: arithmetic over what was answered and when, the time
//! handed in by the client.

use std::time::Duration;

use molf_proto::UPLOAD_PIECE;

/// On its way before anything is answered: a second of a slow uplink.
pub const FIRST: usize = 64 * 1024;

/// What may be on its way: about this long of the link's pace.
const QUEUED: Duration = Duration::from_secs(1);

/// The smallest piece: below it a piece's own bytes and its answer are
/// most of what goes.
const SMALLEST: usize = 16 * 1024;

/// The most on its way at once, however fast the link: four of the
/// biggest pieces, as before (D364).
const MOST: usize = 4 * UPLOAD_PIECE;

/// Bytes that may be on their way, `answered` of the file having been
/// answered `elapsed` after the first piece left.
pub fn on_the_way(answered: u64, elapsed: Duration) -> usize {
    if answered == 0 {
        return FIRST;
    }
    let seconds = elapsed.as_secs_f64().max(0.001);
    let carried = answered as f64 / seconds * QUEUED.as_secs_f64();
    (carried as usize).clamp(SMALLEST, MOST)
}

/// The next piece, with `on_the_way` bytes allowed: half of them, so that
/// two are on their way.
pub fn piece(on_the_way: usize) -> usize {
    (on_the_way / 2).clamp(SMALLEST, UPLOAD_PIECE)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KB: usize = 1024;

    #[test]
    fn a_link_not_yet_measured_gets_two_small_pieces() {
        assert_eq!(on_the_way(0, Duration::ZERO), FIRST);
        assert_eq!(piece(FIRST), 32 * KB);
    }

    /// The link the owner had on 2026-10-22: Bangkok to Poland, about
    /// 50 KB a second up.
    #[test]
    fn a_slow_uplink_has_about_a_second_on_its_way() {
        let allowed = on_the_way(500 * KB as u64, Duration::from_secs(10));
        assert_eq!(allowed, 50 * KB);
        assert_eq!(piece(allowed), 25 * KB);
        assert_eq!(on_the_way(1, Duration::from_secs(60)), SMALLEST, "never nothing");
        assert_eq!(piece(SMALLEST), SMALLEST);
    }

    #[test]
    fn a_fast_link_has_the_biggest_pieces_and_no_more_than_before() {
        let allowed = on_the_way(20 * 1024 * KB as u64, Duration::from_millis(500));
        assert_eq!(allowed, MOST);
        assert_eq!(piece(allowed), UPLOAD_PIECE);
        assert_eq!(on_the_way(64 * KB as u64, Duration::ZERO), MOST, "an answer at once is a fast link");
    }
}
