//! The sessions as the window knows them: every computer's list with the
//! person's order over it and the pin (`molf_core::sessions`), what agents
//! ask of the person (`molf_core::attention`) — both the phone's too — and
//! what is the window's alone beside them: when a session was last looked
//! at (S6) and the bell dot of its tab (T10).
//!
//! No GPUI here: what the core automata answer comes back as [`Change`]s,
//! which the shell carries out.
//!
//! A session is named by its [`Key`]: the computer and that computer's
//! daemon's id. Two daemons number their sessions independently, so the id
//! alone names nothing in a window that shows several (spec/remote.md RM9).

use std::collections::{HashMap, HashSet};

use molf_core::{
    attention::{self, Attention, Wanted},
    order::Order,
    sessions::{self, Sessions},
};
pub use molf_layout::SessionId as Key;
use molf_proto::{SessionId, SessionInfo, Update};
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

/// What the core automata said to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Sessions(sessions::Effect<Key>),
    Attention(attention::Effect<Key>),
}

#[derive(Default)]
pub struct SessionTable {
    sessions: Sessions<Key>,
    attention: Attention<Key>,
    /// Newest first: the order of the switcher.
    recent: Vec<Key>,
    /// A bell rang while the session's tab was not looked at.
    bells: HashSet<Key>,
}

fn changes(s: Vec<sessions::Effect<Key>>, a: Vec<attention::Effect<Key>>) -> Vec<Change> {
    s.into_iter().map(Change::Sessions).chain(a.into_iter().map(Change::Attention)).collect()
}

/// `agent.notify` as the core reads it.
fn wanted(notify: Notify) -> Wanted {
    match notify {
        Notify::Never => Wanted::Never,
        Notify::Waiting => Wanted::Waiting,
        Notify::Done => Wanted::Done,
    }
}

impl SessionTable {
    /// The list as the core holds it, for the layout to follow.
    pub fn sessions(&self) -> &Sessions<Key> {
        &self.sessions
    }

    pub fn sessions_mut(&mut self) -> &mut Sessions<Key> {
        &mut self.sessions
    }

    pub fn get(&self, key: Key) -> Option<&SessionInfo> {
        self.sessions.get(&key)
    }

    pub fn contains(&self, key: Key) -> bool {
        self.sessions.contains(&key)
    }

    /// Every session, as the list shows them: the pinned first, in the
    /// person's order (D115, D210).
    pub fn all(&self) -> Vec<(Key, &SessionInfo)> {
        self.sessions.arranged().iter().filter_map(|k| Some((*k, self.get(*k)?))).collect()
    }

    /// One computer's sessions, as its daemon lists them.
    pub fn of(&self, computer: Computer) -> &[SessionInfo] {
        self.sessions.of(&computer)
    }

    /// How many rows are pinned: they are the list's first.
    pub fn pinned_count(&self) -> usize {
        self.sessions.pinned_count()
    }

    /// The person's order, for `windows.json`.
    pub fn order(&self) -> &Order<Key> {
        self.sessions.order()
    }

    /// Whether the line to `computer` serves: pins and "seen" wait for it
    /// (D244).
    #[must_use]
    pub fn set_online(&mut self, computer: Computer, online: bool) -> Vec<Change> {
        let s = self.sessions.apply(sessions::Event::Online(computer, online));
        changes(s, self.attention.apply(attention::Event::Online(computer, online)))
    }

    /// What the person looks at now, and which notes they want: facts the
    /// attention reads as it takes news in.
    #[must_use]
    pub fn looking(&mut self, front: Option<Key>, notify: Notify) -> Vec<Change> {
        let mut a = self.attention.apply(attention::Event::Wanted(wanted(notify)));
        a.extend(self.attention.apply(attention::Event::Front(front)));
        changes(Vec::new(), a)
    }

