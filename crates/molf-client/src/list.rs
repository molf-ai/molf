//! The daemon's list of sessions as a client holds it (S3, S11): the rows in
//! the order they came — creation — kept by the updates that change them,
//! and what an agent's change asks of the person. Nothing here orders rows:
//! the order a person sees, the line between pinned and the rest included,
//! is [`Order`](crate::Order)'s alone (D210, D233).
//!
//! Like the replica of a screen, this is what every client does with the
//! updates and none of it draws anything: the window and the phone once
//! kept a copy each, and the copies drifted apart.

use std::collections::HashMap;

use molf_proto::{AgentInfo, AgentState, SessionId, SessionInfo, Update};

#[derive(Debug, Default, Clone)]
pub struct SessionList {
    /// In the list's order, as the daemon says it.
    sessions: Vec<SessionInfo>,
    /// Where each session is in `sessions`: every tab and row of every frame
    /// looks a session up, and the list changes far less often than that.
    index: HashMap<SessionId, usize>,
    /// Pins this client set and the daemon has not yet echoed. An update
    /// that left the daemon before the `SetPinned` did carries the old flag:
    /// it is no change of side, and the row stays where the person put it.
    /// The echo clears it; so do a new snapshot and the session's end —
    /// the daemon refuses `SetPinned` only for a session it does not have.
    pending: HashMap<SessionId, bool>,
}

impl SessionList {
    pub fn get(&self, id: SessionId) -> Option<&SessionInfo> {
        self.index.get(&id).map(|at| &self.sessions[*at])
    }

    pub fn contains(&self, id: SessionId) -> bool {
        self.index.contains_key(&id)
    }

    /// In the order they came: creation.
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

    /// How many rows are pinned.
    pub fn pinned_count(&self) -> usize {
        self.sessions.iter().filter(|s| s.pinned).count()
    }

    fn reindex(&mut self) {
        self.index = self.sessions.iter().enumerate().map(|(at, s)| (s.id, at)).collect();
    }

    /// The whole list, as `SubscribeSessions` answers it.
    pub fn replace(&mut self, sessions: Vec<SessionInfo>) {
        self.sessions = sessions;
        self.pending.clear();
        self.reindex();
    }

    /// Whether `session`, as the daemon now says it, moves the row to the
    /// other side: a pin from elsewhere. This client's own pin, shown
    /// before the daemon's echo, and an update older than it, are not one.
    pub fn flips(&self, session: &SessionInfo) -> bool {
        !self.pending.contains_key(&session.id) && self.get(session.id).is_some_and(|b| b.pinned != session.pinned)
    }

    /// Changed in place, or added at the end. A pin still on its way keeps
    /// its flag over an update older than it.
    pub fn upsert(&mut self, mut session: SessionInfo) {
        if let Some(&pinned) = self.pending.get(&session.id) {
            if session.pinned == pinned {
                self.pending.remove(&session.id);
            } else {
                session.pinned = pinned;
            }
        }
        match self.position(session.id) {
            Some(at) => self.sessions[at] = session,
            None => {
                self.index.insert(session.id, self.sessions.len());
                self.sessions.push(session);
            }
        }
    }

    pub fn remove(&mut self, id: SessionId) -> bool {
        let Some(at) = self.position(id) else { return false };
        self.pending.remove(&id);
        self.sessions.remove(at);
        self.reindex();
        true
    }

    /// Pinned or not, shown at once, before the daemon confirms it; where
    /// the row then stands is [`Order::pin`](crate::Order::pin)'s. Kept as
    /// pending until the daemon echoes it (see `pending`). `false` when
    /// there is no such session.
    pub fn set_pinned(&mut self, id: SessionId, pinned: bool) -> bool {
        let Some(at) = self.position(id) else { return false };
        if self.sessions[at].pinned != pinned {
            self.sessions[at].pinned = pinned;
            self.pending.insert(id, pinned);
        }
        true
    }

    /// The terminal's title, from `Meta` between two changes of the session.
    pub fn set_title(&mut self, id: SessionId, title: &str) {
        if let Some(at) = self.position(id) {
            self.sessions[at].title = title.to_string();
        }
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
    use molf_proto::{Lifecycle, WirePath};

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
            pinned: false,
        }
    }

    fn pinned(id: u64) -> SessionInfo {
        SessionInfo { pinned: true, ..info(id) }
    }

    fn with_agent(id: u64, state: AgentState, seen: bool) -> SessionInfo {
        SessionInfo { agent: Some(AgentInfo { name: "claude".into(), state, what: None, seen }), ..info(id) }
    }

    fn list(sessions: Vec<SessionInfo>) -> SessionList {
        let mut list = SessionList::default();
        list.replace(sessions);
        list
    }

    fn ids(list: &SessionList) -> Vec<u64> {
        list.all().iter().map(|s| s.id.0).collect()
    }

    /// A pin set here and an update that left the daemon before it: the
    /// old flag is no change of side, the echo clears the wait, and a pin
    /// from elsewhere after it is a flip again.
    #[test]
    fn an_update_older_than_a_pin_set_here_does_not_undo_it() {
        let mut list = list(vec![info(1), with_agent(2, AgentState::Working, false)]);
        assert!(list.set_pinned(SessionId(2), true));
        let stale = with_agent(2, AgentState::Waiting, false);
        assert!(!list.flips(&stale), "an older update is no flip");
        list.upsert(stale);
        assert!(list.get(SessionId(2)).unwrap().pinned, "the pin set here stays");
        assert_eq!(list.get(SessionId(2)).unwrap().agent.as_ref().unwrap().state, AgentState::Waiting);
        let echo = SessionInfo { pinned: true, ..with_agent(2, AgentState::Waiting, false) };
        assert!(!list.flips(&echo), "the echo is no flip");
        list.upsert(echo);
        let elsewhere = with_agent(2, AgentState::Waiting, false);
        assert!(list.flips(&elsewhere), "unpinned elsewhere after the echo");
        list.upsert(elsewhere);
        assert!(!list.get(SessionId(2)).unwrap().pinned);
    }

    /// The rows stay in the order they came, pinned or not: ordering is
    /// `Order`'s (D233).
    #[test]
    fn a_new_row_goes_to_the_end_and_nothing_moves() {
        let mut list = list(vec![pinned(1), info(2)]);
        assert!(list.apply(&Update::SessionAdded { session: info(3) }));
        assert!(list.apply(&Update::SessionAdded { session: pinned(4) }));
        assert_eq!(ids(&list), vec![1, 2, 3, 4]);
        assert_eq!(list.position(SessionId(4)), Some(3));
        assert!(list.apply(&Update::SessionChanged { session: pinned(2) }));
        assert_eq!(ids(&list), vec![1, 2, 3, 4], "a pin moves no row here");
        assert_eq!(list.pinned_count(), 3);
    }

    #[test]
    fn a_pin_shows_at_once_and_a_vanished_row_is_gone() {
        let mut list = list(vec![info(1), info(2), info(3)]);
        assert!(list.set_pinned(SessionId(3), true));
        assert!(list.get(SessionId(3)).unwrap().pinned);
        assert!(!list.set_pinned(SessionId(7), true));
        assert!(list.apply(&Update::SessionRemoved { session: SessionId(1) }));
        assert!(!list.apply(&Update::SessionRemoved { session: SessionId(1) }), "gone already");
        assert_eq!(list.position(SessionId(3)), Some(1));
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
