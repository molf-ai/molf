//! The sessions as the window knows them: each computer's list as its daemon
//! says it, the person's order laid over all of them (D210), and what the
//! window keeps per session beside it — when it was last looked at (S6), the
//! bell dot of its tab (T10), a `MarkSeen` on its way (S10).
//!
//! No GPUI here, on purpose: every rule of the table is a plain function of
//! what came from the daemons and what the person did, and is tested as one.
//! Each list is `molf_client::SessionList`, the same one the phone keeps;
//! what sits beside them here is the window's alone.
//!
//! A session is named by its [`Key`]: the computer and that computer's
//! daemon's id. Two daemons number their sessions independently, so the id
//! alone names nothing in a window that shows several (spec/remote.md RM9).

use std::collections::{BTreeMap, HashMap, HashSet};

pub use molf_client::Attention;
use molf_client::{Order, SessionList};
pub use molf_layout::SessionId as Key;
use molf_proto::{SessionId, SessionInfo};
use molf_settings::gui::Notify;

/// Which computer's daemon: the index the window gave it. 0 is this machine.
pub type Computer = u16;

/// This machine: its daemon is the one the window starts.
pub const HERE: Computer = 0;

/// A session of `computer` as the window names it.
pub fn key(computer: Computer, id: SessionId) -> Key {
    Key::new(computer, id.0)
}

/// The daemon's id of a session the window names `key`.
pub fn wire(key: Key) -> SessionId {
    SessionId(key.id)
}

#[derive(Default)]
pub struct SessionTable {
    /// Each daemon's list, as it says it.
    lists: BTreeMap<Computer, SessionList>,
    /// Where the person put the rows, across computers (D210).
    order: Order<Key>,
    /// Every session as the list shows it, and where each one stands there:
    /// read on every frame, changed far less often.
    arranged: Vec<Key>,
    positions: HashMap<Key, usize>,
    /// Newest first: the order of the switcher.
    recent: Vec<Key>,
    /// A bell rang while the session's tab was not looked at.
    bells: HashSet<Key>,
    /// `MarkSeen` sent and not yet answered by a change of the session: asking
    /// again on every layout change until then only floods the daemon.
    seen_asked: HashSet<Key>,
}

impl SessionTable {
    pub fn get(&self, key: Key) -> Option<&SessionInfo> {
        self.lists.get(&key.computer)?.get(wire(key))
    }

    pub fn contains(&self, key: Key) -> bool {
        self.lists.get(&key.computer).is_some_and(|list| list.contains(wire(key)))
    }

    /// Every session, as the list shows them: the pinned first, in the
    /// person's order (D115, D210).
    pub fn all(&self) -> Vec<(Key, &SessionInfo)> {
        self.arranged.iter().filter_map(|k| Some((*k, self.get(*k)?))).collect()
    }

    /// One computer's sessions, as its daemon lists them.
    pub fn of(&self, computer: Computer) -> &[SessionInfo] {
        self.lists.get(&computer).map(|list| list.all()).unwrap_or_default()
    }

    /// Where a session stands in the list. What the strips follow (D123).
    pub fn position(&self, key: Key) -> Option<usize> {
        self.positions.get(&key).copied()
    }

    /// How many rows are pinned: they are the list's first.
    pub fn pinned_count(&self) -> usize {
        self.lists.values().map(SessionList::pinned_count).sum()
    }

    /// The person's order, for `windows.json`.
    pub fn order(&self) -> &Order<Key> {
        &self.order
    }

    /// The order `windows.json` kept, once its computers are numbered.
    pub fn set_order(&mut self, order: Order<Key>) {
        self.order = order;
        self.arrange();
    }

