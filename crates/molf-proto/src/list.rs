//! The daemon's list of sessions as a client holds it (S3, S11): the rows in
//! the daemon's order, kept by the updates that change them, and what an
//! agent's change asks of the person.
//!
//! Like the replica of a screen, this is what every client does with the
//! updates and none of it draws anything: the window and the phone once
//! kept a copy each, and the copies drifted apart on where a new pinned row
//! goes. The daemon's rule is the one here — it is the daemon's order.

use std::collections::HashMap;

use crate::{AgentInfo, AgentState, SessionId, SessionInfo, Update};

#[derive(Debug, Default, Clone)]
pub struct SessionList {
    /// In the list's order, as the daemon says it.
    sessions: Vec<SessionInfo>,
    /// Where each session is in `sessions`: every tab and row of every frame
    /// looks a session up, and the list changes far less often than that.
    index: HashMap<SessionId, usize>,
}

impl SessionList {
    pub fn get(&self, id: SessionId) -> Option<&SessionInfo> {
        self.index.get(&id).map(|at| &self.sessions[*at])
    }

    pub fn contains(&self, id: SessionId) -> bool {
        self.index.contains_key(&id)
    }

    /// In the list's order.
    pub fn all(&self) -> &[SessionInfo] {
        &self.sessions
    }

    pub fn len(&self) -> usize {
        self.sessions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    pub fn position(&self, id: SessionId) -> Option<usize> {
        self.index.get(&id).copied()
    }

    /// The incarnation input to this session is stamped with (PR12).
    pub fn incarnation(&self, id: SessionId) -> Option<u32> {
        self.get(id).map(|s| s.incarnation)
    }

    /// How many rows the pinned section holds: they are the first ones.
    pub fn pinned_count(&self) -> usize {
        self.sessions.iter().take_while(|s| s.pinned).count()
    }

    fn reindex(&mut self) {
        self.index = self.sessions.iter().enumerate().map(|(at, s)| (s.id, at)).collect();
    }

    /// The whole list, as `SubscribeSessions` answers it.
    pub fn replace(&mut self, sessions: Vec<SessionInfo>) {
        self.sessions = sessions;
        self.reindex();
    }

    /// Added or changed. A new row goes where the daemon puts it: at the end
    /// of its section, pinned ones first (D115). A row that changed sides
    /// stays put: the daemon's `SessionsReordered` follows at once.
    pub fn upsert(&mut self, session: SessionInfo) {
        match self.position(session.id) {
            Some(at) => self.sessions[at] = session,
            None => {
                let at = if session.pinned { self.pinned_count() } else { self.sessions.len() };
                self.sessions.insert(at, session);
                self.reindex();
            }
        }
    }

    pub fn remove(&mut self, id: SessionId) -> bool {
        let Some(at) = self.position(id) else { return false };
        self.sessions.remove(at);
        self.reindex();
        true
    }

    /// The daemon's order (S3). A session it does not name keeps its place
    /// after the named ones.
    pub fn reorder(&mut self, order: &[SessionId]) {
        let rank: HashMap<SessionId, usize> = order.iter().enumerate().map(|(i, id)| (*id, i)).collect();
        // Stable: sessions the order does not name keep theirs among
        // themselves.
        self.sessions.sort_by_key(|s| rank.get(&s.id).copied().unwrap_or(usize::MAX));
        self.reindex();
    }

    /// The row moved to `index` by the person, into the section `pinned`
    /// names: shown at once, before the daemon confirms it. Pinned rows come
    /// first whatever the index says, as at the daemon (D115). `false` when
    /// there is no such session.
    pub fn move_to(&mut self, id: SessionId, index: usize, pinned: bool) -> bool {
        let Some(from) = self.position(id) else { return false };
        let mut row = self.sessions.remove(from);
        row.pinned = pinned;
        self.sessions.insert(index.min(self.sessions.len()), row);
        // Stable: within each section the order stays the person's.
        self.sessions.sort_by_key(|s| !s.pinned);
        self.reindex();
        true
    }

    /// The terminal's title, from `Meta` between two changes of the session.
    pub fn set_title(&mut self, id: SessionId, title: &str) -> bool {
        let Some(at) = self.position(id) else { return false };
        let held = &mut self.sessions[at].title;
        if held == title {
            return false;
        }
        *held = title.to_string();
        true
    }

    /// An update of the list, applied; whether it was one. Everything else
    /// is left to the caller.
    pub fn apply(&mut self, update: &Update) -> bool {
        match update {
            Update::SessionAdded { session } | Update::SessionChanged { session } => {
                self.upsert(session.clone());
                true
            }
            Update::SessionRemoved { session } => self.remove(*session),
            Update::SessionsReordered { order } => {
                self.reorder(order);
                true
            }
            _ => false,
        }
    }
}

/// What an agent asks of the person (S11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attention {
    Waiting,
    Done,
}

