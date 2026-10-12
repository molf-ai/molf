//! A client's own order of sessions (D210): the window keeps one in
//! `windows.json`, the phone one in its store. One list shows the sessions
//! of several computers, and no daemon sees the others' sessions, so where a
//! row of one computer stands among another's rows can only be the client's.
//!
//! The daemons keep what is a property of the session itself — pinned or
//! not — and list their sessions in creation order; every other rule of
//! the order is here, and only here (D233): pinned first, the person's
//! placing, and where a row goes when it is pinned or unpinned.

use std::{collections::HashMap, hash::Hash};

use serde::{Deserialize, Serialize};

/// The sessions the person has placed, in their order. A session never
/// placed goes after the placed ones of its section, in the order it came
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

    /// `sessions` — each with whether it is pinned, in the order they came
    /// in — as the list shows them: the pinned first (D115), each part in
    /// the person's order, the never placed after the placed.
    pub fn arrange(&self, sessions: impl IntoIterator<Item = (K, bool)>) -> Vec<K> {
        let rank: HashMap<&K, usize> = self.keys.iter().enumerate().map(|(i, k)| (k, i)).collect();
        let mut all: Vec<((bool, bool, usize), K)> = sessions
            .into_iter()
            .enumerate()
            .map(|(came, (key, pinned))| {
                let sort = match rank.get(&key) {
                    Some(rank) => (!pinned, false, *rank),
                    None => (!pinned, true, came),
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
        // Placed sessions not shown now — another computer's, away for the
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

    /// `key` changed sides (D115): it goes to the line between the
    /// sections — the end of the pinned, the start of the others.
    /// `sessions` as [`arrange`](Self::arrange) takes them, with `key`
    /// already on its new side. The same for a pin made in this client and
    /// for one another client made, heard from the daemon (D233); a drop
    /// across the line is not a pin here but a [`place`](Self::place).
    pub fn pin(&mut self, sessions: impl IntoIterator<Item = (K, bool)>, key: K) {
        let sessions: Vec<(K, bool)> = sessions.into_iter().collect();
        let line = sessions.iter().filter(|(k, pinned)| *pinned && *k != key).count();
        let shown = self.arrange(sessions);
        self.place(&shown, key, line);
    }

    /// Forgets sessions that are gone for good: their computer said so.
    pub fn retain(&mut self, keep: impl Fn(&K) -> bool) {
        self.keys.retain(keep);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arranged(order: &Order<u32>, sessions: &[(u32, bool)]) -> Vec<u32> {
        order.arrange(sessions.iter().copied())
    }

    #[test]
    fn unplaced_sessions_come_in_order_after_the_placed_pinned_first() {
        let order = Order::new(vec![3, 1]);
        let sessions = [(1, false), (2, false), (3, false), (4, true), (5, false)];
        assert_eq!(arranged(&order, &sessions), vec![4, 3, 1, 2, 5]);
    }

    #[test]
    fn a_placed_row_stays_where_it_was_put() {
        let mut order = Order::default();
        let sessions = [(1, false), (2, false), (3, false)];
        let shown = arranged(&order, &sessions);
        order.place(&shown, 3, 0);
        assert_eq!(arranged(&order, &sessions), vec![3, 1, 2]);
        // A new one comes in: at the end, the rest as placed.
        let sessions = [(1, false), (2, false), (3, false), (4, false)];
        assert_eq!(arranged(&order, &sessions), vec![3, 1, 2, 4]);
        let shown = arranged(&order, &sessions);
        order.place(&shown, 1, 99);
        assert_eq!(arranged(&order, &sessions), vec![3, 2, 4, 1], "past the end is the end");
    }

    /// Sessions of a computer away for the moment are not shown; moving the
    /// others around keeps their places for when it is back.
    #[test]
    fn the_absent_keep_their_place_among_the_shown() {
        let mut order = Order::new(vec![1, 10, 2, 3]);
        let present = [(1, false), (2, false), (3, false)];
        let shown = arranged(&order, &present);
        assert_eq!(shown, vec![1, 2, 3]);
        order.place(&shown, 3, 0);
        assert_eq!(order.keys(), &[3, 10, 1, 2]);
        let back = [(1, false), (2, false), (3, false), (10, false)];
        assert_eq!(arranged(&order, &back), vec![3, 10, 1, 2]);
    }

    /// D115: pinned here — the end of the pinned; unpinned — the start of
    /// the others, whatever the creation order says.
    #[test]
    fn a_pin_goes_to_the_line() {
        let mut order = Order::default();
        let mut sessions = vec![(1, true), (2, false), (3, false), (4, false)];
        sessions[2].1 = true;
        order.pin(sessions.clone(), 3);
        assert_eq!(arranged(&order, &sessions), vec![1, 3, 2, 4], "the end of the pinned");
        sessions[0].1 = false;
        order.pin(sessions.clone(), 1);
        assert_eq!(arranged(&order, &sessions), vec![3, 1, 2, 4], "the start of the others");
        // A new session: at the end, unplaced.
        sessions.push((5, false));
        assert_eq!(arranged(&order, &sessions), vec![3, 1, 2, 4, 5]);
    }

    #[test]
    fn a_session_that_changed_sides_keeps_its_place_in_the_other() {
        let order = Order::new(vec![1, 2, 3]);
        assert_eq!(arranged(&order, &[(1, false), (2, true), (3, false)]), vec![2, 1, 3]);
    }
}