    /// Every session with its side, in the order the lists hold them.
    fn incoming(&self) -> impl Iterator<Item = (Key, bool)> + '_ {
        self.lists.iter().flat_map(|(c, list)| list.all().iter().map(move |s| (key(*c, s.id), s.pinned)))
    }

    fn arrange(&mut self) {
        self.arranged = self.order.arrange(self.incoming());
        self.positions = self.arranged.iter().enumerate().map(|(i, k)| (*k, i)).collect();
    }

    /// A new picture from a daemon (a snapshot after connecting): what the
    /// window kept for that computer's sessions that are gone goes with them.
    pub fn replace(&mut self, computer: Computer, sessions: Vec<SessionInfo>) {
        self.lists.entry(computer).or_default().replace(sessions);
        self.forget_gone(computer);
        self.arrange();
        // A request made over the old connection may never be answered.
        self.seen_asked.retain(|k| k.computer != computer);
    }

    /// A computer taken out of the window: its sessions with it.
    pub fn drop_computer(&mut self, computer: Computer) {
        self.lists.remove(&computer);
        self.forget_gone(computer);
        self.arrange();
        self.seen_asked.retain(|k| k.computer != computer);
    }

    fn forget_gone(&mut self, computer: Computer) {
        let list = self.lists.get(&computer);
        let gone = |k: &Key| k.computer == computer && !list.is_some_and(|l| l.contains(wire(*k)));
        self.recent.retain(|k| !gone(k));
        self.bells.retain(|k| !gone(k));
        self.order.retain(|k| !gone(k));
    }

    /// Added or changed. Returns what the change asks of the person, before
    /// anyone checks whether they are already looking.
    pub fn upsert(&mut self, computer: Computer, session: SessionInfo, wanted: Notify) -> Option<Attention> {
        let id = key(computer, session.id);
        let before = self.get(id);
        let attention = attention(before, &session, wanted);
        // Pinned or unpinned elsewhere — another window process, the
        // phone: to the line here too (D115). This window's own pins are on
        // the list before the daemon's echo, and neither the echo nor an
        // update older than it is a flip (`SessionList::flips`).
        let flipped = self.lists.get(&computer).is_some_and(|list| list.flips(&session));
        let reshaped = before.is_none() || flipped;
        // The daemon has answered a `MarkSeen` once the session shows it,
        // or once the agent moved on: that is a new state to be seen.
        let answered = match (before.and_then(|s| s.agent.as_ref()), session.agent.as_ref()) {
            (_, None) => true,
            (_, Some(now)) if now.seen => true,
            (Some(was), Some(now)) => (was.state, &was.what) != (now.state, &now.what),
            (None, Some(_)) => false,
        };
        if answered {
            self.seen_asked.remove(&id);
        }
        self.lists.entry(computer).or_default().upsert(session);
        if flipped {
            let incoming: Vec<(Key, bool)> = self.incoming().collect();
            self.order.pin(incoming, id);
        }
        if reshaped {
            self.arrange();
        }
        attention
    }

    pub fn remove(&mut self, key: Key) -> bool {
        self.recent.retain(|s| *s != key);
        self.bells.remove(&key);
        self.seen_asked.remove(&key);
        self.order.retain(|k| *k != key);
        let removed = self.lists.get_mut(&key.computer).is_some_and(|list| list.remove(wire(key)));
        self.arrange();
        removed
    }

    /// The terminal's title, kept for the tooltip and the switcher; never a
    /// name (S4).
    pub fn set_title(&mut self, key: Key, title: &str) {
        if let Some(list) = self.lists.get_mut(&key.computer) {
            list.set_title(wire(key), title);
        }
    }

    /// The row put by the person at `index` of the list — counted once it
    /// is taken out — into the section `pinned` names. The pin shows before
    /// its daemon confirms it. `false` when there is no such session.
    pub fn move_to(&mut self, key: Key, index: usize, pinned: bool) -> bool {
        if !self.lists.get_mut(&key.computer).is_some_and(|list| list.set_pinned(wire(key), pinned)) {
            return false;
        }
        // The index counts the list as it was shown; a row put on the wrong
        // side of the line for its pin lands at the line.
        let arranged = self.arranged.clone();
        self.order.place(&arranged, key, index);
        self.arrange();
        true
    }

    /// Pinned or not, as asked: a row that changed sides goes to the line
    /// between them — the end of the pinned, the start of the others
    /// (D115, `Order::pin`).
    pub fn set_pinned(&mut self, key: Key, pinned: bool) -> bool {
        let Some(was) = self.get(key).map(|s| s.pinned) else { return false };
        if let Some(list) = self.lists.get_mut(&key.computer) {
            list.set_pinned(wire(key), pinned);
        }
        if was != pinned {
            let incoming: Vec<(Key, bool)> = self.incoming().collect();
            self.order.pin(incoming, key);
        }
        self.arrange();
        true
    }

    /// Looked at now: first in the switcher.
    pub fn touch(&mut self, key: Key) {
        self.recent.retain(|s| *s != key);
        self.recent.insert(0, key);
    }

    pub fn recent(&self) -> &[Key] {
        &self.recent
    }

    /// Every session, the most recently looked at first; the ones never
    /// looked at after them, in the lists' order.
    pub fn by_recency(&self) -> Vec<(Key, &SessionInfo)> {
        let rank: HashMap<Key, usize> = self.recent.iter().enumerate().map(|(i, id)| (*id, i)).collect();
        let mut sessions = self.all();
        sessions.sort_by_key(|(k, _)| rank.get(k).copied().unwrap_or(usize::MAX));
        sessions
    }

    pub fn ring(&mut self, key: Key) {
        if self.contains(key) {
            self.bells.insert(key);
        }
    }

    /// Whether anything changed.
    pub fn silence(&mut self, key: Key) -> bool {
        self.bells.remove(&key)
    }

    pub fn bell(&self, key: Key) -> bool {
        self.bells.contains(&key)
    }

    /// Whether `MarkSeen` should go out for this session now: its agent has
    /// something unseen, and nobody asked yet. Counts as asked from here on.
    pub fn ask_seen(&mut self, key: Key) -> bool {
        let unseen = self.get(key).and_then(|s| s.agent.as_ref()).is_some_and(|a| !a.seen);
        unseen && self.seen_asked.insert(key)
    }

    /// Sessions whose agent has something the person has not seen.
    pub fn unseen(&self) -> Vec<Key> {
        self.all().into_iter().filter(|(_, s)| s.agent.as_ref().is_some_and(|a| !a.seen)).map(|(k, _)| k).collect()
    }
}

