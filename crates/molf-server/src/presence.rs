//! Which client is the one to notify (D300): the one where the person was
//! last active, or every client once they have been away everywhere for a
//! while — as Google Chat does. Pure: the hub hands in the clock and sends
//! what this decides.

use std::time::{Duration, Instant};

/// How long the device the person was at may be gone before every client
/// notifies: a Wi-Fi blip or a lid closed for a moment is not the person
/// leaving, and a device that comes back says `Active` and is the one again.
/// Without it every other device would say at once all that waits.
pub const GRACE: Duration = Duration::from_secs(30);

#[derive(Debug, Default)]
pub struct Presence {
    /// The client the person was at last, and when.
    latest: Option<(u64, Instant)>,
    /// Bumped on every sign of the person, so that a timer set for an older
    /// one knows it is stale.
    generation: u64,
}

/// What a client should be told now.
#[derive(Debug, PartialEq, Eq)]
pub enum Told {
    /// Only this client notifies; the others show the dot.
    Only(u64),
    /// Every client notifies.
    Everyone,
}

impl Presence {
    /// The person is at `client`. Returns what changed for the clients, if
    /// anything, and the generation the away timer is to check.
    pub fn active(&mut self, client: u64, now: Instant, away: Duration) -> (Option<Told>, u64) {
        let was = self.only(now, away);
        self.latest = Some((client, now));
        self.generation += 1;
        let changed = (was != Some(client)).then_some(Told::Only(client));
        (changed, self.generation)
    }

    /// The away timer of `generation` ran out: unless the person showed up
    /// again since, every client notifies.
    pub fn away(&mut self, generation: u64) -> Option<Told> {
        if generation != self.generation || self.latest.is_none() {
            return None;
        }
        self.latest = None;
        Some(Told::Everyone)
    }

    /// `client` went away. If the person was there, it stays the one for
    /// [`GRACE`]: the generation returned is for that timer, which ends it
    /// through [`away`](Self::away) unless the person shows up meanwhile.
    pub fn gone(&mut self, client: u64) -> Option<u64> {
        if self.latest.is_some_and(|(c, _)| c == client) {
            self.generation += 1;
            return Some(self.generation);
        }
        None
    }

    /// Every client notifies from now on, whoever was the one: the setting
    /// says so.
    pub fn gone_all(&mut self) -> Option<Told> {
        self.generation += 1;
        self.latest.take().map(|_| Told::Everyone)
    }

    /// Whether `client` is the one to notify now: for a client that has
    /// just subscribed.
    pub fn notifies(&self, client: u64, now: Instant, away: Duration) -> bool {
        self.only(now, away).is_none_or(|only| only == client)
    }

    /// The one client to notify, while the person is not away.
    fn only(&self, now: Instant, away: Duration) -> Option<u64> {
        self.latest.filter(|(_, at)| now.duration_since(*at) < away).map(|(client, _)| client)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AWAY: Duration = Duration::from_secs(300);

    #[test]
    fn the_last_active_client_is_the_one_and_away_is_everyone() {
        let mut presence = Presence::default();
        let start = Instant::now();
        assert!(presence.notifies(1, start, AWAY), "nobody yet: everyone");
        let (told, first) = presence.active(1, start, AWAY);
        assert_eq!(told, Some(Told::Only(1)));
        assert!(presence.notifies(1, start, AWAY) && !presence.notifies(2, start, AWAY));
        assert_eq!(presence.active(1, start, AWAY).0, None, "the same one again is no news");
        assert_eq!(presence.away(first), None, "a newer sign of the person outlives the older timer");
        let (told, later) = presence.active(2, start, AWAY);
        assert_eq!(told, Some(Told::Only(2)));
        assert_eq!(presence.away(later), Some(Told::Everyone));
        assert!(presence.notifies(1, start, AWAY));
        assert!(presence.notifies(2, start + AWAY * 2, AWAY));
    }

    #[test]
    fn the_last_active_client_leaving_is_everyone_after_a_grace() {
        let mut presence = Presence::default();
        let now = Instant::now();
        presence.active(1, now, AWAY);
        assert_eq!(presence.gone(2), None);
        let grace = presence.gone(1).unwrap();
        assert!(!presence.notifies(2, now, AWAY), "still the one meanwhile");
        assert_eq!(presence.away(grace), Some(Told::Everyone));
        assert!(presence.notifies(2, now, AWAY));
    }

    /// The device back within the grace — a new connection, a new id — is
    /// the one again, and nobody was told to notify meanwhile.
    #[test]
    fn a_device_back_within_the_grace_is_the_one_again() {
        let mut presence = Presence::default();
        let now = Instant::now();
        presence.active(1, now, AWAY);
        let grace = presence.gone(1).unwrap();
        assert_eq!(presence.active(3, now, AWAY).0, Some(Told::Only(3)));
        assert_eq!(presence.away(grace), None);
    }
}
