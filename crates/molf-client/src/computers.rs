//! What every client decides about the computers it is connected to,
//! whatever runs it — GPUI on the window, a thread per host on the phone
//! (D238): how often an unreachable computer is tried again (D222), and
//! whose daemon turns a dictation into text (D203). Pure: the caller keeps
//! the timer and the lines, and asks.

use std::time::{Duration, SystemTime};

/// The pause between quick tries at a computer reached over the network —
/// by `ssh` from the window, by TLS from the phone. A try costs a
/// handshake, and a machine out of reach is usually away for a while.
pub const QUICK: Duration = Duration::from_secs(5);
/// After `QUICK_TRIES` failed tries in a row, an unreachable computer is
/// tried once a minute (D222): a machine switched off for the day is not
/// knocked on every few seconds, and one that only blinked is back at once.
pub const QUICK_TRIES: u32 = 3;
pub const SLOW: Duration = Duration::from_secs(60);

/// The pace of tries at a computer out of reach, and what is kept about its
/// time away. `F` is why the last try failed, in the client's own terms —
/// `ssh`'s words on the window; the phone keeps nothing.
#[derive(Debug)]
pub struct Retry<F> {
    /// Failed tries in a row since the computer was last reached or the
    /// person asked for a try.
    tries: u32,
    /// Since when the computer has been out of reach (D219).
    away_since: Option<SystemTime>,
    last_failure: Option<F>,
}

impl<F> Default for Retry<F> {
    fn default() -> Self {
        Retry { tries: 0, away_since: None, last_failure: None }
    }
}

impl<F> Retry<F> {
    pub fn tries(&self) -> u32 {
        self.tries
    }

    pub fn away_since(&self) -> Option<SystemTime> {
        self.away_since
    }

    pub fn last_failure(&self) -> Option<&F> {
        self.last_failure.as_ref()
    }

    /// The person asked for a try, or something told the client the way
    /// may be open again (the phone's network changed): the quick tries
    /// start over. What was said and since when stay until it answers.
    pub fn asked(&mut self) {
        self.tries = 0;
    }

    /// A daemon answered: nothing of the time away is left.
    pub fn reached(&mut self) {
        *self = Self::default();
    }

    /// The line was lost: the computer is away from now, though no try has
    /// failed yet.
    pub fn lost(&mut self, now: SystemTime) {
        self.away_since.get_or_insert(now);
    }

    /// A try failed for `why`; the answer is how long until the next one —
    /// `quick` for the first few (`QUICK`, or less where a try is cheap:
    /// the window's own machine), then once a minute.
    pub fn failed(&mut self, quick: Duration, why: F, now: SystemTime) -> Duration {
        self.last_failure = Some(why);
        self.tries += 1;
        self.away_since.get_or_insert(now);
        if self.tries < QUICK_TRIES { quick } else { SLOW }
    }
}

/// Whose daemon turns a dictation into text (D203): the computer chosen
/// under Runs on (D214), when it hears; without a choice, `near` — the
/// session's own computer — when it hears, else the first of `all` that
/// does. A chosen computer that does not hear, or is not among the
/// client's, is nobody: the person picked it, and speech is not sent
/// somewhere else behind their back. `None`: the microphone is not offered.
pub fn hearer<K: PartialEq>(
    chosen: Option<K>,
    near: Option<K>,
    all: impl IntoIterator<Item = K>,
    hears: impl Fn(&K) -> bool,
) -> Option<K> {
    if let Some(chosen) = chosen {
        return hears(&chosen).then_some(chosen);
    }
    near.filter(&hears).or_else(|| all.into_iter().find(|k| hears(k)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D222: three quick tries, then once a minute; asked for, quick again;
    /// reached, nothing of the time away is kept.
    #[test]
    fn three_quick_tries_then_once_a_minute() {
        let quick = Duration::from_secs(5);
        let (t0, t1) = (SystemTime::UNIX_EPOCH, SystemTime::UNIX_EPOCH + quick);
        let mut retry = Retry::default();
        assert_eq!(retry.failed(quick, "no route", t0), quick);
        assert_eq!(retry.failed(quick, "no route", t1), quick);
        assert_eq!(retry.failed(quick, "no route", t1), SLOW);
        assert_eq!(retry.failed(quick, "timed out", t1), SLOW);
        assert_eq!((retry.tries(), retry.away_since(), retry.last_failure()), (4, Some(t0), Some(&"timed out")));

        retry.asked();
        assert_eq!(retry.tries(), 0);
        assert_eq!(retry.away_since(), Some(t0), "still away since then");
        assert_eq!(retry.failed(quick, "no route", t1), quick);

        retry.reached();
        assert_eq!((retry.tries(), retry.away_since(), retry.last_failure()), (0, None, None));
    }

    /// A lost line is away from the moment it was lost, before any try.
    #[test]
    fn a_lost_line_is_away_from_then() {
        let mut retry: Retry<()> = Retry::default();
        let t0 = SystemTime::UNIX_EPOCH;
        retry.lost(t0);
        retry.failed(Duration::ZERO, (), t0 + Duration::from_secs(9));
        assert_eq!(retry.away_since(), Some(t0));
    }

    /// D203: the choice wins or nobody; without one, the session's own
    /// computer, then the first that hears.
    #[test]
    fn who_hears_a_dictation() {
        let hears = |k: &&str| ["b", "c"].contains(k);
        assert_eq!(hearer(Some("c"), Some("b"), ["a", "b", "c"], hears), Some("c"));
        assert_eq!(hearer(Some("a"), Some("b"), ["a", "b", "c"], hears), None, "chosen, and deaf");
        assert_eq!(hearer(None, Some("c"), ["a", "b", "c"], hears), Some("c"));
        assert_eq!(hearer(None, Some("a"), ["a", "b", "c"], hears), Some("b"));
        assert_eq!(hearer(None, None, ["a"], hears), None);
    }
}
