//! Every host's sessions as one list (S3, D210, D211): each daemon's
//! list as it says it, and the person's order laid over all of them. The
//! window and the phone hold the same one; the window shows every host at
//! once, the phone one at a time, and both move rows through it.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    hash::Hash,
};

use molf_proto::{SessionId, SessionInfo, Update};

use crate::{list::SessionList, order::Order};

/// What Stop does to a session (S2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// A living agent ends with it: the person is asked first. A yes ends
    /// this process — not a shell that replaced it meanwhile.
    Ask { incarnation: u32 },
    /// Nothing the person would miss: it ends at once.
    Kill { incarnation: u32 },
}

/// How a client names a session: a host of its own naming, and that
/// host's daemon's id. Two daemons number their sessions alike.
pub trait Key: Clone + Eq + Hash + std::fmt::Debug {
    type HostId: Clone + Eq + Ord + Hash + std::fmt::Debug;
    fn new(host: Self::HostId, id: SessionId) -> Self;
    fn host(&self) -> Self::HostId;
    fn id(&self) -> SessionId;
}

/// The window's: hosts numbered by the window, as the layout keeps them.
impl Key for molf_layout::SessionId {
    type HostId = u16;
    fn new(host: u16, id: SessionId) -> Self {
        molf_layout::SessionId::new(host, id.0)
    }
    fn host(&self) -> u16 {
        self.host
    }
    fn id(&self) -> SessionId {
        SessionId(self.id)
    }
}

/// A host by a name of its own, as the phone's key has it
/// (`molf_mobile::SessionId`): the tests here need no phone to name one.
#[cfg(test)]
impl Key for (String, u64) {
    type HostId = String;
    fn new(host: String, id: SessionId) -> Self {
        (host, id.0)
    }
    fn host(&self) -> String {
        self.0.clone()
    }
    fn id(&self) -> SessionId {
        SessionId(self.1)
    }
}

