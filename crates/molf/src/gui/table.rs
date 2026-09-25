//! The sessions as the window knows them: the daemon's list in its order
//! (S3), and what the window keeps per session beside it — when it was last
//! looked at (S6), the bell dot of its tab (T10), a `MarkSeen` on its way
//! (S10).
//!
//! No GPUI here, on purpose: every rule of the table is a plain function of
//! what came from the daemon and what the person did, and is tested as one.
//! It lives in the window crate because the window is its only reader.

use std::collections::{HashMap, HashSet};

use molf_proto::{AgentState, SessionId, SessionInfo};
use molf_settings::gui::Notify;

/// A change of an agent that is worth a system notification (S11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attention {
    Waiting,
    Done,
}

#[derive(Default)]
pub struct SessionTable {
    /// In the list's order, as the daemon says it.
    sessions: Vec<SessionInfo>,
    /// Where each session is in `sessions`: every tab and row of every frame
    /// looks a session up, and the list changes far less often than that.
    index: HashMap<SessionId, usize>,
    /// Newest first: the order of the switcher.
    recent: Vec<SessionId>,
    /// A bell rang while the session's tab was not looked at.
    bells: HashSet<SessionId>,
    /// `MarkSeen` sent and not yet answered by a change of the session: asking
    /// again on every layout change until then only floods the daemon.
    seen_asked: HashSet<SessionId>,
}

impl SessionTable {
    pub fn get(&self, id: SessionId) -> Option<&SessionInfo> {
        self.index.get(&id).map(|at| &self.sessions[*at])
    }

    pub fn contains(&self, id: SessionId) -> bool {
        self.get(id).is_some()
    }

    /// In the list's order.
    pub fn all(&self) -> &[SessionInfo] {
        &self.sessions
    }

    pub fn position(&self, id: SessionId) -> Option<usize> {
        self.index.get(&id).copied()
    }

    fn reindex(&mut self) {
        self.index = self.sessions.iter().enumerate().map(|(at, s)| (s.id, at)).collect();
    }

    /// A new picture from the daemon (a snapshot after connecting): what the
    /// window kept for sessions that are gone goes with them.
    pub fn replace(&mut self, sessions: Vec<SessionInfo>) {
        self.sessions = sessions;
        self.reindex();
        let alive: HashSet<SessionId> = self.sessions.iter().map(|s| s.id).collect();
        self.recent.retain(|id| alive.contains(id));
        self.bells.retain(|id| alive.contains(id));
        // A request made over the old connection may never be answered.
        self.seen_asked.clear();
    }

    /// Added or changed. Returns what the change asks of the person, before
    /// anyone checks whether they are already looking.
    pub fn upsert(&mut self, session: SessionInfo, wanted: Notify) -> Option<Attention> {
        let before = self.get(session.id);
        let attention = attention(before, &session, wanted);
        // The daemon has answered a `MarkSeen` once the session shows it,
        // or once the agent moved on: that is a new state to be seen.
        let answered = match (before.and_then(|s| s.agent.as_ref()), session.agent.as_ref()) {
            (_, None) => true,
            (_, Some(now)) if now.seen => true,
            (Some(was), Some(now)) => (was.state, &was.what) != (now.state, &now.what),
            (None, Some(_)) => false,
        };
        if answered {
            self.seen_asked.remove(&session.id);
        }
        match self.position(session.id) {
            Some(at) => self.sessions[at] = session,
            None => {
                self.index.insert(session.id, self.sessions.len());
                self.sessions.push(session);
            }
        }
        attention
    }

    pub fn remove(&mut self, id: SessionId) -> bool {
        self.recent.retain(|s| *s != id);
        self.bells.remove(&id);
        self.seen_asked.remove(&id);
        let Some(at) = self.position(id) else { return false };
        self.sessions.remove(at);
        self.reindex();
        true
    }

    /// The terminal's title, kept for the tooltip and the switcher; never a
    /// name (S4).
    pub fn set_title(&mut self, id: SessionId, title: &str) {
        if let Some(at) = self.position(id) {
            self.sessions[at].title = title.to_string();
        }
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

    /// How many rows the pinned section holds: they are the first ones.
    pub fn pinned_count(&self) -> usize {
        self.sessions.iter().take_while(|s| s.pinned).count()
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

    /// Looked at now: first in the switcher.
    pub fn touch(&mut self, id: SessionId) {
        self.recent.retain(|s| *s != id);
        self.recent.insert(0, id);
    }

    pub fn recent(&self) -> &[SessionId] {
        &self.recent
    }

    /// Every session, the most recently looked at first; the ones never
    /// looked at after them, in the list's order.
    pub fn by_recency(&self) -> Vec<&SessionInfo> {
        let rank: HashMap<SessionId, usize> = self.recent.iter().enumerate().map(|(i, id)| (*id, i)).collect();
        let mut sessions: Vec<&SessionInfo> = self.sessions.iter().collect();
        sessions.sort_by_key(|s| rank.get(&s.id).copied().unwrap_or(usize::MAX));
        sessions
    }

    pub fn ring(&mut self, id: SessionId) {
        if self.contains(id) {
            self.bells.insert(id);
        }
    }

    /// Whether anything changed.
    pub fn silence(&mut self, id: SessionId) -> bool {
        self.bells.remove(&id)
    }

    pub fn bell(&self, id: SessionId) -> bool {
        self.bells.contains(&id)
    }

    /// Whether `MarkSeen` should go out for this session now: its agent has
    /// something unseen, and nobody asked yet. Counts as asked from here on.
    pub fn ask_seen(&mut self, id: SessionId) -> bool {
        let unseen = self.get(id).and_then(|s| s.agent.as_ref()).is_some_and(|a| !a.seen);
        unseen && self.seen_asked.insert(id)
    }

    /// Sessions whose agent has something the person has not seen.
    pub fn unseen(&self) -> impl Iterator<Item = SessionId> + '_ {
        self.sessions.iter().filter(|s| s.agent.as_ref().is_some_and(|a| !a.seen)).map(|s| s.id)
    }
}

/// One notification per transition into "waiting" or "finished" (S11), as far
/// as the person asked for them. A repeated hook that changes nothing is not a
/// new request, and what the person has seen already asks nothing.
pub fn attention(before: Option<&SessionInfo>, now: &SessionInfo, wanted: Notify) -> Option<Attention> {
    let agent = now.agent.as_ref()?;
    let was = before.and_then(|s| s.agent.as_ref()).map(|a| (a.state, &a.what));
    if was == Some((agent.state, &agent.what)) || agent.seen {
        return None;
    }
    match (agent.state, wanted) {
        (AgentState::Waiting, Notify::Waiting | Notify::Done) => Some(Attention::Waiting),
        (AgentState::Done, Notify::Done) => Some(Attention::Done),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use molf_proto::{AgentInfo, WirePath};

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
            history_lost: false,
            pinned: false,
        }
    }

