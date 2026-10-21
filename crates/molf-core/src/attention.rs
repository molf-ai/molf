//! What agents and programs ask of the person (S10, S11, MB9, D300): a
//! note when an agent starts waiting or finishes, or a program asks for
//! one, taken back once the person looked or the agent moved on, and
//! "seen" told to its daemon once per thing to see. One note per session:
//! the newest request replaces the one before (D157). The same for the
//! window, which knows what is in front of the person, and the phone, which
//! is told when the person opened a session.
//!
//! A note waits a second ([`DELAY`], D301) and goes only if the session
//! still asks: a permission the agent took back on its own, a question
//! answered on another device, "waiting" right before "finished" — one note
//! or none, not a note per flicker. The automaton has no clock: it says
//! [`Effect::Wait`], and the client hands [`Event::Due`] back.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    hash::Hash,
    time::Duration,
};

use molf_proto::{AgentInfo, AgentNeed, AgentState, ProgramNotice, SessionInfo, Update};

use crate::sessions::Key;

/// How long a request waits before it becomes a note (D301): herdr's
/// toast delay, long enough for an agent's own flicker, short enough that
/// nobody waits on it.
pub const DELAY: Duration = Duration::from_secs(1);

/// What a session asks of the person.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// An answer to its agent.
    Waiting,
    /// A look at what its agent finished.
    Done,
    /// A look at how its agent's turn failed (D299).
    Failed,
    /// A look at what a program in it said (OSC 9, OSC 777).
    Notice,
}

/// How a session shows in the list, on its tab, in the tray and in a host's
/// count (S8, TR5): one rule for every client, so that the desk and the
/// phone say the same. Colour is never the only signal; each client draws
/// these its own way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// An agent there, at rest — or past a turn already seen.
    Rest,
    Working,
    /// Its agent waits for an answer, seen or not — it still waits — or a
    /// program there asked for a look nobody gave yet (D300).
    Waiting,
    /// A finished turn nobody has seen.
    Done,
    /// A failed turn nobody has seen.
    Failed,
}

impl Mark {
    /// Something there wants the person: the tray's dot (TR5).
    pub fn wants_a_look(self) -> bool {
        matches!(self, Mark::Waiting | Mark::Done | Mark::Failed)
    }
}

/// The session's mark; `None` with neither an agent nor a program's notice.
pub fn mark(session: &SessionInfo) -> Option<Mark> {
    let agent = session.agent.as_ref();
    if agent.is_some_and(|a| a.state == AgentState::Waiting) || session.notice.is_some() {
        return Some(Mark::Waiting);
    }
    Some(match agent.map(|a| (a.state, a.seen))? {
        (AgentState::Done, false) => Mark::Done,
        (AgentState::Failed, false) => Mark::Failed,
        (AgentState::Working, _) => Mark::Working,
        _ => Mark::Rest,
    })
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

    /// Whether `ask` still stands: the agent asks it, or — a notice — the
    /// program's words are still there.
    fn still(&self, ask: Ask) -> bool {
        match ask {
            Ask::Notice => self.notice.is_some(),
            ask => agent_ask(self.agent.as_ref()) == Some(ask),
        }
    }
}

