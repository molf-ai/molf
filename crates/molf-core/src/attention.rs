//! What agents ask of the person (S10, S11, MB9): a note when one starts
//! waiting or finishes, taken back once the person looked or the agent
//! moved on, and "seen" told to its daemon once per thing to see. The same
//! for the window, which knows what is in front of the person, and the
//! phone, which is told when the person opened a session.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    hash::Hash,
};

use molf_proto::{AgentInfo, AgentState, SessionInfo, Update};

use crate::sessions::Key;

/// What an agent asks of the person.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// An answer.
    Waiting,
    /// A look at what it finished.
    Done,
}

impl Ask {
    /// What this agent asks now, as long as the person has not seen it.
    pub fn of(agent: Option<&AgentInfo>) -> Option<Self> {
        match agent.filter(|a| !a.seen)?.state {
            AgentState::Waiting => Some(Ask::Waiting),
            // A turn that ended in an error ended too: the same note, its
            // own words (D299).
            AgentState::Done | AgentState::Failed => Some(Ask::Done),
            _ => None,
        }
    }

    /// A new request, worth one note: the agent moved into waiting or
    /// finished, unseen, or waits for something else now. A repeated report
    /// that changes nothing is not one.
    pub fn new_in(before: Option<&AgentInfo>, now: Option<&AgentInfo>) -> Option<Self> {
        let agent = now?;
        if before.map(asked) == Some(asked(agent)) {
            return None;
        }
        Self::of(Some(agent))
    }
}

/// What an agent asks, as far as a person would look again: the same state,
/// need and words again is the same request.
fn asked(agent: &AgentInfo) -> (AgentState, Option<molf_proto::AgentNeed>, Option<&str>) {
    (agent.state, agent.need, agent.message.as_deref())
}

/// Which requests become notes, as the person asked (`agent.notify`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Wanted {
    Never,
    Waiting,
    #[default]
    Done,
}