    /// The person looked at this session: typed into it.
    #[must_use]
    pub fn looked(&mut self, key: Key) -> Vec<Change> {
        changes(Vec::new(), self.attention.apply(attention::Event::Looked(key)))
    }

    /// What the window kept of sessions that are gone goes with them.
    fn forget_gone(&mut self) {
        let sessions = &self.sessions;
        self.recent.retain(|k| sessions.contains(k));
        self.bells.retain(|k| sessions.contains(k));
    }

    /// A new picture from a daemon (a snapshot after connecting).
    #[must_use]
    pub fn replace(&mut self, computer: Computer, list: Vec<SessionInfo>) -> Vec<Change> {
        let a = self.attention.apply(attention::Event::Listed(computer, list.clone()));
        let s = self.sessions.apply(sessions::Event::Listed(computer, list));
        self.forget_gone();
        changes(s, a)
    }

    /// A computer taken out of the window: its sessions with it.
    #[must_use]
    pub fn drop_computer(&mut self, computer: Computer) -> Vec<Change> {
        let s = self.sessions.apply(sessions::Event::Dropped(computer));
        let a = self.attention.apply(attention::Event::Dropped(computer));
        self.forget_gone();
        changes(s, a)
    }

    /// An update of a daemon's list: a session added, changed, gone, or
    /// its title.
    #[must_use]
    pub fn update(&mut self, computer: Computer, update: &Update) -> Vec<Change> {
        let a = self.attention.apply(attention::Event::Update(computer, update.clone()));
        let s = self.sessions.apply(sessions::Event::Update(computer, update.clone()));
        if let Update::SessionRemoved { session } = update {
            let gone = key(computer, *session);
            self.recent.retain(|s| *s != gone);
            self.bells.remove(&gone);
        }
        changes(s, a)
    }

    /// The row put by the person at `index` of the list — counted once it
    /// is taken out — into the section `pinned` names.
    #[must_use]
    pub fn place(&mut self, key: Key, index: usize, pinned: bool) -> Vec<Change> {
        changes(self.sessions.apply(sessions::Event::Place { key, index, pinned, among: None }), Vec::new())
    }

    /// The row dragged to `to` of the list — counted with it still there —
    /// and let go, into the section `pinned` names.
    #[must_use]
    pub fn move_row(&mut self, key: Key, to: usize, pinned: bool) -> Vec<Change> {
        changes(self.sessions.apply(sessions::Event::Move { key, to, pinned, among: None }), Vec::new())
    }

    /// A row's move the window's rules decided (`molf_core::window`).
    #[must_use]
    pub fn arrange(&mut self, event: sessions::Event<Key>) -> Vec<Change> {
        changes(self.sessions.apply(event), Vec::new())
    }

    /// Pinned or not (D115).
    #[must_use]
    pub fn pin(&mut self, key: Key, pinned: bool) -> Vec<Change> {
        changes(self.sessions.apply(sessions::Event::Pin(key, pinned)), Vec::new())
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
    /// looked at after them, in the list's order.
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(id: u64) -> SessionInfo {
        SessionInfo {
            id: SessionId(id),
            incarnation: 1,
            name: format!("s{id}"),
            user_name: None,
            cwd: molf_proto::WirePath::new("/"),
            title: String::new(),
            cols: 80,
            rows: 24,
            lifecycle: molf_proto::Lifecycle::Running,
            agent: None,
            pinned: false,
        }
    }

    fn table(ids: &[u64]) -> SessionTable {
        let mut table = SessionTable::default();
        let _ = table.replace(HERE, ids.iter().map(|id| info(*id)).collect());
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
        let _ = table.update(HERE, &Update::SessionRemoved { session: SessionId(2) });
        assert_eq!(table.recent(), &[k(3)]);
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
        let _ = table.replace(HERE, vec![info(1)]);
        assert!(!table.bell(k(2)));
        table.ring(k(1));
        let _ = table.drop_computer(HERE);
        assert!(!table.bell(k(1)));
    }
}
