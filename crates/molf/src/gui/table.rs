//! The sessions as the window knows them: every host's list with the
//! person's order over it and the pin, and what agents ask of the person —
//! both held together by `molf_core::lists`, as the phone holds them — and
//! what is the window's alone beside them: when a session was last looked
//! at (S6), the bell dot of its tab (T10), and since when its agent has been
//! in the state it is in (D289).
//!
//! No GPUI here: what the core automata answer comes back as [`Change`]s,
//! which the shell carries out.
//!
//! A session is named by its [`Key`]: the host and that host's
//! daemon's id. Two daemons number their sessions independently, so the id
//! alone names nothing in a window that shows several (spec/remote.md RM9).

use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};

use molf_core::{
    attention::{self, Wanted},
    lists::{self, Lists},
    order::Order,
    sessions::{self, Sessions},
};
pub use molf_layout::SessionId as Key;
use molf_proto::{DaemonState, SessionId, SessionInfo, Update};
use molf_settings::gui::Notify;

/// Which host's daemon: the index the window gave it. 0 is this machine.
pub type HostId = u16;

/// This machine: its daemon is the one the window starts.
pub const LOCAL: HostId = 0;

/// A session of `host` as the window names it.
pub fn key(host: HostId, id: SessionId) -> Key {
    Key::new(host, id.0)
}

/// The daemon's id of a session the window names `key`.
pub fn wire(key: Key) -> SessionId {
    SessionId(key.id)
}

/// What the core automata said to do.
pub type Change = lists::Effect<Key>;

