//! The sessions as the window knows them: the daemon's list in its order
//! (S3), and what the window keeps per session beside it — when it was last
//! looked at (S6), the bell dot of its tab (T10), a `MarkSeen` on its way
//! (S10).
//!
//! No GPUI here, on purpose: every rule of the table is a plain function of
//! what came from the daemon and what the person did, and is tested as one.
//! The list itself is `molf_proto::SessionList`, the same one the phone
//! keeps; what sits beside it here is the window's alone.

use std::collections::{HashMap, HashSet};

pub use molf_proto::Attention;
use molf_proto::{SessionId, SessionInfo, SessionList};
use molf_settings::gui::Notify;

#[derive(Default)]
pub struct SessionTable {
    /// The daemon's list, in its order: the same copy the phone keeps.
    list: SessionList,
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
        self.list.get(id)
    }

    pub fn contains(&self, id: SessionId) -> bool {
        self.list.contains(id)
    }

    /// In the list's order.
    pub fn all(&self) -> &[SessionInfo] {
        self.list.all()
    }

    pub fn position(&self, id: SessionId) -> Option<usize> {
        self.list.position(id)
    }

    /// A new picture from the daemon (a snapshot after connecting): what the
    /// window kept for sessions that are gone goes with them.
    pub fn replace(&mut self, sessions: Vec<SessionInfo>) {
        self.list.replace(sessions);
        let list = &self.list;
        self.recent.retain(|id| list.contains(*id));
        self.bells.retain(|id| list.contains(*id));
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
        self.list.upsert(session);
        attention
    }

    pub fn remove(&mut self, id: SessionId) -> bool {
        self.recent.retain(|s| *s != id);
        self.bells.remove(&id);
        self.seen_asked.remove(&id);
        self.list.remove(id)
    }

    /// The terminal's title, kept for the tooltip and the switcher; never a
    /// name (S4).
    pub fn set_title(&mut self, id: SessionId, title: &str) {
        self.list.set_title(id, title);
    }

    /// The row moved by the person, shown before the daemon confirms it
    /// (`SessionList::move_to`).
    pub fn move_to(&mut self, id: SessionId, index: usize, pinned: bool) -> bool {
        self.list.move_to(id, index, pinned)
    }

    /// How many rows the pinned section holds: they are the first ones.
    pub fn pinned_count(&self) -> usize {
        self.list.pinned_count()
    }

    /// The daemon's order (S3).
    pub fn reorder(&mut self, order: &[SessionId]) {
        self.list.reorder(order);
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
        let mut sessions: Vec<&SessionInfo> = self.all().iter().collect();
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
        self.all().iter().filter(|s| s.agent.as_ref().is_some_and(|a| !a.seen)).map(|s| s.id)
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
            history_lost: false,
            pinned: false,
            resume: None,
            progress: None,
        }
    }

    fn with_agent(id: u64, state: AgentState, seen: bool) -> SessionInfo {
        SessionInfo {
            agent: Some(AgentInfo { name: "claude".into(), state, what: None, seen, ask: None, since: None, chat: false }),
            ..info(id)
        }
    }

    fn table(ids: &[u64]) -> SessionTable {
        let mut table = SessionTable::default();
        table.replace(ids.iter().map(|id| info(*id)).collect());
        table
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
