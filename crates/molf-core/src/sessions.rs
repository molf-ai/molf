//! Every host's sessions as one list (S3, D210, D211): each daemon's
//! list as it says it, the person's order laid over all of them, and the
//! pin — the one property of a session a client changes and its daemon
//! keeps (D115, D233). The window and the phone hold the same one; the
//! window shows every host at once, the phone one at a time, and both
//! move rows through it.
//!
//! A pin is not made without the link to its host (D244): the daemon
//! could not be told, and its next list would put the flag back with the
//! row moved.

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
#[allow(
    clippy::large_enum_variant,
    reason = "an `Update` passes through once, by value; boxing it costs an allocation"
)]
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
    /// Pinned or not, by the person (D115): the row goes to the line
    /// between the sections.
    Pin(K, bool),
    /// The row put by the person at `index` — counted once it is taken out
    /// — into the section `pinned` names. Among every row shown, or among
    /// one host's when the client shows one at a time.
    Place { key: K, index: usize, pinned: bool, among: Option<K::HostId> },
    /// The row dragged to `to` and let go: `to` counts the rows as they
    /// were shown, the dragged one still among them; otherwise as `Place`.
    Move { key: K, to: usize, pinned: bool, among: Option<K::HostId> },
    /// The order the client kept from its last run.
    Restore(Order<K>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect<K: Key> {
    /// Tell the host's daemon the pin.
    SetPinned { key: K, pinned: bool },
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
    /// A gesture was refused (D244): the row stays where it was, and a
    /// client that already moved it on its screen draws it back (the
    /// phone's drag does; the window's moves nothing before this answers).
    Refused(K::HostId),
}

/// What a row carried across the list is over, as the gesture reads it
/// (S3, D149): the geometry is the client's, the place is decided here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Over<K> {
    /// Another row: the carried one goes before it, or after it with
    /// `after`, into that row's section.
    Row { key: K, after: bool },
    /// The Pinned heading, or its empty slot: the very top, pinned.
    Top,
    /// The line between the sections, the carried row `below` it or above.
    Line { below: bool },
}

/// Where a carried row stands while it is carried, before anything is
/// told: its index among `rows` with it taken out, and its section.
/// `rows` are as shown — pinned first, each with its section as it was
/// when the row was picked up. `None`: it stays where it is.
///
/// The section is the neighbour's, so the pinned stay first wherever the
/// row goes; across the line it lands at the line — the end of the pinned
/// or the start of the others, as a pin does (D115).
pub fn carry<K: PartialEq>(rows: &[(K, bool)], moving: &K, over: Over<K>) -> Option<(usize, bool)> {
    let pinned = rows.iter().find(|(k, _)| k == moving)?.1;
    let others = || rows.iter().filter(|(k, _)| k != moving);
    match over {
        Over::Row { key, after } => {
            let at = others().position(|(k, _)| *k == key)?;
            let side = others().nth(at)?.1;
            Some((at + usize::from(after), side))
        }
        Over::Top => Some((0, true)),
        // Already on that side of the line: nothing crosses.
        Over::Line { below } if below != pinned => None,
        Over::Line { below } => Some((others().filter(|(_, p)| *p).count(), !below)),
    }
}

