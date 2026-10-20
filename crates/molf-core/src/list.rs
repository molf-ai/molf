//! The daemon's list of sessions as a client holds it (S3): the rows in
//! the order they came — creation — kept by the updates that change them.
//! Nothing here orders rows: the order a person sees is
//! [`Order`](crate::order::Order)'s alone (D210, D233).
//!
//! Like the replica of a screen, this is what every client does with the
//! updates and none of it draws anything: the window and the phone once
//! kept a copy each, and the copies drifted apart.

use std::collections::HashMap;

use molf_proto::{SessionId, SessionInfo};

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

    /// In the order they came: creation.
    pub fn all(&self) -> &[SessionInfo] {
        &self.sessions
    }

    pub fn position(&self, id: SessionId) -> Option<usize> {
        self.index.get(&id).copied()
    }

    fn reindex(&mut self) {
        self.index = self.sessions.iter().enumerate().map(|(at, s)| (s.id, at)).collect();
    }

    /// The whole list, as `Subscribe` answers it.
    pub fn replace(&mut self, sessions: Vec<SessionInfo>) {
        self.sessions = sessions;
        self.reindex();
    }

    /// Changed in place, or added at the end.
    pub fn upsert(&mut self, session: SessionInfo) {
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
        self.sessions.remove(at);
        self.reindex();
        true
    }

    /// The terminal's title, from `Meta` between two changes of the session.
    pub fn set_title(&mut self, id: SessionId, title: &str) {
        if let Some(at) = self.position(id) {
            self.sessions[at].title = title.to_string();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use molf_proto::{AgentInfo, AgentState, Lifecycle, WirePath};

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
            notice: None,
        }
    }

    fn with_agent(id: u64, state: AgentState) -> SessionInfo {
        SessionInfo {
            agent: Some(AgentInfo {
                name: "claude-code".into(),
                state,
                need: None,
                message: None,
                progress: None,
                seen: false,
            }),
            notice: None,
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

    /// The rows stay in the order they came: ordering is `Order`'s (D233).
    #[test]
    fn a_new_row_goes_to_the_end_and_nothing_moves() {
        let mut list = list(vec![info(1), info(2)]);
        list.upsert(info(3));
        list.upsert(info(4));
        assert_eq!(ids(&list), vec![1, 2, 3, 4]);
        assert_eq!(list.position(SessionId(4)), Some(3));
        list.upsert(with_agent(2, AgentState::Waiting));
        assert_eq!(ids(&list), vec![1, 2, 3, 4], "a change moves no row");
        assert_eq!(list.get(SessionId(2)).unwrap().agent.as_ref().unwrap().state, AgentState::Waiting);
    }

    #[test]
    fn a_vanished_row_is_gone() {
        let mut list = list(vec![info(1), info(2), info(3)]);
        assert!(list.remove(SessionId(1)));
        assert!(!list.remove(SessionId(1)), "gone already");
        assert_eq!(list.position(SessionId(3)), Some(1));
    }
}
