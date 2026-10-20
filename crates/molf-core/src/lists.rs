//! Every host's sessions and what their agents ask, held together
//! (D251, D259): a daemon's list, its updates, its link going up or down
//! and a host taken out are news to both automata, and they hear it
//! here — once, each in the order it needs. The window's table and the
//! phone's core hold the same one, the phone under the lock it already
//! has; whoever holds it carries out the effects after letting go.
//!
//! What only one of them hears — a pin, a row moved, the session in front,
//! a session looked at — goes through here too, so one `apply` is the way
//! in and one `Effect` the way out.

use molf_proto::{DaemonState, Update};

use crate::{
    attention::{self, Attention},
    sessions::{self, Key, Sessions},
};

#[derive(Debug, Clone)]
pub enum Event<K: Key> {
    /// A host's daemon as `Subscribe` answers it (D259): its whole
    /// list, and what else it holds, which neither automaton keeps.
    Synced(K::HostId, DaemonState),
    /// An update of a host's daemon.
    Update(K::HostId, Update),
    /// The link to a host serves, or no longer does: pins and "seen"
    /// wait for it (D244).
    Online(K::HostId, bool),
    /// A host is out of the client: its sessions and their notes with
    /// it.
    Dropped(K::HostId),
    /// For the list alone.
    Sessions(sessions::Event<K>),
    /// For the attention alone.
    Attention(attention::Event<K>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect<K: Key> {
    Sessions(sessions::Effect<K>),
    Attention(attention::Effect<K>),
}

pub struct Lists<K: Key> {
    sessions: Sessions<K>,
    attention: Attention<K>,
}

impl<K: Key> Default for Lists<K> {
    fn default() -> Self {
        Lists { sessions: Sessions::default(), attention: Attention::default() }
    }
}

impl<K: Key> Lists<K> {
    pub fn sessions(&self) -> &Sessions<K> {
        &self.sessions
    }

    /// The list for the window's layout, which brings the saved order back
    /// with the saved layout (`layout::Layout::restore`).
    pub fn sessions_mut(&mut self) -> &mut Sessions<K> {
        &mut self.sessions
    }

    pub fn attention(&self) -> &Attention<K> {
        &self.attention
    }

    /// The list's effects first, then the attention's.
    pub fn apply(&mut self, event: Event<K>) -> Vec<Effect<K>> {
        let (s, a) = match event {
            // What the agent wanted is read before the list is rewritten.
            Event::Synced(host, DaemonState { sessions: list, .. }) => {
                let a = self.attention.apply(attention::Event::Listed(host.clone(), list.clone()));
                (self.sessions.apply(sessions::Event::Listed(host, list)), a)
            }
            Event::Update(host, update) => {
                let a = self.attention.apply(attention::Event::Update(host.clone(), update.clone()));
                (self.sessions.apply(sessions::Event::Update(host, update)), a)
            }
            Event::Online(host, online) => (
                self.sessions.apply(sessions::Event::Online(host.clone(), online)),
                self.attention.apply(attention::Event::Online(host, online)),
            ),
            Event::Dropped(host) => (
                self.sessions.apply(sessions::Event::Dropped(host.clone())),
                self.attention.apply(attention::Event::Dropped(host)),
            ),
            Event::Sessions(event) => (self.sessions.apply(event), Vec::new()),
            Event::Attention(event) => (Vec::new(), self.attention.apply(event)),
        };
        s.into_iter().map(Effect::Sessions).chain(a.into_iter().map(Effect::Attention)).collect()
    }
}

#[cfg(test)]
mod tests {
    use molf_proto::{AgentInfo, AgentState, Lifecycle, SessionId, SessionInfo, WirePath};

    use super::*;
    use crate::attention::Ask;

    type K = (String, u64);

    fn info(id: u64, agent: Option<AgentState>) -> SessionInfo {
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
            agent: agent.map(|state| AgentInfo {
                background: 0,
                name: "claude".into(),
                state,
                what: None,
                seen: false,
            }),
            pinned: false,
            repo: None,
            ports: None,
            port_details: None,
            queued: Vec::new(),
            last_reply: None,
        }
    }

    /// A daemon's answer with this list and nothing else to say.
    fn synced(host: String, sessions: Vec<SessionInfo>) -> Event<K> {
        Event::Synced(host, DaemonState { sessions, ..Default::default() })
    }

    fn host() -> String {
        String::from("a")
    }

    fn notes(effects: &[Effect<K>]) -> Vec<attention::Effect<K>> {
        effects
            .iter()
            .filter_map(|e| match e {
                Effect::Attention(e) => Some(e.clone()),
                Effect::Sessions(_) => None,
            })
            .collect()
    }

    /// D251, D244: a list, its link and its updates reach both automata: a
    /// waiting agent in a list is no news, its change is; a pin waits for
    /// the link; the list's effects come before the attention's.
    #[test]
    fn a_daemons_news_reaches_the_list_and_the_attention() {
        let mut lists: Lists<K> = Lists::default();
        let effects = lists.apply(synced(host(), vec![info(1, Some(AgentState::Waiting)), info(2, None)]));
        assert!(notes(&effects).is_empty(), "nothing in a list is news");
        assert_eq!(lists.sessions().arranged().len(), 2);
        assert_eq!(lists.attention().ask(&(host(), 1)), Some(Ask::Waiting));

        let pin = sessions::Event::Pin((host(), 2), true);
        assert_eq!(lists.apply(Event::Sessions(pin.clone())), [Effect::Sessions(sessions::Effect::Refused(host()))]);
        lists.apply(Event::Online(host(), true));
        assert!(
            lists
                .apply(Event::Sessions(pin))
                .contains(&Effect::Sessions(sessions::Effect::SetPinned { key: (host(), 2), pinned: true }))
        );

        let effects =
            lists.apply(Event::Update(host(), Update::SessionChanged { session: info(2, Some(AgentState::Done)) }));
        assert_eq!(notes(&effects), [attention::Effect::Note((host(), 2), Ask::Done)]);
        let last_rows = effects.iter().rposition(|e| matches!(e, Effect::Sessions(_)));
        let first_note = effects.iter().position(|e| matches!(e, Effect::Attention(_)));
        assert!(last_rows < first_note, "{effects:?}");
    }

    /// The review of 2026-10-12: a list after the link was down takes back
    /// what was answered meanwhile; a host taken out takes its rows and
    /// notes with it.
    #[test]
    fn a_new_list_and_a_host_gone_take_their_notes_back() {
        let mut lists: Lists<K> = Lists::default();
        lists.apply(synced(host(), vec![info(1, Some(AgentState::Waiting)), info(2, Some(AgentState::Done))]));
        lists.apply(Event::Online(host(), true));
        lists.apply(Event::Online(host(), false));
        let effects =
            lists.apply(synced(host(), vec![info(1, Some(AgentState::Working)), info(2, Some(AgentState::Done))]));
        assert_eq!(notes(&effects), [attention::Effect::Retract((host(), 1))]);
        let effects = lists.apply(Event::Dropped(host()));
        assert_eq!(notes(&effects), [attention::Effect::Retract((host(), 2))]);
        assert!(effects.contains(&Effect::Sessions(sessions::Effect::Rows(host()))));
        assert!(lists.sessions().arranged().is_empty());
    }
}
