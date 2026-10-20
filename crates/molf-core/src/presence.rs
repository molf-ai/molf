//! When to tell a daemon the person is at this client (`Call::Active`,
//! D300): on a sign of them — a key, a raised window, the app in front — at
//! most every [`EVERY`] per host, since the daemon's "away" is minutes and
//! the signs come on every key. A sign made while a host's link is not up
//! is told once it is: a window raised at start, an app back in front,
//! comes before its links. A client that cannot notify says nothing: the
//! person being at it would only keep the device that can from notifying.
//!
//! No clock: the executor hands the time in.

use std::{
    collections::HashMap,
    hash::Hash,
    time::{Duration, Instant},
};

/// The most often one host hears it.
pub const EVERY: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub struct Presence<H> {
    /// When each host was last told.
    told: HashMap<H, Instant>,
    /// The last sign of the person.
    here: Option<Instant>,
    /// Whether this client shows notes at all.
    notifies: bool,
}

impl<H> Default for Presence<H> {
    fn default() -> Self {
        Presence { told: HashMap::new(), here: None, notifies: true }
    }
}

impl<H: Clone + Eq + Hash> Presence<H> {
    /// A sign of the person at `now`: the hosts of `online` to tell.
    pub fn here(&mut self, now: Instant, online: impl IntoIterator<Item = H>) -> Vec<H> {
        self.here = Some(now);
        if !self.notifies {
            return Vec::new();
        }
        online.into_iter().filter(|host| self.tell(host, now)).collect()
    }

    /// `host`'s link is up: whether to tell it, the person having shown up
    /// a moment ago.
    pub fn online(&mut self, host: H, now: Instant) -> bool {
        self.notifies && self.here.is_some_and(|at| now.duration_since(at) < EVERY) && self.tell(&host, now)
    }

    /// `host`'s daemon said another client is the one: the next sign here
    /// is told at once. And a link that went is told again when it is back.
    pub fn forget(&mut self, host: &H) {
        self.told.remove(host);
    }

    /// Whether this client shows notes: one that does not never claims the
    /// person.
    pub fn set_notifies(&mut self, notifies: bool) {
        self.notifies = notifies;
    }

    fn tell(&mut self, host: &H, now: Instant) -> bool {
        let due = self.told.get(host).is_none_or(|at| now.duration_since(*at) >= EVERY);
        if due {
            self.told.insert(host.clone(), now);
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_hears_it_at_most_every_half_minute() {
        let mut p = Presence::default();
        let start = Instant::now();
        assert_eq!(p.here(start, [1, 2]), [1, 2]);
        assert_eq!(p.here(start + Duration::from_secs(5), [1, 2]), Vec::<i32>::new());
        p.forget(&2);
        assert_eq!(p.here(start + Duration::from_secs(6), [1, 2]), [2], "another device was the one");
        assert_eq!(p.here(start + EVERY, [1, 2]), [1]);
    }

    #[test]
    fn a_sign_before_the_link_is_told_once_it_is_up() {
        let mut p = Presence::default();
        let start = Instant::now();
        assert_eq!(p.here(start, Vec::<i32>::new()), Vec::<i32>::new());
        assert!(p.online(1, start + Duration::from_secs(2)));
        assert!(!p.online(1, start + Duration::from_secs(3)), "told already");
        assert!(!p.online(2, start + EVERY * 2), "the person was here long ago");
    }

    #[test]
    fn a_client_that_cannot_notify_claims_nothing() {
        let mut p = Presence::default();
        p.set_notifies(false);
        let now = Instant::now();
        assert_eq!(p.here(now, [1]), Vec::<i32>::new());
        assert!(!p.online(1, now));
    }
}