    fn with_agent(id: u64, state: AgentState, seen: bool) -> SessionInfo {
        SessionInfo { agent: Some(AgentInfo { name: "claude".into(), state, what: None, seen }), ..info(id) }
    }

    fn table(ids: &[u64]) -> SessionTable {
        let mut table = SessionTable::default();
        table.replace(ids.iter().map(|id| info(*id)).collect());
        table
    }

    fn ids(sessions: &[SessionInfo]) -> Vec<u64> {
        sessions.iter().map(|s| s.id.0).collect()
    }

    #[test]
    fn the_daemons_order_puts_unnamed_sessions_last_in_their_own_order() {
        let mut table = table(&[1, 2, 3, 4]);
        table.reorder(&[SessionId(3), SessionId(1)]);
        assert_eq!(ids(table.all()), vec![3, 1, 2, 4]);
    }

    #[test]
    fn a_row_moves_at_once_and_a_vanished_one_does_not() {
        let mut table = table(&[1, 2, 3]);
        assert!(table.move_to(SessionId(3), 0, false));
        assert_eq!(ids(table.all()), vec![3, 1, 2]);
        assert!(table.move_to(SessionId(3), 99, false), "past the end is the end");
        assert_eq!(ids(table.all()), vec![1, 2, 3]);
        assert!(!table.move_to(SessionId(7), 0, false));
        assert_eq!(table.get(SessionId(3)).map(|s| s.id), Some(SessionId(3)), "found where it went");
        assert!(table.remove(SessionId(1)));
        assert_eq!(table.position(SessionId(3)), Some(1));
    }

    /// D115: a pinned row stays above the others wherever it is dropped, and
    /// an unpinned one below them.
    #[test]
    fn pinned_rows_lead_the_table() {
        let mut table = table(&[1, 2, 3]);
        assert!(table.move_to(SessionId(3), 2, true));
        assert_eq!(ids(table.all()), vec![3, 1, 2]);
        assert_eq!(table.pinned_count(), 1);
        assert!(table.move_to(SessionId(2), 0, false), "asked above the pinned row");
        assert_eq!(ids(table.all()), vec![3, 2, 1]);
        assert!(table.move_to(SessionId(1), 99, true), "asked below the others");
        assert_eq!(ids(table.all()), vec![3, 1, 2]);
        assert_eq!(table.pinned_count(), 2);
    }

    #[test]
    fn the_switcher_shows_the_last_looked_at_first() {
        let mut table = table(&[1, 2, 3]);
        table.touch(SessionId(2));
        table.touch(SessionId(3));
        table.touch(SessionId(2));
        assert_eq!(table.by_recency().iter().map(|s| s.id.0).collect::<Vec<_>>(), vec![2, 3, 1]);
        table.remove(SessionId(2));
        assert_eq!(table.recent(), &[SessionId(3)]);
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
        table.upsert(with_agent(1, AgentState::Done, false), Notify::Done);
        assert!(table.ask_seen(SessionId(1)));
        assert!(!table.ask_seen(SessionId(1)), "asked already");
        // A change that is not the answer — the title — does not ask again.
        let mut titled = with_agent(1, AgentState::Done, false);
        titled.title = "vim".into();
        table.upsert(titled, Notify::Done);
        assert!(!table.ask_seen(SessionId(1)));
        // The answer: seen. Nothing to ask.
        table.upsert(with_agent(1, AgentState::Done, true), Notify::Done);
        assert!(!table.ask_seen(SessionId(1)));
        // A new turn is a new state to be seen.
        table.upsert(with_agent(1, AgentState::Waiting, false), Notify::Done);
        assert!(table.ask_seen(SessionId(1)));
    }

    #[test]
    fn a_bell_is_kept_until_silenced_and_goes_with_its_session() {
        let mut table = table(&[1, 2]);
        table.ring(SessionId(1));
        table.ring(SessionId(9));
        assert!(table.bell(SessionId(1)));
        assert!(!table.bell(SessionId(9)), "no such session");
        assert!(table.silence(SessionId(1)));
        assert!(!table.silence(SessionId(1)));
        table.ring(SessionId(2));
        table.replace(vec![info(1)]);
        assert!(!table.bell(SessionId(2)));
    }
}