#[derive(Debug, Clone)]
pub enum Event<K: Key> {
    /// The whole list of a host, as `Subscribe` answers it.
    Listed(K::HostId, Vec<SessionInfo>),
    /// An update of a host's daemon; what is not about the list is
    /// nothing here.
    Update(K::HostId, Update),
    /// The link to a host serves, or no longer does.
    Online(K::HostId, bool),
    /// A host is out of the client: its sessions with it.
    Dropped(K::HostId),
    /// The row put by the person at `index`, counted once it is taken
    /// out. Among every row shown, or among one host's when the client
    /// shows one at a time.
    Place { key: K, index: usize, among: Option<K::HostId> },
    /// The row dragged to `to` and let go: `to` counts the rows as they
    /// were shown, the dragged one still among them; otherwise as `Place`.
    Move { key: K, to: usize, among: Option<K::HostId> },
    /// The order the client kept from its last run.
    Restore(Order<K>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect<K: Key> {
    /// A host's rows changed — added, gone, renamed, moved. A client
    /// that draws the list from this state on every frame (the window)
    /// needs nothing from it.
    Rows(K::HostId),
    /// Where rows stand in the list changed. Only `Restore` says it alone;
    /// any other change of place comes with the `Rows` of the host
    /// whose row moved, so a client that redraws a host's rows on
    /// `Rows` (the phone) needs nothing from this — one that keeps its own
    /// arrangement of them (the window's strips) does.
    Arranged,
    /// The person's order changed: worth keeping.
    OrderChanged,
}

/// Where a row carried across the list stands while it is carried
/// (S3, D149), before anything is told: before `over`, or after it with
/// `after`, counted among `rows` — as shown — with the carried one taken
/// out. The geometry is the client's, the place is decided here. `None`:
/// it stays where it is.
pub fn carry<K: PartialEq>(rows: &[K], moving: &K, over: &K, after: bool) -> Option<usize> {
    if !rows.contains(moving) || over == moving {
        return None;
    }
    let at = rows.iter().filter(|k| *k != moving).position(|k| k == over)?;
    Some(at + usize::from(after))
}

/// One step of a row up or down the list as shown (S3) — a screen
/// reader's Move up and Move down — then where it lands is [`carry`]'s.
/// `None`: no step that way.
pub fn step<K: PartialEq>(rows: &[K], moving: &K, up: bool) -> Option<usize> {
    let at = rows.iter().position(|k| k == moving)?;
    if up {
        carry(rows, moving, rows.get(at.checked_sub(1)?)?, false)
    } else {
        carry(rows, moving, rows.get(at + 1)?, true)
    }
}

pub struct Sessions<K: Key> {
    /// Each daemon's list, as it says it.
    lists: BTreeMap<K::HostId, SessionList>,
    /// Hosts whose link serves.
    online: BTreeSet<K::HostId>,
    /// Where the person put the rows, across hosts (D210).
    order: Order<K>,
    /// Every session as the list shows it, and where each stands: read on
    /// every frame, changed far less often.
    arranged: Vec<K>,
    positions: HashMap<K, usize>,
}

impl<K: Key> Default for Sessions<K> {
    fn default() -> Self {
        Sessions {
            lists: BTreeMap::new(),
            online: BTreeSet::new(),
            order: Order::default(),
            arranged: Vec::new(),
            positions: HashMap::new(),
        }
    }
}

impl<K: Key> Sessions<K> {
    pub fn get(&self, key: &K) -> Option<&SessionInfo> {
        self.lists.get(&key.host())?.get(key.id())
    }

    pub fn contains(&self, key: &K) -> bool {
        self.lists.get(&key.host()).is_some_and(|list| list.contains(key.id()))
    }

    /// Every session as the list shows it, in the person's order (D210).
    pub fn arranged(&self) -> &[K] {
        &self.arranged
    }

    /// One host's sessions as the list shows them.
    pub fn arranged_of(&self, host: &K::HostId) -> Vec<K> {
        self.arranged.iter().filter(|k| k.host() == *host).cloned().collect()
    }

    /// One host's sessions, as its daemon lists them.
    pub fn of(&self, host: &K::HostId) -> &[SessionInfo] {
        self.lists.get(host).map(SessionList::all).unwrap_or_default()
    }

    pub fn position(&self, key: &K) -> Option<usize> {
        self.positions.get(key).copied()
    }

    /// The incarnation input to this session is stamped with (PR12).
    pub fn incarnation(&self, key: &K) -> Option<u32> {
        self.get(key).map(|s| s.incarnation)
    }

    /// What Stop does to this session, or `None` when it is gone: Stop
    /// names the process the row showed, and a row already gone has none
    /// left to name. A question, not an event — nothing here changes until
    /// the daemon says the session ended.
    pub fn stop(&self, key: &K) -> Option<Stop> {
        let session = self.get(key)?;
        let incarnation = session.incarnation;
        Some(if session.agent.is_some() { Stop::Ask { incarnation } } else { Stop::Kill { incarnation } })
    }

    pub fn order(&self) -> &Order<K> {
        &self.order
    }

    pub fn online(&self, host: &K::HostId) -> bool {
        self.online.contains(host)
    }

    /// Where a new session can open (S5, D201): the hosts of
    /// `hosts` whose link serves, in the client's order. Without its
    /// daemon nothing can start there, and a choice that only fails after
    /// the tap is no choice.
    pub fn spawn_targets(&self, hosts: impl IntoIterator<Item = K::HostId>) -> Vec<K::HostId> {
        hosts.into_iter().filter(|c| self.online.contains(c)).collect()
    }

    /// Every session, in the order the lists hold them.
    fn incoming(&self) -> Vec<K> {
        self.lists.iter().flat_map(|(c, list)| list.all().iter().map(move |s| K::new(c.clone(), s.id))).collect()
    }

    fn arrange(&mut self, out: &mut Vec<Effect<K>>) {
        let arranged = self.order.arrange(self.incoming());
        if arranged != self.arranged {
            self.positions = arranged.iter().enumerate().map(|(i, k)| (k.clone(), i)).collect();
            self.arranged = arranged;
            out.push(Effect::Arranged);
        }
    }

    /// What the order kept of a host's sessions that are gone, goes.
    fn forget_gone(&mut self, host: &K::HostId, out: &mut Vec<Effect<K>>) {
        let list = self.lists.get(host);
        let before = self.order.keys().len();
        self.order.retain(|k| k.host() != *host || list.is_some_and(|l| l.contains(k.id())));
        if self.order.keys().len() != before {
            out.push(Effect::OrderChanged);
        }
    }

    pub fn apply(&mut self, event: Event<K>) -> Vec<Effect<K>> {
        let mut out = Vec::new();
        match event {
            Event::Listed(host, sessions) => {
                self.lists.entry(host.clone()).or_default().replace(sessions);
                self.forget_gone(&host, &mut out);
                out.push(Effect::Rows(host));
                self.arrange(&mut out);
            }
            Event::Update(host, update) => self.update(host, update, &mut out),
            Event::Online(host, online) => {
                if online {
                    self.online.insert(host);
                } else {
                    self.online.remove(&host);
                }
            }
            Event::Dropped(host) => {
                self.online.remove(&host);
                if self.lists.remove(&host).is_some() {
                    out.push(Effect::Rows(host.clone()));
                }
                self.forget_gone(&host, &mut out);
                self.arrange(&mut out);
            }
            Event::Place { key, index, among } => self.place(key, index, among, &mut out),
            Event::Move { key, to, among } => {
                // A session that ended while it was dragged has no place to
                // move from, and nothing to ask the daemon.
                let shown = match &among {
                    Some(among) => self.arranged_of(among),
                    None => self.arranged.clone(),
                };
                let Some(from) = shown.iter().position(|k| *k == key) else { return out };
                // The order's index is counted once the row is taken out.
                let index = if to > from { to - 1 } else { to };
                self.place(key, index, among, &mut out);
            }
            Event::Restore(order) => {
                self.order = order;
                self.arrange(&mut out);
            }
        }
        out
    }

    fn update(&mut self, host: K::HostId, update: Update, out: &mut Vec<Effect<K>>) {
        match update {
            Update::SessionAdded { session } | Update::SessionChanged { session } => {
                let list = self.lists.entry(host.clone()).or_default();
                let added = !list.contains(session.id);
                list.upsert(session);
                out.push(Effect::Rows(host));
                // A change in place moves no row: an agent's state comes
                // far more often than a new session.
                if added {
                    self.arrange(out);
                }
            }
            Update::SessionRemoved { session } => {
                let key = K::new(host.clone(), session);
                let before = self.order.keys().len();
                self.order.retain(|k| *k != key);
                if self.order.keys().len() != before {
                    out.push(Effect::OrderChanged);
                }
                if self.lists.get_mut(&host).is_some_and(|list| list.remove(session)) {
                    out.push(Effect::Rows(host));
                }
                self.arrange(out);
            }
            // The terminal's title, between two changes of the session;
            // never a name (S4).
            Update::Meta(meta) => {
                if let (Some(title), Some(list)) = (&meta.title, self.lists.get_mut(&host)) {
                    list.set_title(meta.session, title);
                }
            }
            _ => {}
        }
    }

    fn place(&mut self, key: K, index: usize, among: Option<K::HostId>, out: &mut Vec<Effect<K>>) {
        if !self.contains(&key) {
            return;
        }
        // The index counts the list as it was shown.
        let shown = match &among {
            Some(among) => self.arranged_of(among),
            None => self.arranged.clone(),
        };
        self.order.place(&shown, key.clone(), index);
        out.extend([Effect::OrderChanged, Effect::Rows(key.host())]);
        self.arrange(out);
    }
}

#[cfg(test)]
mod tests {
    use molf_proto::{Lifecycle, WirePath};

    use super::*;

    type K = molf_layout::SessionId;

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

    fn sessions(ids: &[u64]) -> Sessions<K> {
        let mut sessions = Sessions::default();
        sessions.apply(Event::Listed(0, ids.iter().map(|id| info(*id)).collect()));
        sessions.apply(Event::Online(0, true));
        sessions
    }

    fn k(id: u64) -> K {
        K::new(0, id)
    }

    fn changed(session: SessionInfo) -> Event<K> {
        Event::Update(0, Update::SessionChanged { session })
    }

    fn shown(sessions: &Sessions<K>) -> Vec<K> {
        sessions.arranged().to_vec()
    }

    /// D210: a row of another host goes between two of this one's and
    /// stays there; a host back with fewer sessions loses only those.
    #[test]
    fn the_persons_order_mixes_hosts() {
        let mut s = sessions(&[1, 2]);
        s.apply(Event::Listed(3, vec![info(1)]));
        s.apply(Event::Online(3, true));
        let far = K::new(3, 1);
        assert_eq!(shown(&s), vec![k(1), k(2), far], "never placed: in the order they came");
        s.apply(Event::Place { key: far, index: 1, among: None });
        assert_eq!(shown(&s), vec![k(1), far, k(2)]);
        s.apply(Event::Place { key: k(2), index: 0, among: None });
        assert_eq!(shown(&s), vec![k(2), k(1), far]);
        s.apply(Event::Update(0, Update::SessionAdded { session: info(4) }));
        assert_eq!(shown(&s), vec![k(2), k(1), far, k(4)]);
        s.apply(Event::Listed(3, vec![]));
        assert_eq!(shown(&s), vec![k(2), k(1), k(4)]);
        assert!(!s.order().keys().contains(&far));
        s.apply(Event::Dropped(0));
        assert!(shown(&s).is_empty());
    }

    /// The phone moves a row among one host's rows; the other
    /// host's keep their places.
    #[test]
    fn a_place_among_one_host() {
        let mut s: Sessions<(String, u64)> = Sessions::default();
        let (a, b) = (String::from("a"), String::from("b"));
        s.apply(Event::Listed(a.clone(), vec![info(1), info(2)]));
        s.apply(Event::Listed(b.clone(), vec![info(1)]));
        s.apply(Event::Online(a.clone(), true));
        s.apply(Event::Place { key: (a.clone(), 2), index: 0, among: Some(a.clone()) });
        assert_eq!(s.arranged_of(&a), vec![(a.clone(), 2), (a.clone(), 1)]);
        assert_eq!(s.arranged().last(), Some(&(b, 1)));
    }

    /// S2, D210: a row dragged down is put where it was let go — the
    /// gap it leaves is not counted twice; dragged up, at the gap; dragged
    /// onto itself, nowhere new. Among one host's rows the same.
    #[test]
    fn a_dragged_row_lands_where_it_was_let_go() {
        let mut s = sessions(&[1, 2, 3, 4]);
        let drag = |key, to| Event::Move { key, to, among: None };
        s.apply(drag(k(1), 3));
        assert_eq!(shown(&s), vec![k(2), k(3), k(1), k(4)], "down: before the fourth row");
        s.apply(drag(k(4), 0));
        assert_eq!(shown(&s), vec![k(4), k(2), k(3), k(1)], "up: before the first");
        s.apply(drag(k(3), 2));
        assert_eq!(shown(&s), vec![k(4), k(2), k(3), k(1)], "onto itself");
        s.apply(drag(k(2), 4));
        assert_eq!(shown(&s), vec![k(4), k(3), k(1), k(2)], "past the end");
        assert_eq!(s.apply(drag(k(9), 0)), [], "ended while dragged");

        let mut s: Sessions<(String, u64)> = Sessions::default();
        let (a, b) = (String::from("a"), String::from("b"));
        s.apply(Event::Listed(b.clone(), vec![info(1)]));
        s.apply(Event::Listed(a.clone(), vec![info(1), info(2), info(3)]));
        s.apply(Event::Move { key: (a.clone(), 1), to: 2, among: Some(a.clone()) });
        assert_eq!(s.arranged_of(&a), vec![(a.clone(), 2), (a.clone(), 1), (a, 3)], "counted among its own");
    }

    /// S2: Stop asks first when an agent ends with the session, and names
    /// the process the row shows either way.
    #[test]
    fn stop_asks_about_a_living_agent() {
        let mut s = sessions(&[1, 2]);
        assert_eq!(s.stop(&k(1)), Some(Stop::Kill { incarnation: 1 }));
        let agent = molf_proto::AgentInfo {
            name: "claude-code".into(),
            state: molf_proto::AgentState::Working,
            need: None,
            message: None,
            progress: None,
            seen: true,
        };
        s.apply(changed(SessionInfo { agent: Some(agent), incarnation: 2, ..info(2) }));
        assert_eq!(s.stop(&k(2)), Some(Stop::Ask { incarnation: 2 }));
        assert_eq!(s.stop(&k(9)), None, "gone");
    }

    /// S5, D201: a new session opens only where the link serves, in the
    /// client's order of its hosts.
    #[test]
    fn a_new_session_opens_where_the_line_serves() {
        let mut s = sessions(&[1]);
        s.apply(Event::Listed(3, vec![info(1)]));
        s.apply(Event::Online(3, true));
        s.apply(Event::Online(5, true));
        assert_eq!(s.spawn_targets([5, 3, 0, 4]), vec![5, 3, 0], "4 never reached");
        s.apply(Event::Online(3, false));
        assert_eq!(s.spawn_targets([0, 3, 5]), vec![0, 5]);
        s.apply(Event::Dropped(5));
        assert_eq!(s.spawn_targets([0, 3, 5]), vec![0]);
    }

    /// A screen reader's step: one row at a time, nothing past either end.
    #[test]
    fn a_step_is_one_row() {
        let rows = [1, 2, 3];
        assert_eq!(step(&rows, &1, true), None, "the top");
        assert_eq!(step(&rows, &2, true), Some(0));
        assert_eq!(step(&rows, &2, false), Some(2));
        assert_eq!(step(&rows, &3, false), None, "the end");
        assert_eq!(step(&rows, &9, true), None, "not shown");
    }

    /// S3: a carried row lands before or after the row it is over, counted
    /// without itself.
    #[test]
    fn a_carried_row_lands_next_to_the_row_it_is_over() {
        let rows = [1, 2, 3, 4, 5];
        assert_eq!(carry(&rows, &4, &1, false), Some(0));
        assert_eq!(carry(&rows, &4, &2, true), Some(2));
        assert_eq!(carry(&rows, &4, &5, true), Some(4), "past the end");
        assert_eq!(carry(&rows, &1, &3, false), Some(1), "down: the gap it left is not counted");
        assert_eq!(carry(&rows, &4, &4, false), None, "over itself");
        assert_eq!(carry(&rows, &9, &1, false), None, "not shown");
    }

    /// Two daemons number their sessions alike; the client tells them apart.
    #[test]
    fn two_hosts_with_the_same_ids_are_two_sessions() {
        let mut s = sessions(&[1, 2]);
        s.apply(Event::Listed(3, vec![info(1)]));
        assert!(s.contains(&K::new(3, 1)) && s.contains(&k(1)));
        assert_eq!(s.position(&K::new(3, 1)), Some(2), "after this machine's two");
        s.apply(Event::Dropped(3));
        assert!(!s.contains(&K::new(3, 1)) && s.contains(&k(1)));
    }
}