/// One step of a row up or down the list as shown (S3, D115) — a screen
/// reader's Move up and Move down — then where it lands is [`carry`]'s. The
/// line between the sections is a step of its own: the first unpinned row
/// steps up across it into the pinned, the last pinned steps down into the
/// others. `None`: no step that way.
pub fn step<K: PartialEq + Clone>(rows: &[(K, bool)], moving: &K, up: bool) -> Option<(usize, bool)> {
    let at = rows.iter().position(|(k, _)| k == moving)?;
    let pinned = rows[at].1;
    let over = if up {
        let above = at.checked_sub(1).map(|i| &rows[i]);
        match above {
            _ if !pinned && above.is_none_or(|(_, p)| *p) => Over::Line { below: false },
            Some((key, _)) => Over::Row { key: key.clone(), after: false },
            None => return None,
        }
    } else {
        let below = rows.get(at + 1);
        match below {
            _ if pinned && below.is_none_or(|(_, p)| !p) => Over::Line { below: true },
            Some((key, _)) => Over::Row { key: key.clone(), after: true },
            None => return None,
        }
    };
    carry(rows, moving, over)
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

    /// Uses the incarnation from the current daemon snapshot, never a tab's old one.
    pub fn enqueue(&self, key: &K, text: String) -> Option<molf_proto::Call> {
        let info = self.get(key)?;
        self.online(&key.host()).then_some(molf_proto::Call::Enqueue {
            session: info.id,
            incarnation: info.incarnation,
            text,
            attachments: Vec::new(),
        })
    }

    pub fn dequeue(&self, key: &K, id: u64) -> Option<molf_proto::Call> {
        let info = self.get(key)?;
        (self.online(&key.host()) && info.queued.iter().any(|m| m.id == id))
            .then_some(molf_proto::Call::Dequeue { session: info.id, id })
    }

    /// Every session as the list shows it: the pinned first, in the
    /// person's order (D115, D210).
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

    /// How many rows are pinned: they are the list's first.
    pub fn pinned_count(&self) -> usize {
        self.lists.values().map(SessionList::pinned_count).sum()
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

    /// Every session with its side, in the order the lists hold them.
    fn incoming(&self) -> Vec<(K, bool)> {
        self.lists
            .iter()
            .flat_map(|(c, list)| list.all().iter().map(move |s| (K::new(c.clone(), s.id), s.pinned)))
            .collect()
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
            Event::Pin(key, pinned) => self.pin(key, pinned, &mut out),
            Event::Place { key, index, pinned, among } => self.place(key, index, pinned, among, &mut out),
            Event::Move { key, to, pinned, among } => {
                // A session that ended while it was dragged has no place to
                // move from, and nothing to ask the daemon.
                let shown = match &among {
                    Some(among) => self.arranged_of(among),
                    None => self.arranged.clone(),
                };
                let Some(from) = shown.iter().position(|k| *k == key) else { return out };
                // The order's index is counted once the row is taken out.
                let index = if to > from { to - 1 } else { to };
                self.place(key, index, pinned, among, &mut out);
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
                let key = K::new(host.clone(), session.id);
                let list = self.lists.entry(host.clone()).or_default();
                // Pinned or unpinned elsewhere — another window, the phone:
                // to the line here too (D115). This client's own pins are on
                // the list before the daemon's echo, and neither the echo
                // nor an update older than it is a flip.
                let flipped = list.flips(&session);
                let added = !list.contains(session.id);
                list.upsert(session);
                if flipped {
                    let incoming = self.incoming();
                    self.order.pin(incoming, key);
                    out.push(Effect::OrderChanged);
                }
                out.push(Effect::Rows(host));
                // A change in place moves no row: an agent's state comes
                // far more often than a new session or a pin.
                if added || flipped {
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

    fn pin(&mut self, key: K, pinned: bool, out: &mut Vec<Effect<K>>) {
        let host = key.host();
        if !self.online.contains(&host) {
            out.push(Effect::Refused(host));
            return;
        }
        if self.get(&key).is_none_or(|s| s.pinned == pinned) {
            return;
        }
        if let Some(list) = self.lists.get_mut(&host) {
            list.set_pinned(key.id(), pinned);
        }
        let incoming = self.incoming();
        self.order.pin(incoming, key.clone());
        out.extend([Effect::SetPinned { key, pinned }, Effect::OrderChanged, Effect::Rows(host)]);
        self.arrange(out);
    }

    fn place(&mut self, key: K, index: usize, pinned: bool, among: Option<K::HostId>, out: &mut Vec<Effect<K>>) {
        let host = key.host();
        let Some(was) = self.get(&key).map(|s| s.pinned) else { return };
        if was != pinned && !self.online.contains(&host) {
            out.push(Effect::Refused(host));
            return;
        }
        if let Some(list) = self.lists.get_mut(&host) {
            // On the list at once, so that the daemon's echo is no flip.
            list.set_pinned(key.id(), pinned);
        }
        // The index counts the list as it was shown; a row put on the
        // wrong side of the line for its pin lands at the line.
        let shown = match &among {
            Some(among) => self.arranged_of(among),
            None => self.arranged.clone(),
        };
        self.order.place(&shown, key.clone(), index);
        if was != pinned {
            out.push(Effect::SetPinned { key, pinned });
        }
        out.extend([Effect::OrderChanged, Effect::Rows(host)]);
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
            pinned: false,
            repo: None,
            ports: None,
            port_details: None,
            queued: Vec::new(),
            last_reply: None,
        }
    }

    fn pinned(id: u64) -> SessionInfo {
        SessionInfo { pinned: true, ..info(id) }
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

    /// D115: pinned — the end of the pinned rows; unpinned — the start of
    /// the others, whatever the creation order; the daemon is told.
    #[test]
    fn a_pin_goes_to_the_line() {
        let mut s = sessions(&[1, 2, 3]);
        assert!(s.apply(Event::Pin(k(1), true)).contains(&Effect::SetPinned { key: k(1), pinned: true }));
        s.apply(Event::Pin(k(3), true));
        assert_eq!(shown(&s), vec![k(1), k(3), k(2)]);
        s.apply(Event::Pin(k(1), false));
        assert_eq!(shown(&s), vec![k(3), k(1), k(2)]);
        assert_eq!(s.apply(Event::Pin(k(9), true)), [], "no such session");
        assert_eq!(s.apply(Event::Pin(k(3), true)), [], "pinned already");
        // Pinned elsewhere, heard from the daemon: to the line as well.
        s.apply(changed(pinned(2)));
        assert_eq!(shown(&s), vec![k(3), k(2), k(1)]);
    }

    /// The review of 2026-10-12: a row dropped across the line stays where
    /// it was dropped though the daemon says something older first, then
    /// echoes the pin; neither is undone (fixed twice in the copies).
    #[test]
    fn a_drop_across_the_line_outlives_an_update_older_than_the_pin() {
        let mut s = sessions(&[1, 2, 3]);
        s.apply(Event::Pin(k(1), true));
        s.apply(changed(pinned(1)));
        let effects = s.apply(Event::Place { key: k(3), index: 0, pinned: true, among: None });
        assert!(effects.contains(&Effect::SetPinned { key: k(3), pinned: true }));
        assert_eq!(shown(&s), vec![k(3), k(1), k(2)]);
        s.apply(changed(info(3)));
        assert_eq!(shown(&s), vec![k(3), k(1), k(2)], "the older update moved the row");
        s.apply(changed(pinned(3)));
        assert_eq!(shown(&s), vec![k(3), k(1), k(2)], "the echo moved the row");
        // Unpinned elsewhere afterwards: a flip, to the line.
        s.apply(changed(info(3)));
        assert_eq!(shown(&s), vec![k(1), k(3), k(2)]);
    }

    /// D244: without the link to its host a row is neither pinned nor
    /// moved across the line; inside its section it moves.
    #[test]
    fn a_pin_waits_for_the_host() {
        let mut s = sessions(&[1, 2, 3]);
        s.apply(Event::Online(0, false));
        assert_eq!(s.apply(Event::Pin(k(2), true)), [Effect::Refused(0)]);
        assert_eq!(s.apply(Event::Place { key: k(3), index: 0, pinned: true, among: None }), [Effect::Refused(0)]);
        assert_eq!(shown(&s), vec![k(1), k(2), k(3)]);
        s.apply(Event::Place { key: k(3), index: 0, pinned: false, among: None });
        assert_eq!(shown(&s), vec![k(3), k(1), k(2)], "within its side");
        assert!(!s.get(&k(3)).unwrap().pinned);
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
        s.apply(Event::Place { key: far, index: 1, pinned: false, among: None });
        assert_eq!(shown(&s), vec![k(1), far, k(2)]);
        s.apply(Event::Place { key: k(2), index: 0, pinned: true, among: None });
        assert_eq!(shown(&s), vec![k(2), k(1), far]);
        assert_eq!(s.pinned_count(), 1);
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
        s.apply(Event::Place { key: (a.clone(), 2), index: 0, pinned: false, among: Some(a.clone()) });
        assert_eq!(s.arranged_of(&a), vec![(a.clone(), 2), (a.clone(), 1)]);
        assert_eq!(s.arranged().last(), Some(&(b, 1)));
    }

    /// S2, D210: a row dragged down is put where it was let go — the
    /// gap it leaves is not counted twice; dragged up, at the gap; dragged
    /// onto itself, nowhere new. Among one host's rows the same.
    #[test]
    fn a_dragged_row_lands_where_it_was_let_go() {
        let mut s = sessions(&[1, 2, 3, 4]);
        let drag = |key, to| Event::Move { key, to, pinned: false, among: None };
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
        s.apply(Event::Move { key: (a.clone(), 1), to: 2, pinned: false, among: Some(a.clone()) });
        assert_eq!(s.arranged_of(&a), vec![(a.clone(), 2), (a.clone(), 1), (a, 3)], "counted among its own");
    }

    /// S2: Stop asks first when an agent ends with the session, and names
    /// the process the row shows either way.
    #[test]
    fn stop_asks_about_a_living_agent() {
        let mut s = sessions(&[1, 2]);
        assert_eq!(s.stop(&k(1)), Some(Stop::Kill { incarnation: 1 }));
        let agent = molf_proto::AgentInfo {
            background: 0,
            name: "claude".into(),
            state: molf_proto::AgentState::Working,
            what: None,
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

    /// A screen reader's step: one row at a time, the line a step of its
    /// own, nothing past either end.
    #[test]
    fn a_step_crosses_the_line_as_a_step_of_its_own() {
        let rows = [(1, true), (2, true), (3, false), (4, false)];
        assert_eq!(step(&rows, &1, true), None, "the top");
        assert_eq!(step(&rows, &2, true), Some((0, true)));
        assert_eq!(step(&rows, &2, false), Some((1, false)), "the last pinned: down across the line");
        assert_eq!(step(&rows, &3, true), Some((2, true)), "the first unpinned: up across the line");
        assert_eq!(step(&rows, &3, false), Some((3, false)));
        assert_eq!(step(&rows, &4, false), None, "the end");
        assert_eq!(step(&rows, &9, true), None, "not shown");
        let loose = [(1, false), (2, false)];
        assert_eq!(step(&loose, &1, true), Some((0, true)), "nothing pinned: up is a pin");
    }

    /// S3, D115: a carried row takes the section of the row it goes next
    /// to; the Pinned heading is the top; across the line it lands at the
    /// line, and short of it nowhere new.
    #[test]
    fn a_carried_row_lands_in_its_neighbours_section() {
        // Two pinned, three not; 4 is carried.
        let rows = [(1, true), (2, true), (3, false), (4, false), (5, false)];
        let row = |key, after| Over::Row { key, after };
        assert_eq!(carry(&rows, &4, row(1, false)), Some((0, true)), "before a pinned row: pinned");
        assert_eq!(carry(&rows, &4, row(2, true)), Some((2, true)), "after the last pinned");
        assert_eq!(carry(&rows, &4, row(3, false)), Some((2, false)));
        assert_eq!(carry(&rows, &4, row(5, true)), Some((4, false)), "past the end");
        assert_eq!(carry(&rows, &4, Over::Top), Some((0, true)));
        assert_eq!(carry(&rows, &4, Over::Line { below: false }), Some((2, true)), "up across: the end of the pinned");
        assert_eq!(carry(&rows, &4, Over::Line { below: true }), None, "below already");
        assert_eq!(
            carry(&rows, &1, Over::Line { below: true }),
            Some((1, false)),
            "down across: the start of the others"
        );
        assert_eq!(carry(&rows, &1, Over::Line { below: false }), None);
        assert_eq!(carry(&rows, &4, row(4, false)), None, "over itself");
        assert_eq!(carry(&rows, &9, Over::Top), None, "not shown");
        // Nothing pinned: the empty Pinned slot is the top, and the line
        // has nothing above it.
        let loose = [(1, false), (2, false)];
        assert_eq!(carry(&loose, &2, Over::Top), Some((0, true)));
        assert_eq!(carry(&loose, &2, Over::Line { below: false }), Some((0, true)));
        // Everything pinned: the line is the end.
        let all = [(1, true), (2, true)];
        assert_eq!(carry(&all, &1, Over::Line { below: true }), Some((1, false)));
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

#[cfg(test)]
mod queue_tests {
    use super::*;
    use molf_proto::{Call, Lifecycle, QueuedMessage, WirePath};

    #[test]
    fn snapshots_and_updates_carry_queue_and_reply_and_calls_use_current_incarnation() {
        type K = molf_layout::SessionId;
        let key = K::new(0, 7);
        let mut sessions = Sessions::<K>::default();
        let mut info = SessionInfo {
            id: SessionId(7),
            incarnation: 3,
            name: "test".into(),
            user_name: None,
            cwd: WirePath::from("/w"),
            title: String::new(),
            cols: 80,
            rows: 24,
            lifecycle: Lifecycle::Running,
            agent: None,
            pinned: false,
            repo: None,
            ports: None,
            port_details: None,
            queued: vec![QueuedMessage { id: 9, preview: "next".into(), delivery_failed: false }],
            last_reply: Some("Finished".into()),
        };
        sessions.apply(Event::Listed(0, vec![info.clone()]));
        assert_eq!(sessions.get(&key).unwrap().last_reply.as_deref(), Some("Finished"));
        assert!(sessions.enqueue(&key, "next".into()).is_none());
        sessions.apply(Event::Online(0, true));
        assert!(matches!(sessions.enqueue(&key, "next".into()), Some(Call::Enqueue { incarnation: 3, .. })));
        assert!(matches!(sessions.dequeue(&key, 9), Some(Call::Dequeue { id: 9, .. })));
        info.queued.clear();
        info.last_reply = None;
        sessions.apply(Event::Update(0, Update::SessionChanged { session: info }));
        assert!(sessions.dequeue(&key, 9).is_none());
        assert_eq!(sessions.get(&key).unwrap().last_reply, None);
    }
}