impl Attention {
    /// What this agent asks now: an answer, or a look at what it finished,
    /// as long as the person has not seen it.
    pub fn of(agent: Option<&AgentInfo>) -> Option<Self> {
        match agent.filter(|a| !a.seen)?.state {
            AgentState::Waiting => Some(Attention::Waiting),
            AgentState::Done => Some(Attention::Done),
            _ => None,
        }
    }

    /// A new request, worth one notification: the agent moved into waiting
    /// or finished, unseen, or waits for something else now. A repeated hook
    /// that changes nothing is not one.
    pub fn new_in(before: Option<&SessionInfo>, now: &SessionInfo) -> Option<Self> {
        let agent = now.agent.as_ref()?;
        let was = before.and_then(|s| s.agent.as_ref()).map(|a| (a.state, &a.what));
        if was == Some((agent.state, &agent.what)) {
            return None;
        }
        Self::of(Some(agent))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Lifecycle, WirePath};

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
            lifecycle: Lifecycle::Running,
            agent: None,
            history_lost: false,
            pinned: false,
            resume: None,
            progress: None,
        }
    }

    fn pinned(id: u64) -> SessionInfo {
        SessionInfo { pinned: true, ..info(id) }
    }

    fn with_agent(id: u64, state: AgentState, seen: bool) -> SessionInfo {
        SessionInfo {
            agent: Some(AgentInfo { name: "claude".into(), state, what: None, seen, ask: None, since: None, chat: false }),
            ..info(id)
        }
    }

    fn list(sessions: Vec<SessionInfo>) -> SessionList {
        let mut list = SessionList::default();
        list.replace(sessions);
        list
    }

    fn ids(list: &SessionList) -> Vec<u64> {
        list.all().iter().map(|s| s.id.0).collect()
    }

    #[test]
    fn the_daemons_order_puts_unnamed_sessions_last_in_their_own_order() {
        let mut list = list(vec![info(1), info(2), info(3), info(4)]);
        list.reorder(&[SessionId(3), SessionId(1)]);
        assert_eq!(ids(&list), vec![3, 1, 2, 4]);
    }

    /// Where the daemon's registry puts it (`Registry::list`).
    #[test]
    fn a_new_row_goes_to_the_end_of_its_section() {
        let mut list = list(vec![pinned(1), info(2)]);
        assert!(list.apply(&Update::SessionAdded { session: info(3) }));
        assert!(list.apply(&Update::SessionAdded { session: pinned(4) }));
        assert_eq!(ids(&list), vec![1, 4, 2, 3]);
        assert_eq!(list.position(SessionId(2)), Some(2));
    }

    #[test]
    fn a_row_moves_at_once_and_a_vanished_one_does_not() {
        let mut list = list(vec![info(1), info(2), info(3)]);
        assert!(list.move_to(SessionId(3), 0, false));
        assert_eq!(ids(&list), vec![3, 1, 2]);
        assert!(list.move_to(SessionId(3), 99, false), "past the end is the end");
        assert_eq!(ids(&list), vec![1, 2, 3]);
        assert!(!list.move_to(SessionId(7), 0, false));
        assert!(list.apply(&Update::SessionRemoved { session: SessionId(1) }));
        assert!(!list.apply(&Update::SessionRemoved { session: SessionId(1) }), "gone already");
        assert_eq!(list.position(SessionId(3)), Some(1));
    }

    /// D115: a pinned row stays above the others wherever it is dropped, and
    /// an unpinned one below them.
    #[test]
    fn pinned_rows_lead_the_list() {
        let mut list = list(vec![info(1), info(2), info(3)]);
        assert!(list.move_to(SessionId(3), 2, true));
        assert_eq!(ids(&list), vec![3, 1, 2]);
        assert_eq!(list.pinned_count(), 1);
        assert!(list.move_to(SessionId(2), 0, false), "asked above the pinned row");
        assert_eq!(ids(&list), vec![3, 2, 1]);
        assert!(list.move_to(SessionId(1), 99, true), "asked below the others");
        assert_eq!(ids(&list), vec![3, 1, 2]);
        assert_eq!(list.pinned_count(), 2);
    }

    #[test]
    fn a_transition_is_news_once() {
        let working = with_agent(1, AgentState::Working, false);
        let waiting = with_agent(1, AgentState::Waiting, false);
        let done = with_agent(1, AgentState::Done, false);
        assert_eq!(Attention::new_in(Some(&working), &waiting), Some(Attention::Waiting));
        assert_eq!(Attention::new_in(Some(&waiting), &waiting), None, "a repeated hook");
        assert_eq!(Attention::new_in(Some(&waiting), &done), Some(Attention::Done));
        assert_eq!(Attention::new_in(None, &with_agent(1, AgentState::Waiting, true)), None, "seen already");
        let mut asks_else = waiting.clone();
        asks_else.agent.as_mut().unwrap().what = Some("another question".into());
        assert_eq!(Attention::new_in(Some(&waiting), &asks_else), Some(Attention::Waiting));
        assert_eq!(Attention::of(with_agent(1, AgentState::Waiting, true).agent.as_ref()), None);
    }
}