/// One notification per transition into "waiting" or "finished" (S11), as far
/// as the person asked for them.
pub fn attention(before: Option<&SessionInfo>, now: &SessionInfo, wanted: Notify) -> Option<Attention> {
    Attention::new_in(before, now).filter(|attention| match attention {
        Attention::Waiting => matches!(wanted, Notify::Waiting | Notify::Done),
        Attention::Done => matches!(wanted, Notify::Done),
    })
}

#[cfg(test)]
mod tests {
    use molf_proto::{AgentInfo, AgentState, WirePath};

    use super::*;

    fn info(id: u64) -> SessionInfo {
        SessionInfo {
            id: SessionId(id),
            incarnation: 1,
            name: format!("s{id}"),
            user_name: None,
            cwd: WirePath::new("/"),
            title: String::new(),
            cols: 80,
            rows: 24,
            lifecycle: molf_proto::Lifecycle::Running,
            agent: None,
            pinned: false,
        }
    }

    fn with_agent(id: u64, state: AgentState, seen: bool) -> SessionInfo {
        SessionInfo { agent: Some(AgentInfo { name: "claude".into(), state, what: None, seen }), ..info(id) }
    }

    fn table(ids: &[u64]) -> SessionTable {
        let mut table = SessionTable::default();
        table.replace(HERE, ids.iter().map(|id| info(*id)).collect());
        table
    }

    fn k(id: u64) -> Key {
        Key::new(HERE, id)
    }

    #[test]
    fn the_switcher_shows_the_last_looked_at_first() {
        let mut table = table(&[1, 2, 3]);
        table.touch(k(2));
        table.touch(k(3));
        table.touch(k(2));
        assert_eq!(table.by_recency().iter().map(|(_, s)| s.id.0).collect::<Vec<_>>(), vec![2, 3, 1]);
        table.remove(k(2));
        assert_eq!(table.recent(), &[k(3)]);
    }

    #[test]
    fn a_transition_asks_for_attention_once_and_as_configured() {
        let working = with_agent(1, AgentState::Working, false);
        let waiting = with_agent(1, AgentState::Waiting, false);
        let done = with_agent(1, AgentState::Done, false);
        assert_eq!(attention(Some(&working), &waiting, Notify::Waiting), Some(Attention::Waiting));
        assert_eq!(attention(Some(&waiting), &waiting, Notify::Done), None, "a repeated hook");
        assert_eq!(attention(Some(&working), &done, Notify::Waiting), None, "only waiting was asked for");
        assert_eq!(attention(Some(&working), &done, Notify::Done), Some(Attention::Done));
        assert_eq!(attention(Some(&working), &waiting, Notify::Never), None);
        assert_eq!(attention(None, &with_agent(1, AgentState::Waiting, true), Notify::Done), None, "seen already");
    }

    #[test]
    fn mark_seen_is_asked_once_until_the_daemon_answers() {
        let mut table = table(&[1]);
        table.upsert(HERE, with_agent(1, AgentState::Done, false), Notify::Done);
        assert!(table.ask_seen(k(1)));
        assert!(!table.ask_seen(k(1)), "asked already");
        // A change that is not the answer — the title — does not ask again.
        let mut titled = with_agent(1, AgentState::Done, false);
        titled.title = "vim".into();
        table.upsert(HERE, titled, Notify::Done);
        assert!(!table.ask_seen(k(1)));
        // The answer: seen. Nothing to ask.
        table.upsert(HERE, with_agent(1, AgentState::Done, true), Notify::Done);
        assert!(!table.ask_seen(k(1)));
        // A new turn is a new state to be seen.
        table.upsert(HERE, with_agent(1, AgentState::Waiting, false), Notify::Done);
        assert!(table.ask_seen(k(1)));
    }

