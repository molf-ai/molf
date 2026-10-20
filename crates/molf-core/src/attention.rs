//! What agents and programs ask of the person (S10, S11, MB9, D300): a
//! note when an agent starts waiting or finishes, or a program asks for
//! one, taken back once the person looked or the agent moved on, and
//! "seen" told to its daemon once per thing to see. One note per session:
//! the newest request replaces the one before (D157). The same for the
//! window, which knows what is in front of the person, and the phone, which
//! is told when the person opened a session.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    hash::Hash,
};

use molf_proto::{AgentInfo, AgentNeed, AgentState, ProgramNotice, SessionInfo, Update};

use crate::sessions::Key;

/// What a session asks of the person.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// An answer to its agent.
    Waiting,
    /// A look at what its agent finished, or how it failed.
    Done,
    /// A look at what a program in it said (OSC 9, OSC 777).
    Notice,
}

/// What a session asks with, as far as attention goes: its agent and its
/// program's notice.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Asking {
    agent: Option<AgentInfo>,
    notice: Option<ProgramNotice>,
}

impl Asking {
    fn of(session: &SessionInfo) -> Option<Self> {
        let asking = Asking { agent: session.agent.clone(), notice: session.notice.as_deref().cloned() };
        (asking != Asking::default()).then_some(asking)
    }

    /// What it asks now, as long as the person has not seen it: the agent
    /// first, since it is the one that waits.
    fn ask(&self) -> Option<Ask> {
        agent_ask(self.agent.as_ref()).or(self.notice.as_ref().map(|_| Ask::Notice))
    }

    fn unseen(&self) -> bool {
        self.agent.as_ref().is_some_and(|a| !a.seen) || self.notice.is_some()
    }
}

/// What this agent asks now, as long as the person has not seen it.
fn agent_ask(agent: Option<&AgentInfo>) -> Option<Ask> {
    match agent.filter(|a| !a.seen)?.state {
        AgentState::Waiting => Some(Ask::Waiting),
        // A turn that ended in an error ended too: the same note, its own
        // words (D299).
        AgentState::Done | AgentState::Failed => Some(Ask::Done),
        _ => None,
    }
}

/// What an agent asks, as far as a person would look again: the same state,
/// need and words again is the same request.
fn asked(agent: &AgentInfo) -> (AgentState, Option<AgentNeed>, Option<&str>) {
    (agent.state, agent.need, agent.message.as_deref())
}

/// A new request, worth one note: the agent moved into waiting or finished,
/// unseen, or waits for something else now; or a program said something
/// new. A repeated report that changes nothing is not one.
fn news(before: Option<&Asking>, now: Option<&Asking>) -> Option<Ask> {
    let now = now?;
    let agent_before = before.and_then(|b| b.agent.as_ref()).map(asked);
    let agent_news = (now.agent.as_ref().map(asked) != agent_before).then(|| agent_ask(now.agent.as_ref())).flatten();
    let notice_news =
        (now.notice.is_some() && now.notice.as_ref() != before.and_then(|b| b.notice.as_ref())).then_some(Ask::Notice);
    agent_news.or(notice_news)
}

/// Which agents' requests become notes, as the person asked (`agent.notify`).
/// A program's notices are the daemon's to let through or not
/// (`terminal.notifications`).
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
            Ask::Notice => true,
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
    sessions: HashMap<K, Asking>,
    /// Hosts whose daemon said another client is the one to notify (D300):
    /// their requests show as dots here, not as notes.
    elsewhere: BTreeSet<K::HostId>,
    /// Sessions whose note is up on this client.
    noted: HashSet<K>,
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
            sessions: HashMap::new(),
            elsewhere: BTreeSet::new(),
            noted: HashSet::new(),
            online: BTreeSet::new(),
            front: None,
            wanted: Wanted::default(),
            asked: HashSet::new(),
        }
    }
}

impl<K: Key + Hash> Attention<K> {
    /// What the session of `key` asks now, unseen.
    pub fn ask(&self, key: &K) -> Option<Ask> {
        self.sessions.get(key)?.ask()
    }