impl Wanted {
    fn wants(self, ask: Ask) -> bool {
        match ask {
            Ask::Waiting => matches!(self, Wanted::Waiting | Wanted::Done),
            Ask::Done => self == Wanted::Done,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Event<K: Key> {
    /// A host's whole list: nothing in it is news.
    Listed(K::HostId, Vec<SessionInfo>),
    Update(K::HostId, Update),
    Online(K::HostId, bool),
    Dropped(K::HostId),
    /// The session the person looks at now, in the window that has the
    /// desktop's focus, or none.
    Front(Option<K>),
    /// The person looked at this session: typed into it, opened it.
    Looked(K),
    Wanted(Wanted),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect<K: Key> {
    /// Say it: one note per session, replacing the one before.
    Note(K, Ask),
    /// Take the session's note back.
    Retract(K),
    /// Tell the daemon the person has seen it (P36).
    MarkSeen(K),
}

pub struct Attention<K: Key> {
    agents: HashMap<K, AgentInfo>,
    online: BTreeSet<K::HostId>,
    front: Option<K>,
    wanted: Wanted,
    /// `MarkSeen` sent and not yet answered by a change of the session:
    /// asking again on every look until then only floods the daemon.
    asked: HashSet<K>,
}

impl<K: Key> Default for Attention<K> {
    fn default() -> Self {
        Attention {
            agents: HashMap::new(),
            online: BTreeSet::new(),
            front: None,
            wanted: Wanted::default(),
            asked: HashSet::new(),
        }
    }
}

impl<K: Key + Hash> Attention<K> {
    /// What the agent of `key` asks now, unseen.
    pub fn ask(&self, key: &K) -> Option<Ask> {
        Ask::of(self.agents.get(key))
    }

    pub fn apply(&mut self, event: Event<K>) -> Vec<Effect<K>> {
        let mut out = Vec::new();
        match event {
            Event::Listed(host, sessions) => {
                let asking: Vec<K> = self
                    .agents
                    .iter()
                    .filter(|(k, agent)| k.host() == host && Ask::of(Some(agent)).is_some())
                    .map(|(k, _)| k.clone())
                    .collect();
                self.agents.retain(|k, _| k.host() != host);
                // A request made over the old connection may never be
                // answered.
                self.asked.retain(|k| k.host() != host);
                for session in sessions {
                    if let Some(agent) = session.agent {
                        self.agents.insert(K::new(host.clone(), session.id), agent);
                    }
                }
                // Answered elsewhere while the link was down — on the phone,
                // in another window — or gone: its note goes. Nothing in
                // the list is news.
                for key in asking {
                    if self.ask(&key).is_none() {
                        out.push(Effect::Retract(key));
                    }
                }
                if let Some(front) = self.front.clone() {
                    self.look(front, &mut out);
                }
            }
            Event::Update(host, Update::SessionAdded { session } | Update::SessionChanged { session }) => {
                self.changed(K::new(host, session.id), session.agent, &mut out)
            }
            Event::Update(host, Update::SessionRemoved { session }) => {
                let key = K::new(host, session);
                self.asked.remove(&key);
                if Ask::of(self.agents.remove(&key).as_ref()).is_some() {
                    out.push(Effect::Retract(key));
                }
            }
            Event::Update(..) => {}
            Event::Online(host, online) => {
                if online {
                    self.online.insert(host);
                } else {
                    self.online.remove(&host);
                }
            }
            Event::Dropped(host) => {
                self.online.remove(&host);
                self.asked.retain(|k| k.host() != host);
                let gone: Vec<K> = self.agents.keys().filter(|k| k.host() == host).cloned().collect();
                for key in gone {
                    if Ask::of(self.agents.remove(&key).as_ref()).is_some() {
                        out.push(Effect::Retract(key));
                    }
                }
            }
            Event::Front(front) => {
                self.front = front.clone();
                if let Some(front) = front {
                    self.look(front, &mut out);
                }
            }
            Event::Looked(key) => self.look(key, &mut out),
            Event::Wanted(wanted) => self.wanted = wanted,
        }
        out
    }

    fn changed(&mut self, key: K, agent: Option<AgentInfo>, out: &mut Vec<Effect<K>>) {
        let before = self.agents.get(&key);
        let news = Ask::new_in(before, agent.as_ref());
        let was = Ask::of(before);
        // The daemon has answered a `MarkSeen` once the session shows it,
        // or once the agent moved on: that is a new state to be seen.
        let answered = match (before, agent.as_ref()) {
            (_, None) => true,
            (_, Some(now)) if now.seen => true,
            (Some(was), Some(now)) => asked(was) != asked(now),
            (None, Some(_)) => false,
        };
        if answered {
            self.asked.remove(&key);
        }
        match agent {
            Some(agent) => self.agents.insert(key.clone(), agent),
            None => self.agents.remove(&key),
        };
        let looking = self.front.as_ref() == Some(&key);
        match news {
            // Unless the person is looking at that very session.
            Some(ask) if self.wanted.wants(ask) && !looking => out.push(Effect::Note(key.clone(), ask)),
            // Over: looked at, or moved on.
            None if was.is_some() && self.ask(&key).is_none() => out.push(Effect::Retract(key.clone())),
            _ => {}
        }
        if looking {
            self.look(key, out);
        }
    }

    /// Looked at: "finished" and "waiting" hold until then (S10).
    fn look(&mut self, key: K, out: &mut Vec<Effect<K>>) {
        let unseen = self.agents.get(&key).is_some_and(|a| !a.seen);
        if unseen && self.online.contains(&key.host()) && self.asked.insert(key.clone()) {
            out.push(Effect::MarkSeen(key));
        }
    }
}

#[cfg(test)]
mod tests {
    use molf_proto::{Lifecycle, SessionId, WirePath};

    use super::*;

    type K = (String, u64);

    fn with_agent(id: u64, state: AgentState, seen: bool) -> SessionInfo {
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
            agent: Some(AgentInfo {
                name: "claude-code".into(),
                state,
                need: None,
                message: None,
                progress: None,
                seen,
            }),
        }
    }

    fn changed(session: SessionInfo) -> Event<K> {
        Event::Update("a".into(), Update::SessionChanged { session })
    }

    fn k(id: u64) -> K {
        ("a".into(), id)
    }

    fn attention() -> Attention<K> {
        let mut attention = Attention::default();
        attention.apply(Event::Online("a".into(), true));
        attention
    }

    /// One note per transition, as configured; a repeated report is none;
    /// the note goes once the agent moves on.
    #[test]
    fn a_transition_is_news_once() {
        let mut a = attention();
        a.apply(changed(with_agent(1, AgentState::Working, false)));
        assert_eq!(a.apply(changed(with_agent(1, AgentState::Waiting, false))), [Effect::Note(k(1), Ask::Waiting)]);
        assert_eq!(a.apply(changed(with_agent(1, AgentState::Waiting, false))), [], "a repeated report");
        let mut asks_else = with_agent(1, AgentState::Waiting, false);
        asks_else.agent.as_mut().unwrap().message = Some("another question".into());
        assert_eq!(a.apply(changed(asks_else)), [Effect::Note(k(1), Ask::Waiting)]);
        assert_eq!(a.apply(changed(with_agent(1, AgentState::Working, false))), [Effect::Retract(k(1))]);
        a.apply(Event::Wanted(Wanted::Waiting));
        assert_eq!(a.apply(changed(with_agent(1, AgentState::Done, false))), [], "only waiting was asked for");
        assert_eq!(
            a.apply(Event::Update("a".into(), Update::SessionRemoved { session: SessionId(1) })),
            [Effect::Retract(k(1))]
        );
    }

    /// The session in front is not noted but seen, once until the daemon
    /// answers; a new turn is a new thing to see.
    #[test]
    fn what_the_person_looks_at_is_seen_once() {
        let mut a = attention();
        a.apply(changed(with_agent(1, AgentState::Working, false)));
        a.apply(Event::Front(Some(k(1))));
        assert_eq!(a.apply(changed(with_agent(1, AgentState::Done, false))), [Effect::MarkSeen(k(1))]);
        let mut titled = with_agent(1, AgentState::Done, false);
        titled.title = "vim".into();
        assert_eq!(a.apply(changed(titled)), [], "asked already");
        assert_eq!(a.apply(Event::Looked(k(1))), []);
        assert_eq!(a.apply(changed(with_agent(1, AgentState::Done, true))), [Effect::Retract(k(1))], "seen: over");
        a.apply(Event::Front(None));
        assert_eq!(a.apply(changed(with_agent(1, AgentState::Waiting, false))), [Effect::Note(k(1), Ask::Waiting)]);
        assert_eq!(a.apply(Event::Looked(k(1))), [Effect::MarkSeen(k(1))]);
        assert_eq!(a.apply(changed(with_agent(1, AgentState::Waiting, true))), [Effect::Retract(k(1))]);
    }

    /// A note of a request answered while the link was down goes with the
    /// list that comes after it.
    #[test]
    fn a_list_takes_back_what_was_answered_meanwhile() {
        let mut a = attention();
        a.apply(changed(with_agent(1, AgentState::Waiting, false)));
        a.apply(changed(with_agent(2, AgentState::Done, false)));
        let effects = a.apply(Event::Listed("a".into(), vec![with_agent(1, AgentState::Working, false)]));
        assert!(effects.contains(&Effect::Retract(k(1))) && effects.contains(&Effect::Retract(k(2))), "{effects:?}");
        assert_eq!(a.apply(changed(with_agent(1, AgentState::Working, false))), []);
    }

    /// Without the link nothing is told; the list after it asks anew.
    #[test]
    fn seen_waits_for_the_line() {
        let mut a = attention();
        a.apply(Event::Online("a".into(), false));
        a.apply(changed(with_agent(1, AgentState::Done, false)));
        assert_eq!(a.apply(Event::Looked(k(1))), []);
        a.apply(Event::Online("a".into(), true));
        a.apply(Event::Front(Some(k(1))));
        assert_eq!(
            a.apply(Event::Listed("a".into(), vec![with_agent(1, AgentState::Done, false)])),
            [Effect::MarkSeen(k(1))]
        );
    }
}