    #[test]
    fn a_bell_is_kept_until_silenced_and_goes_with_its_session() {
        let mut table = table(&[1, 2]);
        table.ring(k(1));
        table.ring(k(9));
        assert!(table.bell(k(1)));
        assert!(!table.bell(k(9)), "no such session");
        assert!(table.silence(k(1)));
        assert!(!table.silence(k(1)));
        table.ring(k(2));
        table.replace(HERE, vec![info(1)]);
        assert!(!table.bell(k(2)));
    }

    /// Two daemons number their sessions alike; the window tells them apart
    /// by computer, and lists the computers in their order.
    #[test]
    fn two_computers_with_the_same_ids_are_two_sessions() {
        let mut table = table(&[1, 2]);
        table.replace(3, vec![info(1)]);
        assert!(table.contains(Key::new(3, 1)) && table.contains(k(1)));
        assert_eq!(table.position(Key::new(3, 1)), Some(2), "after this machine's two");
        table.ring(Key::new(3, 1));
        table.drop_computer(3);
        assert!(!table.contains(Key::new(3, 1)) && !table.bell(Key::new(3, 1)));
        assert!(table.contains(k(1)), "the other computer's session of the same number stays");
    }

    fn shown(table: &SessionTable) -> Vec<Key> {
        table.all().into_iter().map(|(k, _)| k).collect()
    }

    /// D115 in the window's order: pinned — the end of the pinned rows,
    /// unpinned — the start of the others, whatever the creation order.
    #[test]
    fn a_pin_goes_to_the_line() {
        let mut table = table(&[1, 2, 3]);
        assert!(table.set_pinned(k(1), true));
        assert!(table.set_pinned(k(3), true));
        assert_eq!(shown(&table), vec![k(1), k(3), k(2)]);
        assert!(table.set_pinned(k(1), false));
        assert_eq!(shown(&table), vec![k(3), k(1), k(2)]);
        assert!(!table.set_pinned(k(9), true), "no such session");
        // Pinned elsewhere, heard from the daemon: to the line as well.
        table.upsert(HERE, SessionInfo { pinned: true, ..info(2) }, Notify::Never);
        assert_eq!(shown(&table), vec![k(3), k(2), k(1)]);
    }

    /// A row dragged across the line stays where it was dropped though the
    /// daemon says something older first — an agent's change sent before
    /// the `SetPinned` arrived — and then echoes the pin.
    #[test]
    fn a_drop_across_the_line_outlives_an_update_older_than_the_pin() {
        let mut table = table(&[1, 2, 3]);
        assert!(table.set_pinned(k(1), true));
        table.upsert(HERE, SessionInfo { pinned: true, ..info(1) }, Notify::Never);
        assert!(table.move_to(k(3), 0, true), "dropped first among the pinned");
        assert_eq!(shown(&table), vec![k(3), k(1), k(2)]);
        table.upsert(HERE, info(3), Notify::Never);
        assert_eq!(shown(&table), vec![k(3), k(1), k(2)], "the older update moved the row");
        table.upsert(HERE, SessionInfo { pinned: true, ..info(3) }, Notify::Never);
        assert_eq!(shown(&table), vec![k(3), k(1), k(2)], "the echo moved the row");
        // Unpinned elsewhere afterwards: a flip, to the line.
        table.upsert(HERE, info(3), Notify::Never);
        assert_eq!(shown(&table), vec![k(1), k(3), k(2)]);
    }

    /// D210: a row of another computer goes between two of this one's and
    /// stays there; a row crossing the line is pinned at its computer; a
    /// computer that comes back with fewer sessions loses only those.
    #[test]
    fn the_persons_order_mixes_computers() {
        let mut table = table(&[1, 2]);
        table.replace(3, vec![info(1)]);
        let far = Key::new(3, 1);
        assert_eq!(shown(&table), vec![k(1), k(2), far], "never placed: in the order they came");
        assert!(table.move_to(far, 1, false));
        assert_eq!(shown(&table), vec![k(1), far, k(2)]);
        assert!(table.move_to(k(2), 0, true), "onto the pinned side");
        assert_eq!(shown(&table), vec![k(2), k(1), far]);
        assert!(table.get(k(2)).unwrap().pinned);
        assert_eq!(table.pinned_count(), 1);
        // A new session of this machine: at the end.
        table.upsert(HERE, info(4), Notify::Never);
        assert_eq!(shown(&table), vec![k(2), k(1), far, k(4)]);
        // The far computer comes back without its session; the rest stays.
        table.replace(3, vec![]);
        assert_eq!(shown(&table), vec![k(2), k(1), k(4)]);
        assert!(!table.order().keys().contains(&far));
    }
}