/// What this agent asks now, as long as the person has not seen it.
fn agent_ask(agent: Option<&AgentInfo>) -> Option<Ask> {
    match agent.filter(|a| !a.seen)?.state {
        AgentState::Waiting => Some(Ask::Waiting),
        AgentState::Done => Some(Ask::Done),
        AgentState::Failed => Some(Ask::Failed),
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

/// Which requests become notes, as the person asked (`agent.notify`) — the
/// same grouping as `agent.sound` (D301): `Waiting` is what waits for the
/// person — an agent's question, a failed turn, a program asking —
/// `Done` adds a finished turn, `Never` is nothing at all. Whether a
/// program may ask is also the daemon's (`terminal.notifications`).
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
            Ask::Done => self == Wanted::Done,
            Ask::Waiting | Ask::Failed | Ask::Notice => self != Wanted::Never,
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
    /// The session the person looks at now — in the window that has the
    /// desktop's focus, on the phone's screen — or none. It is seen only
    /// while this client is the one to notify: a window left focused on a
    /// desk the person walked away from sees nothing (D300).
    Front(Option<K>),
    /// The person looked at this session: typed into it, opened it.
    Looked(K),
    Wanted(Wanted),
    /// [`DELAY`] has passed since [`Effect::Wait`] with this number.
    Due(K, u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect<K: Key> {
    /// Say it: one note per session, replacing the one before.
    Note(K, Ask),
    /// Take the session's note back.
    Retract(K),
    /// Tell the daemon the person has seen it (P36).
    MarkSeen(K),
    /// Hand [`Event::Due`] with this session and number back after
    /// [`DELAY`]. The number tells this wait from an older one taken back
    /// meanwhile, whose second would otherwise cut the new one short.
    Wait(K, u64),
}

/// The number of a wait whose second ran out while the link to its host was
/// down: the list that comes back decides. Counted waits start at one.
const LAPSED: u64 = 0;

pub struct Attention<K: Key> {
    sessions: HashMap<K, Asking>,
    /// Hosts whose daemon said another client is the one to notify (D300):
    /// their requests show as dots here, not as notes.
    elsewhere: BTreeSet<K::HostId>,
    /// Sessions whose note is up on this client, and what it says.
    noted: HashMap<K, Ask>,
    /// Requests waiting out their [`DELAY`], with what was asked last and
    /// the number of their wait.
    due: HashMap<K, (Ask, u64)>,
    /// The number of the last wait started.
    waits: u64,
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
            noted: HashMap::new(),
            due: HashMap::new(),
            waits: 0,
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
                self.sessions.retain(|k, _| k.host() != host);
                // A request made over the old connection may never be
                // answered. A wait is kept: the list says whether what it
                // waits for still stands.
                self.asked.retain(|k| k.host() != host);
                for session in sessions {
                    if let Some(asking) = Asking::of(&session) {
                        self.sessions.insert(K::new(host.clone(), session.id), asking);
                    }
                }
                // Waits whose second ran out while the host was away are
                // due now.
                let lapsed: Vec<K> = self
                    .due
                    .iter()
                    .filter(|(k, (_, wait))| k.host() == host && *wait == LAPSED)
                    .map(|(k, _)| k.clone())
                    .collect();
                for key in lapsed {
                    self.due(key, LAPSED, &mut out);
                }
                // A note up here says what the list says now: answered
                // elsewhere while the link was down — on the phone, in another
                // window — or gone, it goes; moved on to another request, it
                // says that one. Nothing else in the list is news.
                let noted: Vec<(K, Ask)> =
                    self.noted.iter().filter(|(k, _)| k.host() == host).map(|(k, a)| (k.clone(), *a)).collect();
                for (key, was) in noted {
                    match self.ask(&key) {
                        Some(ask) if ask == was => {}
                        Some(ask) if self.tells(&key, ask) => {
                            self.noted.insert(key.clone(), ask);
                            out.push(Effect::Note(key, ask));
                        }
                        _ => {
                            self.noted.remove(&key);
                            out.push(Effect::Retract(key));
                        }
                    }
                }
                self.look_front(&mut out);
            }
            Event::Update(host, Update::SessionAdded { session } | Update::SessionChanged { session }) => {
                let key = K::new(host, session.id);
                self.changed(key, Asking::of(&session), &mut out)
            }
            Event::Update(host, Update::SessionRemoved { session }) => {
                let key = K::new(host, session);
                self.asked.remove(&key);
                self.due.remove(&key);
                if self.sessions.remove(&key).is_some() && self.noted.remove(&key).is_some() {
                    out.push(Effect::Retract(key));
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
                                k.host() == host && !self.noted.contains_key(*k) && !self.due.contains_key(*k)
                            })
                            .filter_map(|(k, asking)| asking.ask().map(|ask| (k.clone(), ask)))
                            .filter(|(k, ask)| self.tells(k, *ask))
                            .collect();
                        for (key, ask) in pending {
                            self.noted.insert(key.clone(), ask);
                            out.push(Effect::Note(key, ask));
                        }
                        // What is in front here is looked at again, now that
                        // the person is taken to be here.
                        self.look_front(&mut out);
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
            // The host is out of the client: everything of it goes.
            Event::Dropped(host) => {
                self.online.remove(&host);
                self.elsewhere.remove(&host);
                self.asked.retain(|k| k.host() != host);
                self.due.retain(|k, _| k.host() != host);
                self.sessions.retain(|k, _| k.host() != host);
                let gone: Vec<K> = self.noted.keys().filter(|k| k.host() == host).cloned().collect();
                for key in gone {
                    self.noted.remove(&key);
                    out.push(Effect::Retract(key));
                }
            }
            Event::Front(front) => {
                self.front = front;
                self.look_front(&mut out);
            }
            Event::Looked(key) => self.look(key, &mut out),
            Event::Wanted(wanted) => self.wanted = wanted,
            Event::Due(key, wait) => self.due(key, wait, &mut out),
        }
        out
    }

    /// A request's second is up: it becomes a note if it still stands — or
    /// what the session asks now, if that moved on to another request —
    /// and nothing has taken the note away meanwhile.
    fn due(&mut self, key: K, wait: u64, out: &mut Vec<Effect<K>>) {
        if self.due.get(&key).is_none_or(|(_, started)| *started != wait) {
            return;
        }
        let Some((asked, _)) = self.due.remove(&key) else { return };
        // The link is down: what was asked may have been answered meanwhile,
        // and the list it sends on its return decides.
        if !self.online.contains(&key.host()) {
            self.due.insert(key, (asked, LAPSED));
            return;
        }
        let Some(asking) = self.sessions.get(&key) else { return };
        let ask = if asking.still(asked) { Some(asked) } else { asking.ask() };
        if let Some(ask) = ask.filter(|ask| self.tells(&key, *ask)) {
            self.noted.insert(key.clone(), ask);
            out.push(Effect::Note(key, ask));
        }
    }

    /// Whether `ask` of `key` is a note on this client: wanted, not what
    /// the person looks at, and this is the client to notify (D300).
    fn tells(&self, key: &K, ask: Ask) -> bool {
        self.wanted.wants(ask) && self.front.as_ref() != Some(key) && !self.elsewhere.contains(&key.host())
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
        match news {
            // Unless the person is looking at that very session, or is at
            // another device (D300).
            Some(ask) if self.tells(&key, ask) => {
                // A second request within the first's second rides on its
                // wait: the newest is what `due` finds.
                match self.due.get_mut(&key) {
                    Some((asked, _)) => *asked = ask,
                    None => {
                        self.waits += 1;
                        self.due.insert(key.clone(), (ask, self.waits));
                        out.push(Effect::Wait(key.clone(), self.waits))
                    }
                }
            }
            // A new request that is not told here — not wanted, looked at,
            // told on another device — still makes the older note here
            // stale: it says what no longer stands.
            Some(_) if self.noted.contains_key(&key) || self.due.contains_key(&key) => {
                self.due.remove(&key);
                self.noted.remove(&key);
                out.push(Effect::Retract(key.clone()))
            }
            // Over: looked at, or moved on.
            None if was.is_some() && self.ask(&key).is_none() => {
                self.due.remove(&key);
                self.noted.remove(&key);
                out.push(Effect::Retract(key.clone()))
            }
            _ => {}
        }
        if looking {
            self.look_front(out);
        }
    }

    /// The session in front is looked at — while this is the client to
    /// notify. Elsewhere, the person is at another device, and a window
    /// left in focus here is not them looking.
    fn look_front(&mut self, out: &mut Vec<Effect<K>>) {
        if let Some(front) = self.front.clone()
            && !self.elsewhere.contains(&front.host())
        {
            self.look(front, out);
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
            agent: Some(AgentInfo { name: "claude-code".into(), state, need: None, message: None, seen }),
            notice: None,
        }
    }

    fn changed(session: SessionInfo) -> Event<K> {
        Event::Update("a".into(), Update::SessionChanged { session })
    }

    fn k(id: u64) -> K {
        ("a".into(), id)
    }

    /// `event` applied, and every wait it starts already over: what the
    /// tests below look at is what is said, not when.
    fn now(a: &mut Attention<K>, event: Event<K>) -> Vec<Effect<K>> {
        let mut out = Vec::new();
        for effect in a.apply(event) {
            match effect {
                Effect::Wait(key, wait) => out.extend(a.apply(Event::Due(key, wait))),
                effect => out.push(effect),
            }
        }
        out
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
        now(&mut a, changed(with_agent(1, AgentState::Working, false)));
        assert_eq!(now(&mut a, changed(with_agent(1, AgentState::Waiting, false))), [Effect::Note(k(1), Ask::Waiting)]);
        assert_eq!(now(&mut a, changed(with_agent(1, AgentState::Waiting, false))), [], "a repeated report");
        let mut asks_else = with_agent(1, AgentState::Waiting, false);
        asks_else.agent.as_mut().unwrap().message = Some("another question".into());
        assert_eq!(now(&mut a, changed(asks_else)), [Effect::Note(k(1), Ask::Waiting)]);
        assert_eq!(now(&mut a, changed(with_agent(1, AgentState::Working, false))), [Effect::Retract(k(1))]);
        now(&mut a, Event::Wanted(Wanted::Waiting));
        assert_eq!(now(&mut a, changed(with_agent(1, AgentState::Done, false))), [], "only waiting was asked for");
        assert_eq!(
            now(&mut a, Event::Update("a".into(), Update::SessionRemoved { session: SessionId(1) })),
            [],
            "no note was up"
        );
        now(&mut a, changed(with_agent(2, AgentState::Waiting, false)));
        assert_eq!(
            now(&mut a, Event::Update("a".into(), Update::SessionRemoved { session: SessionId(2) })),
            [Effect::Retract(k(2))]
        );
    }

    /// The session in front is not noted but seen, once until the daemon
    /// answers; a new turn is a new thing to see.
    #[test]
    fn what_the_person_looks_at_is_seen_once() {
        let mut a = attention();
        now(&mut a, changed(with_agent(1, AgentState::Working, false)));
        now(&mut a, Event::Front(Some(k(1))));
        assert_eq!(now(&mut a, changed(with_agent(1, AgentState::Done, false))), [Effect::MarkSeen(k(1))]);
        let mut titled = with_agent(1, AgentState::Done, false);
        titled.title = "vim".into();
        assert_eq!(now(&mut a, changed(titled)), [], "asked already");
        assert_eq!(now(&mut a, Event::Looked(k(1))), []);
        assert_eq!(now(&mut a, changed(with_agent(1, AgentState::Done, true))), [Effect::Retract(k(1))], "seen: over");
        now(&mut a, Event::Front(None));
        assert_eq!(now(&mut a, changed(with_agent(1, AgentState::Waiting, false))), [Effect::Note(k(1), Ask::Waiting)]);
        assert_eq!(now(&mut a, Event::Looked(k(1))), [Effect::MarkSeen(k(1))]);
        assert_eq!(now(&mut a, changed(with_agent(1, AgentState::Waiting, true))), [Effect::Retract(k(1))]);
    }

    /// A note of a request answered while the link was down goes with the
    /// list that comes after it.
    #[test]
    fn a_list_takes_back_what_was_answered_meanwhile() {
        let mut a = attention();
        now(&mut a, changed(with_agent(1, AgentState::Waiting, false)));
        now(&mut a, changed(with_agent(2, AgentState::Done, false)));
        let effects = now(&mut a, Event::Listed("a".into(), vec![with_agent(1, AgentState::Working, false)]));
        assert!(effects.contains(&Effect::Retract(k(1))) && effects.contains(&Effect::Retract(k(2))), "{effects:?}");
        assert_eq!(now(&mut a, changed(with_agent(1, AgentState::Working, false))), []);
    }

    /// Without the link nothing is told; the list after it asks anew.
    #[test]
    fn seen_waits_for_the_line() {
        let mut a = attention();
        now(&mut a, Event::Online("a".into(), false));
        now(&mut a, changed(with_agent(1, AgentState::Done, false)));
        assert_eq!(now(&mut a, Event::Looked(k(1))), []);
        now(&mut a, Event::Online("a".into(), true));
        now(&mut a, Event::Front(Some(k(1))));
        assert_eq!(
            now(&mut a, Event::Listed("a".into(), vec![with_agent(1, AgentState::Done, false)])),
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
        now(&mut a, Event::Wanted(Wanted::Waiting));
        assert_eq!(now(&mut a, changed(with_notice(1, "build done"))), [Effect::Note(k(1), Ask::Notice)]);
        assert_eq!(now(&mut a, changed(with_notice(1, "build done"))), [], "the same words again");
        assert_eq!(now(&mut a, changed(with_notice(1, "tests done"))), [Effect::Note(k(1), Ask::Notice)]);
        let mut seen = with_notice(1, "x");
        seen.notice = None;
        assert_eq!(now(&mut a, changed(seen)), [Effect::Retract(k(1))]);

        now(&mut a, Event::Wanted(Wanted::Done));
        now(&mut a, changed(with_agent(2, AgentState::Waiting, false)));
        let mut both = with_agent(2, AgentState::Waiting, false);
        both.notice = Some(Box::new(ProgramNotice { title: String::new(), body: "ping".into() }));
        assert_eq!(now(&mut a, changed(both)), [Effect::Note(k(2), Ask::Notice)], "one note per session, the newest");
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
        assert_eq!(now(&mut a, presence(false)), []);
        assert_eq!(now(&mut a, changed(with_agent(1, AgentState::Waiting, false))), [], "told elsewhere");
        assert_eq!(a.ask(&k(1)), Some(Ask::Waiting), "and still asked here: the dot");
        assert_eq!(now(&mut a, presence(true)), [Effect::Note(k(1), Ask::Waiting)]);
        assert_eq!(now(&mut a, presence(true)), [], "once");
        now(&mut a, presence(false));
        now(&mut a, presence(true));
        assert_eq!(now(&mut a, changed(with_agent(1, AgentState::Waiting, false))), [], "noted already");
    }

    /// D301: a request becomes a note a second later, if it still stands;
    /// one that came and went in that second is none, and the newest of
    /// several is the one said.
    #[test]
    fn a_note_waits_its_second_and_says_what_still_stands() {
        let mut a = attention();
        assert_eq!(a.apply(changed(with_agent(1, AgentState::Waiting, false))), [Effect::Wait(k(1), 1)]);
        assert_eq!(a.apply(changed(with_agent(1, AgentState::Working, false))), [Effect::Retract(k(1))]);
        assert_eq!(a.apply(Event::Due(k(1), 1)), [], "taken back within its second");

        assert_eq!(a.apply(changed(with_agent(1, AgentState::Waiting, false))), [Effect::Wait(k(1), 2)]);
        assert_eq!(a.apply(changed(with_agent(1, AgentState::Done, false))), [], "rides on the first wait");
        assert_eq!(a.apply(Event::Due(k(1), 2)), [Effect::Note(k(1), Ask::Done)]);

        a.apply(changed(with_agent(2, AgentState::Waiting, false)));
        a.apply(Event::Front(Some(k(2))));
        assert_eq!(a.apply(Event::Due(k(2), 3)), [], "the person came to it");

        // An older wait's second does not cut a newer one short.
        a.apply(Event::Front(None));
        a.apply(changed(with_agent(3, AgentState::Waiting, false)));
        a.apply(changed(with_agent(3, AgentState::Working, false)));
        assert_eq!(a.apply(changed(with_agent(3, AgentState::Waiting, false))), [Effect::Wait(k(3), 5)]);
        assert_eq!(a.apply(Event::Due(k(3), 4)), [], "the wait taken back");
        assert_eq!(a.apply(Event::Due(k(3), 5)), [Effect::Note(k(3), Ask::Waiting)]);
    }

    /// A request made just before the link went down is told once the
    /// list is back, if it still stands — whether its second ran out while
    /// the link was down or after.
    #[test]
    fn a_wait_outlives_a_reconnect() {
        let waiting = || vec![with_agent(1, AgentState::Waiting, false)];
        let mut a = attention();
        assert_eq!(a.apply(changed(with_agent(1, AgentState::Waiting, false))), [Effect::Wait(k(1), 1)]);
        a.apply(Event::Online("a".into(), false));
        assert_eq!(a.apply(Event::Due(k(1), 1)), [], "away: nothing to say yet");
        a.apply(Event::Online("a".into(), true));
        assert_eq!(a.apply(Event::Listed("a".into(), waiting())), [Effect::Note(k(1), Ask::Waiting)]);

        let mut a = attention();
        a.apply(changed(with_agent(1, AgentState::Waiting, false)));
        a.apply(Event::Online("a".into(), false));
        a.apply(Event::Online("a".into(), true));
        assert_eq!(a.apply(Event::Listed("a".into(), waiting())), [], "its second is not up");
        assert_eq!(a.apply(Event::Due(k(1), 1)), [Effect::Note(k(1), Ask::Waiting)]);

        // Answered elsewhere while away: nothing.
        let mut a = attention();
        a.apply(changed(with_agent(1, AgentState::Waiting, false)));
        a.apply(Event::Online("a".into(), false));
        a.apply(Event::Due(k(1), 1));
        a.apply(Event::Online("a".into(), true));
        assert_eq!(a.apply(Event::Listed("a".into(), vec![with_agent(1, AgentState::Working, false)])), []);
    }

    /// A host taken out of the client takes its waits along: paired again,
    /// it says nothing of what the old one asked.
    #[test]
    fn a_host_dropped_takes_its_waits() {
        let mut a = attention();
        a.apply(changed(with_agent(1, AgentState::Waiting, false)));
        a.apply(Event::Dropped("a".into()));
        assert_eq!(a.apply(Event::Due(k(1), 1)), []);
        a.apply(Event::Online("a".into(), true));
        assert_eq!(a.apply(Event::Listed("a".into(), vec![with_agent(1, AgentState::Working, false)])), []);
    }

    /// A note up over a reconnect says what the list says now.
    #[test]
    fn a_list_rewords_a_note_that_moved_on() {
        let mut a = attention();
        now(&mut a, changed(with_agent(1, AgentState::Waiting, false)));
        assert_eq!(
            now(&mut a, Event::Listed("a".into(), vec![with_agent(1, AgentState::Done, false)])),
            [Effect::Note(k(1), Ask::Done)]
        );
        assert_eq!(now(&mut a, Event::Listed("a".into(), vec![with_agent(1, AgentState::Done, false)])), []);
    }

    /// D300: a window left in focus on a desk the person walked away from
    /// is not them looking — the device they are at has the note.
    #[test]
    fn the_front_elsewhere_is_not_seen() {
        let mut a = attention();
        now(&mut a, Event::Front(Some(k(1))));
        now(&mut a, presence(false));
        assert_eq!(now(&mut a, changed(with_agent(1, AgentState::Done, false))), []);
        assert_eq!(now(&mut a, Event::Looked(k(1))), [Effect::MarkSeen(k(1))], "typing here is looking");
        let mut a = attention();
        now(&mut a, Event::Front(Some(k(1))));
        now(&mut a, presence(false));
        now(&mut a, changed(with_agent(1, AgentState::Done, false)));
        assert_eq!(now(&mut a, presence(true)), [Effect::MarkSeen(k(1))], "back here: in front, seen");
    }

    /// `Waiting` is what waits for the person: a failed turn is in it, as
    /// in `agent.sound` (D301); `Never` is no note at all, a program's too.
    #[test]
    fn what_each_setting_lets_through() {
        let mut a = attention();
        now(&mut a, Event::Wanted(Wanted::Waiting));
        assert_eq!(now(&mut a, changed(with_agent(1, AgentState::Failed, false))), [Effect::Note(k(1), Ask::Failed)]);
        now(&mut a, Event::Wanted(Wanted::Never));
        assert_eq!(now(&mut a, changed(with_notice(2, "build done"))), []);
    }

    #[test]
    fn a_mark_per_session() {
        assert_eq!(mark(&with_agent(1, AgentState::Waiting, true)), Some(Mark::Waiting), "still waits once seen");
        assert_eq!(mark(&with_agent(1, AgentState::Done, false)), Some(Mark::Done));
        assert_eq!(mark(&with_agent(1, AgentState::Failed, true)), Some(Mark::Rest));
        assert_eq!(mark(&with_notice(1, "build done")), Some(Mark::Waiting), "a program asks");
        let mut plain = with_notice(1, "x");
        plain.notice = None;
        assert_eq!(mark(&plain), None);
    }

    /// A request not told here takes the older note with it: "needs your
    /// permission" does not stay up over a turn that finished meanwhile
    /// when only waiting is wanted.
    #[test]
    fn an_unwanted_request_takes_the_older_note_back() {
        let mut a = attention();
        now(&mut a, Event::Wanted(Wanted::Waiting));
        assert_eq!(now(&mut a, changed(with_agent(1, AgentState::Waiting, false))), [Effect::Note(k(1), Ask::Waiting)]);
        assert_eq!(now(&mut a, changed(with_agent(1, AgentState::Done, false))), [Effect::Retract(k(1))]);
        assert_eq!(a.ask(&k(1)), Some(Ask::Done), "the dot stays");
    }
}
