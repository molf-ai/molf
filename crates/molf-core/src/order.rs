//! A client's own order of sessions (D210): the window keeps one in
//! `windows.json`, the phone one in its store. One list shows the sessions
//! of several hosts, and no daemon sees the others' sessions, so where a
//! row of one host stands among another's rows can only be the client's.
//!
//! The daemons list their sessions in creation order; every rule of the
//! order is here, and only here (D233).

use std::{collections::HashMap, hash::Hash};

use serde::{Deserialize, Serialize};

/// The sessions the person has placed, in their order. A session never
/// placed goes after the placed ones, in the order it came
/// in: a new session lands at the end, as it always has (S3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Order<K> {
    keys: Vec<K>,
}

impl<K> Default for Order<K> {
    fn default() -> Self {
        Self { keys: Vec::new() }
    }
}

impl<K: Clone + Eq + Hash> Order<K> {
    pub fn new(keys: Vec<K>) -> Self {
        Self { keys }
    }

    pub fn keys(&self) -> &[K] {
        &self.keys
    }

    /// `sessions`, in the order they came in, as the list shows them: in
    /// the person's order, the never placed after the placed.
    pub fn arrange(&self, sessions: impl IntoIterator<Item = K>) -> Vec<K> {
        let rank: HashMap<&K, usize> = self.keys.iter().enumerate().map(|(i, k)| (k, i)).collect();
        let mut all: Vec<((bool, usize), K)> = sessions
            .into_iter()
            .enumerate()
            .map(|(came, key)| {
                let sort = match rank.get(&key) {
                    Some(rank) => (false, *rank),
                    None => (true, came),
                };
                (sort, key)
            })
            .collect();
        all.sort_by_key(|(sort, _)| *sort);
        all.into_iter().map(|(_, key)| key).collect()
    }

    /// The person put `key` at `index` of `arranged` — the list as shown,
    /// with `key` taken out of it. Everything shown becomes placed: the
    /// list stays where it was seen, whatever comes in later.
    pub fn place(&mut self, arranged: &[K], key: K, index: usize) {
        let mut shown: Vec<K> = arranged.iter().filter(|k| **k != key).cloned().collect();
        shown.insert(index.min(shown.len()), key);
        // Placed sessions not shown now — another host's, away for the
        // moment — keep their places among the shown ones they followed.
        let shown_set: std::collections::HashSet<&K> = shown.iter().collect();
        let mut keys = Vec::with_capacity(self.keys.len().max(shown.len()));
        let mut away: Vec<K> = Vec::new();
        let mut next = shown.iter();
        for old in &self.keys {
            if shown_set.contains(old) {
                keys.append(&mut away);
                // The shown take the slots the shown had, in the new order.
                if let Some(k) = next.next() {
                    keys.push(k.clone());
                }
            } else {
                away.push(old.clone());
            }
        }
        keys.extend(next.cloned());
        keys.append(&mut away);
        self.keys = keys;
    }

    /// Forgets sessions that are gone for good: their host said so.
    pub fn retain(&mut self, keep: impl Fn(&K) -> bool) {
        self.keys.retain(keep);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arranged(order: &Order<u32>, sessions: &[u32]) -> Vec<u32> {
        order.arrange(sessions.iter().copied())
    }

    #[test]
    fn unplaced_sessions_come_in_order_after_the_placed() {
        let order = Order::new(vec![3, 1]);
        assert_eq!(arranged(&order, &[1, 2, 3, 4, 5]), vec![3, 1, 2, 4, 5]);
    }

    #[test]
    fn a_placed_row_stays_where_it_was_put() {
        let mut order = Order::default();
        let sessions = [1, 2, 3];
        let shown = arranged(&order, &sessions);
        order.place(&shown, 3, 0);
        assert_eq!(arranged(&order, &sessions), vec![3, 1, 2]);
        // A new one comes in: at the end, the rest as placed.
        let sessions = [1, 2, 3, 4];
        assert_eq!(arranged(&order, &sessions), vec![3, 1, 2, 4]);
        let shown = arranged(&order, &sessions);
        order.place(&shown, 1, 99);
        assert_eq!(arranged(&order, &sessions), vec![3, 2, 4, 1], "past the end is the end");
    }

    /// Sessions of a host away for the moment are not shown; moving the
    /// others around keeps their places for when it is back.
    #[test]
    fn the_absent_keep_their_place_among_the_shown() {
        let mut order = Order::new(vec![1, 10, 2, 3]);
        let present = [1, 2, 3];
        let shown = arranged(&order, &present);
        assert_eq!(shown, vec![1, 2, 3]);
        order.place(&shown, 3, 0);
        assert_eq!(order.keys(), &[3, 10, 1, 2]);
        assert_eq!(arranged(&order, &[1, 2, 3, 10]), vec![3, 10, 1, 2]);
    }
}
