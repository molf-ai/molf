//! The responsiveness state the host owns.
//!
//! Everything that has to answer faster than a frame lives here: selection,
//! expansion, collapsed sections, the "the box was ticked, the answer has not
//! come back yet" mark. The plugin learns about all of this through events but
//! does not drive it — otherwise a new snapshot would reset the human's
//! selection and caret in the middle of their work.
//!
//! Everything is keyed by the **author's ids from the snapshot** rather than
//! by a position in the tree. That is a rule of the contract, and here is where
//! it is implemented: inserting a row above a field does not steal the focus,
//! and the scroll position does not jump because the list was rebuilt.

use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct UiState {
    /// The selected row in each list.
    selected: HashMap<String, String>,
    /// The expanded rows: the list and the row.
    expanded: HashSet<(String, String)>,
    /// The collapsed sections. What is stored is the deviation from the
    /// default, so that the default from the snapshot works without any
    /// entry having been written first.
    collapsed: HashSet<String>,
    /// Checkboxes the human has clicked whose answer has not come back yet.
    ///
    /// A checkbox's state belongs to the plugin — it is the plugin's data. But
    /// the response has to happen in the same frame, so the click is drawn at
    /// once and dimmed, and a fresh snapshot clears this entry. If the plugin
    /// hangs, the tick visibly fails to latch — an honest picture rather than
    /// a deception.
    pending_toggles: HashMap<(String, String), bool>,
    /// For how many snapshots in a row the key has not been seen — for
    /// cleanup.
    unseen: HashMap<String, u8>,
}

impl UiState {
    pub fn selected(&self, list: &str) -> Option<&String> {
        self.selected.get(list)
    }

    pub fn select(&mut self, list: &str, row: &str) {
        self.selected.insert(list.to_string(), row.to_string());
    }

    pub fn is_expanded(&self, list: &str, row: &str) -> bool {
        self.expanded.contains(&(list.to_string(), row.to_string()))
    }

    pub fn toggle_expanded(&mut self, list: &str, row: &str) -> bool {
        let key = (list.to_string(), row.to_string());
        if self.expanded.remove(&key) {
            false
        } else {
            self.expanded.insert(key);
            true
        }
    }

    pub fn is_collapsed(&self, group: &str, open_by_default: bool) -> bool {
        let flipped = self.collapsed.contains(group);
        if open_by_default { flipped } else { !flipped }
    }

    pub fn toggle_group(&mut self, group: &str) {
        if !self.collapsed.remove(group) {
            self.collapsed.insert(group.to_string());
        }
    }

    /// How the checkbox should look right now, taking an as yet unanswered
    /// click into account.
    pub fn checkbox(&self, list: &str, row: &str, from_snapshot: bool) -> (bool, bool) {
        match self.pending_toggles.get(&(list.to_string(), row.to_string())) {
            Some(&wanted) => (wanted, true),
            None => (from_snapshot, false),
        }
    }

    pub fn set_pending_toggle(&mut self, list: &str, row: &str, checked: bool) {
        self.pending_toggles.insert((list.to_string(), row.to_string()), checked);
    }

    /// A new snapshot has arrived: the pending checkbox states are cleared —
    /// from now on the snapshot is the one telling the truth.
    pub fn snapshot_applied(&mut self) {
        self.pending_toggles.clear();
        // Lazy cleanup: keys absent for two snapshots in a row are thrown
        // away. Otherwise the sets grow forever on a plugin with a long
        // history.
        self.unseen.retain(|_, missed| {
            *missed += 1;
            *missed < 2
        });
    }
}