    pub fn apply(&mut self, event: Event<K>) -> Vec<Effect<K>> {
        let mut out = Vec::new();
        match event {
            Event::Listed(host, sessions) => {
                let asking: Vec<K> = self
                    .sessions
                    .iter()
                    .filter(|(k, asking)| k.host() == host && asking.ask().is_some())
                    .map(|(k, _)| k.clone())
                    .collect();
                self.sessions.retain(|k, _| k.host() != host);
                // A request made over the old connection may never be
                // answered.
                self.asked.retain(|k| k.host() != host);
                for session in sessions {
                    if let Some(asking) = Asking::of(&session) {
                        self.sessions.insert(K::new(host.clone(), session.id), asking);
                    }
                }
                // Answered elsewhere while the link was down — on the phone,
                // in another window — or gone: its note goes. Nothing in
                // the list is news.
                for key in asking {
                    if self.ask(&key).is_none() {
                        {
                            self.noted.remove(&key);
                            out.push(Effect::Retract(key));
                        }
                    }
                }
                if let Some(front) = self.front.clone() {
                    self.look(front, &mut out);
                }
            }
            Event::Update(host, Update::SessionAdded { session } | Update::SessionChanged { session }) => {
                let key = K::new(host, session.id);
                self.changed(key, Asking::of(&session), &mut out)
            }
            Event::Update(host, Update::SessionRemoved { session }) => {
                let key = K::new(host, session);
                self.asked.remove(&key);
                if self.sessions.remove(&key).and_then(|a| a.ask()).is_some() {
                    {
                        self.noted.remove(&key);
                        out.push(Effect::Retract(key));
                    }
                }
            }
            Event::Update(host, Update::Presence { notify }) => {
                if notify {
                    // The person left the device they were at: what waits
                    // and was told only there is told here now.
                    if self.elsewhere.remove(&host) {
                        let pending: Vec<(K, Ask)> = self
                            .sessions
                            .iter()
                            .filter(|(k, _)| {
                                k.host() == host && !self.noted.contains(*k) && self.front.as_ref() != Some(*k)
                            })
                            .filter_map(|(k, asking)| asking.ask().map(|ask| (k.clone(), ask)))
                            .filter(|(_, ask)| self.wanted.wants(*ask))
                            .collect();
                        for (key, ask) in pending {
                            self.noted.insert(key.clone());
                            out.push(Effect::Note(key, ask));
                        }
                    }
                } else {
                    self.elsewhere.insert(host);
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
                // A new connection hears again which client notifies.
                self.elsewhere.remove(&host);
                self.asked.retain(|k| k.host() != host);
                let gone: Vec<K> = self.sessions.keys().filter(|k| k.host() == host).cloned().collect();
                for key in gone {
                    if self.sessions.remove(&key).and_then(|a| a.ask()).is_some() {
                        {
                            self.noted.remove(&key);
                            out.push(Effect::Retract(key));
                        }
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

    fn changed(&mut self, key: K, now: Option<Asking>, out: &mut Vec<Effect<K>>) {
        let before = self.sessions.get(&key);
        let news = news(before, now.as_ref());
        let was = before.and_then(|b| b.ask());
        // The daemon has answered a `MarkSeen` once the session shows it,
        // or once something new arrived: that is a new state to be seen.
        let answered = match (before, now.as_ref()) {
            (_, None) => true,
            (_, Some(now)) if !now.unseen() => true,
            (Some(was), Some(now)) => {
                was.agent.as_ref().map(asked) != now.agent.as_ref().map(asked) || was.notice != now.notice
            }
            (None, Some(_)) => false,
        };
        if answered {
            self.asked.remove(&key);
        }
        match now {
            Some(now) => self.sessions.insert(key.clone(), now),
            None => self.sessions.remove(&key),
        };
        let looking = self.front.as_ref() == Some(&key);
        let here = !self.elsewhere.contains(&key.host());
        match news {
            // Unless the person is looking at that very session, or is at
            // another device (D300).
            Some(ask) if self.wanted.wants(ask) && !looking && here => {
                self.noted.insert(key.clone());
                out.push(Effect::Note(key.clone(), ask))
            }
            // Over: looked at, or moved on.
            None if was.is_some() && self.ask(&key).is_none() => {
                self.noted.remove(&key);
                out.push(Effect::Retract(key.clone()))
            }
            _ => {}
        }
        if looking {
            self.look(key, out);
        }
    }

    /// Looked at: "finished", "waiting" and a program's notice hold until
    /// then (S10).
    fn look(&mut self, key: K, out: &mut Vec<Effect<K>>) {
        let unseen = self.sessions.get(&key).is_some_and(Asking::unseen);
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
            notice: None,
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

    fn with_notice(id: u64, body: &str) -> SessionInfo {
        SessionInfo {
            agent: None,
            notice: Some(Box::new(ProgramNotice { title: String::new(), body: body.into() })),
            ..with_agent(id, AgentState::Present, true)
        }
    }

    /// D300: a program's notice is a request like an agent's — one note,
    /// not again for the same words, gone once seen; and it replaces an
    /// agent's note on the same session rather than adding one.
    #[test]
    fn a_programs_notice_is_one_note_until_seen_and_replaces_the_agents() {
        let mut a = attention();
        a.apply(Event::Wanted(Wanted::Never));
        assert_eq!(
            a.apply(changed(with_notice(1, "build done"))),
            [Effect::Note(k(1), Ask::Notice)],
            "not the agent's setting"
        );
        assert_eq!(a.apply(changed(with_notice(1, "build done"))), [], "the same words again");
        assert_eq!(a.apply(changed(with_notice(1, "tests done"))), [Effect::Note(k(1), Ask::Notice)]);
        let mut seen = with_notice(1, "x");
        seen.notice = None;
        assert_eq!(a.apply(changed(seen)), [Effect::Retract(k(1))]);

        a.apply(Event::Wanted(Wanted::Done));
        a.apply(changed(with_agent(2, AgentState::Waiting, false)));
        let mut both = with_agent(2, AgentState::Waiting, false);
        both.notice = Some(Box::new(ProgramNotice { title: String::new(), body: "ping".into() }));
        assert_eq!(a.apply(changed(both)), [Effect::Note(k(2), Ask::Notice)], "one note per session, the newest");
        assert_eq!(a.ask(&k(2)), Some(Ask::Waiting), "the agent still waits");
    }

    fn presence(notify: bool) -> Event<K> {
        Event::Update("a".into(), Update::Presence { notify })
    }

    /// D300: while another client is the one, a request is a dot here and
    /// no note; once the person has left that client, what still waits is
    /// told here, once.
    #[test]
    fn another_device_in_use_takes_the_note_until_the_person_leaves_it() {
        let mut a = attention();
        assert_eq!(a.apply(presence(false)), []);
        assert_eq!(a.apply(changed(with_agent(1, AgentState::Waiting, false))), [], "told elsewhere");
        assert_eq!(a.ask(&k(1)), Some(Ask::Waiting), "and still asked here: the dot");
        assert_eq!(a.apply(presence(true)), [Effect::Note(k(1), Ask::Waiting)]);
        assert_eq!(a.apply(presence(true)), [], "once");
        a.apply(presence(false));
        a.apply(presence(true));
        assert_eq!(a.apply(changed(with_agent(1, AgentState::Waiting, false))), [], "noted already");
    }
}