#[derive(Default)]
pub struct SessionTable {
    lists: Lists<Key>,
    /// Newest first: the order of the switcher.
    recent: Vec<Key>,
    /// A bell rang while the session's tab was not looked at.
    bells: HashSet<Key>,
    /// When the window saw a session's agent come into its state, or the
    /// session begin: what the list's "4m" is counted from. A session it
    /// found already there has none — the daemon keeps no times, and "now"
    /// for all of them would be a lie.
    since: HashMap<Key, Instant>,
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
        self.lists.sessions()
    }

    pub fn sessions_mut(&mut self) -> &mut Sessions<Key> {
        self.lists.sessions_mut()
    }

    pub fn get(&self, key: Key) -> Option<&SessionInfo> {
        self.sessions().get(&key)
    }

    pub fn contains(&self, key: Key) -> bool {
        self.sessions().contains(&key)
    }

    /// Every session, as the list shows them: the pinned first, in the
    /// person's order (D115, D210).
    pub fn all(&self) -> Vec<(Key, &SessionInfo)> {
        self.sessions().arranged().iter().filter_map(|k| Some((*k, self.get(*k)?))).collect()
    }

    /// One host's sessions, as its daemon lists them.
    pub fn of(&self, host: HostId) -> &[SessionInfo] {
        self.sessions().of(&host)
    }

    /// The person's order, for `windows.json`.
    pub fn order(&self) -> &Order<Key> {
        self.sessions().order()
    }

    /// Whether the link to `host` serves: pins and "seen" wait for it
    /// (D244).
    #[must_use]
    pub fn set_online(&mut self, host: HostId, online: bool) -> Vec<Change> {
        self.lists.apply(lists::Event::Online(host, online))
    }

    /// What the person looks at now, and which notes they want: facts the
    /// attention reads as it takes news in.
    #[must_use]
    pub fn looking(&mut self, front: Option<Key>, notify: Notify) -> Vec<Change> {
        let mut changes = self.lists.apply(lists::Event::Attention(attention::Event::Wanted(wanted(notify))));
        changes.extend(self.lists.apply(lists::Event::Attention(attention::Event::Front(front))));
        changes
    }

    /// The person looked at this session: typed into it.
    #[must_use]
    pub fn looked(&mut self, key: Key) -> Vec<Change> {
        self.lists.apply(lists::Event::Attention(attention::Event::Looked(key)))
    }

    /// What the window kept of sessions that are gone goes with them.
    fn forget_gone(&mut self) {
        let sessions = self.lists.sessions();
        self.recent.retain(|k| sessions.contains(k));
        self.bells.retain(|k| sessions.contains(k));
        self.since.retain(|k, _| sessions.contains(k));
    }

    /// A new picture from a daemon (a snapshot after connecting).
    #[must_use]
    pub fn replace(&mut self, host: HostId, state: DaemonState) -> Vec<Change> {
        let changes = self.lists.apply(lists::Event::Synced(host, state));
        self.forget_gone();
        changes
    }

    /// A host taken out of the window: its sessions with it.
    #[must_use]
    pub fn drop_host(&mut self, host: HostId) -> Vec<Change> {
        let changes = self.lists.apply(lists::Event::Dropped(host));
        self.forget_gone();
        changes
    }

    /// An update of a daemon's list: a session added, changed, gone, or
    /// its title.
    #[must_use]
    pub fn update(&mut self, host: HostId, update: &Update) -> Vec<Change> {
        // The agent's state before the update: a change of it starts the
        // clock; anything else that changed does not.
        let before = match update {
            Update::SessionChanged { session } => {
                Some(self.get(key(host, session.id)).and_then(|info| info.agent.as_ref().map(|agent| agent.state)))
            }
            _ => None,
        };
        let changes = self.lists.apply(lists::Event::Update(host, update.clone()));
        match update {
            Update::SessionRemoved { session } => {
                let gone = key(host, *session);
                self.recent.retain(|s| *s != gone);
                self.bells.remove(&gone);
                self.since.remove(&gone);
            }
            Update::SessionAdded { session } => {
                self.since.insert(key(host, session.id), Instant::now());
            }
            Update::SessionChanged { session } => {
                let state = session.agent.as_ref().map(|agent| agent.state);
                if before.is_some_and(|before| before != state) {
                    self.since.insert(key(host, session.id), Instant::now());
                }
            }
            _ => {}
        }
        changes
    }

    /// Since when the session's agent has been in its state, as far as this
    /// window saw it.
    pub fn since(&self, key: Key) -> Option<Instant> {
        self.since.get(&key).copied()
    }

    /// The row put by the person at `index` of the list — counted once it
    /// is taken out — into the section `pinned` names.
    #[must_use]
    pub fn place(&mut self, key: Key, index: usize, pinned: bool) -> Vec<Change> {
        self.arrange(sessions::Event::Place { key, index, pinned, among: None })
    }

    /// The row dragged to `to` of the list — counted with it still there —
    /// and let go, into the section `pinned` names.
    #[must_use]
    pub fn move_row(&mut self, key: Key, to: usize, pinned: bool) -> Vec<Change> {
        self.arrange(sessions::Event::Move { key, to, pinned, among: None })
    }

    /// A row's move the window's rules decided (`molf_core::window`).
    #[must_use]
    pub fn arrange(&mut self, event: sessions::Event<Key>) -> Vec<Change> {
        self.lists.apply(lists::Event::Sessions(event))
    }

    /// Pinned or not (D115).
    #[must_use]
    pub fn pin(&mut self, key: Key, pinned: bool) -> Vec<Change> {
        self.arrange(sessions::Event::Pin(key, pinned))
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
            repo: None,
            ports: None,
            port_details: None,
            queued: Vec::new(),
            last_reply: None,
        }
    }

    fn table(ids: &[u64]) -> SessionTable {
        let mut table = SessionTable::default();
        let sessions = ids.iter().map(|id| info(*id)).collect();
        let _ = table.replace(LOCAL, DaemonState { sessions, ..Default::default() });
        table
    }

    fn k(id: u64) -> Key {
        Key::new(LOCAL, id)
    }

    #[test]
    fn the_switcher_shows_the_last_looked_at_first() {
        let mut table = table(&[1, 2, 3]);
        table.touch(k(2));
        table.touch(k(3));
        table.touch(k(2));
        assert_eq!(table.by_recency().iter().map(|(_, s)| s.id.0).collect::<Vec<_>>(), vec![2, 3, 1]);
        let _ = table.update(LOCAL, &Update::SessionRemoved { session: SessionId(2) });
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
        let _ = table.replace(LOCAL, DaemonState { sessions: vec![info(1)], ..Default::default() });
        assert!(!table.bell(k(2)));
        table.ring(k(1));
        let _ = table.drop_host(LOCAL);
        assert!(!table.bell(k(1)));
    }

    /// D289: the clock of a row starts when the window sees the session
    /// begin or its agent change state; a session it found already there,
    /// and a change of anything else, start none.
    #[test]
    fn a_state_is_timed_from_when_it_was_seen_to_change() {
        let mut table = table(&[1]);
        assert!(table.since(k(1)).is_none(), "found there: no time");
        let mut renamed = info(1);
        renamed.name = "renamed".into();
        let _ = table.update(LOCAL, &Update::SessionChanged { session: renamed.clone() });
        assert!(table.since(k(1)).is_none(), "a new name is no new state");
        let mut working = renamed;
        working.agent = Some(molf_proto::AgentInfo {
            background: 0,
            name: "claude".into(),
            state: molf_proto::AgentState::Working,
            what: None,
            seen: true,
        });
        let _ = table.update(LOCAL, &Update::SessionChanged { session: working });
        assert!(table.since(k(1)).is_some(), "the agent started working");
        let _ = table.update(LOCAL, &Update::SessionAdded { session: info(2) });
        assert!(table.since(k(2)).is_some(), "begun while the window watched");
        let _ = table.update(LOCAL, &Update::SessionRemoved { session: SessionId(2) });
        assert!(table.since(k(2)).is_none());
    }
}
