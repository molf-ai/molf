//! The list of sessions and who is listening: the sessions in
//! creation order, the connected clients with their outboxes, and the
//! conditions every subscriber is told.
//!
//! Everything here lives under the hub's one `registry` lock. Whatever is
//! sent to subscribers is built while it is held, so a client that
//! subscribes gets a snapshot and then strictly what happened after it
//! — never an older picture arriving on top of a newer one.

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::Sender,
    },
};

use molf_platform::wake::Waker;
use molf_proto::{
    CallError, CallResult, Condition, DaemonSettingsState, DaemonState, Reply, ServerMessage, SessionId, SessionInfo,
    StateChange, Update,
};
use molf_tls::Fingerprint;

use crate::{
    entry::Entry,
    net::Peer,
    seat::{Open, Pending, Seat},
};

#[derive(Default)]
struct QueueCounts {
    pending: AtomicU64,
    high_water: AtomicU64,
    /// Somebody wants this connection ended: a revoked phone, the network
    /// switched off. Its thread sees the flag on its next wake.
    closing: AtomicBool,
}

/// How much waits for one connection (`Outbox::stats`), in messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Queued {
    /// Queued and not yet written.
    pub pending: u64,
    /// The most there ever were.
    pub high_water: u64,
}

/// What anybody queues for one connection: replies, the list, agents. Its
/// thread writes them out in the order queued.
#[derive(Clone)]
pub struct Outbox {
    sender: Sender<ServerMessage>,
    counts: Arc<QueueCounts>,
    waker: Arc<Waker>,
}

impl Outbox {
    pub fn new(sender: Sender<ServerMessage>, waker: Arc<Waker>) -> Self {
        Self { sender, waker, counts: Arc::new(QueueCounts::default()) }
    }

    pub fn send(&self, message: ServerMessage) {
        // Reserve before publishing: the consumer may finish before send returns.
        let pending = self.counts.pending.fetch_add(1, Ordering::AcqRel) + 1;
        if self.sender.send(message).is_ok() {
            self.counts.high_water.fetch_max(pending, Ordering::AcqRel);
            self.waker.wake();
        } else {
            self.counts.pending.fetch_sub(1, Ordering::AcqRel);
        }
    }

    /// So many of them were written out whole.
    pub fn delivered(&self, messages: usize) {
        self.counts.pending.fetch_sub(messages as u64, Ordering::AcqRel);
    }

    /// The connection's thread queued one itself — a screen, a word about
    /// input — past this outbox: counted with the rest, so that what
    /// `stats` says is all that waits for this client.
    pub fn counted(&self) {
        let pending = self.counts.pending.fetch_add(1, Ordering::AcqRel) + 1;
        self.counts.high_water.fetch_max(pending, Ordering::AcqRel);
    }

    pub fn stats(&self) -> Queued {
        Queued {
            pending: self.counts.pending.load(Ordering::Acquire),
            high_water: self.counts.high_water.load(Ordering::Acquire),
        }
    }

    pub fn reply(&self, id: u32, result: CallResult) {
        self.send(ServerMessage::Reply(Reply { id, result }));
    }

    pub fn update(&self, update: Update) {
        self.send(ServerMessage::Update(update));
    }

    pub fn waker(&self) -> Arc<Waker> {
        self.waker.clone()
    }

    /// Asks the connection's thread to end the connection.
    pub fn close(&self) {
        self.counts.closing.store(true, Ordering::Release);
        self.waker.wake();
    }

    pub fn is_closing(&self) -> bool {
        self.counts.closing.load(Ordering::Acquire)
    }
}

struct Client {
    outbox: Outbox,
    /// Asked for the daemon's state and what happens to it (`Subscribe`).
    subscribed: bool,
    /// Said so in its hello: it looks, and does not keep the daemon.
    watcher: bool,
    /// Asked for `daemon.json` and every change of it.
    settings: bool,
    /// Came over the network: a paired phone, or a guest that may
    /// only pair. `None` is the unix socket. The connection keeps its own
    /// copy for every message it reads; this one is for what is sent to
    /// many, and follows it when a guest pairs.
    peer: Option<Peer>,
    /// Said so in its hello: a window on another machine, through
    /// `molf-server proxy`. Neither the seat's holder nor its
    /// observer.
    window_afar: bool,
}

impl Client {
    /// A paired phone, over the network; a guest is not one.
    fn is_device(&self) -> bool {
        matches!(self.peer, Some(Peer::Device(_)))
    }
}

/// What became of a session taken out of the registry.
#[derive(Debug, PartialEq, Eq)]
pub enum Removed {
    /// It was not there: somebody else took it out first.
    Absent,
    /// It was registered and had not yet been shown: nobody was told of it.
    Unlisted,
    /// It was in the list, and every subscriber must hear that it is gone.
    Listed,
}

#[derive(Default)]
pub struct Registry {
    sessions: HashMap<SessionId, Arc<Entry>>,
    /// The sessions in the list, in the order they were listed — which is
    /// creation. Nothing moves in it: where a row stands for a person
    /// is their client's. A session registered
    /// and not yet started is not in it.
    listed: Vec<SessionId>,
    clients: HashMap<u64, Client>,
    next_client: u64,
    seat: Seat,
    /// Set by the stop (`Hub::shutdown`): nothing new starts, and the ptys' ends are not
    /// natural exits. Set as well when the daemon decides to leave for
    /// being idle: from then on nobody new is served.
    pub shutting_down: bool,
    /// What the network side reports: an entry of `net.listen` not
    /// listened on, an unreadable key.
    net_conditions: Vec<Condition>,
    /// What `daemon.json` could not apply.
    settings_conditions: Vec<Condition>,
    /// Sessions whose holders need a newer daemon, left running.
    newer_sessions: u32,
    /// Whether output history can be kept (`restore.rs`).
    history_conditions: Vec<Condition>,
    /// Ids of sessions on disk: taken for new
    /// sessions, so that one never lands on a session waiting to come back.
    reserved: std::collections::HashSet<SessionId>,
}

impl Registry {
    pub fn new() -> Self {
        Self { next_client: 1, ..Default::default() }
    }

    // ------------------------------------------------------------ clients

    /// `None` once the daemon is leaving: a client served now would be
    /// talking to a daemon about to exit without telling it.
    pub fn add_client(&mut self, outbox: Outbox, peer: Option<Peer>) -> Option<u64> {
        if self.shutting_down {
            return None;
        }
        let id = self.next_client;
        self.next_client += 1;
        self.clients.insert(
            id,
            Client { outbox, subscribed: false, watcher: false, settings: false, peer, window_afar: false },
        );
        Some(id)
    }

    /// Whether a client came over the network.
    pub fn is_peer(&self, client: u64) -> bool {
        self.clients.get(&client).is_some_and(|c| c.peer.is_some())
    }

    /// A paired guest is a device from now on.
    pub fn set_peer(&mut self, client: u64, peer: Peer) {
        if let Some(slot) = self.clients.get_mut(&client) {
            slot.peer = Some(peer);
        }
    }

    /// Ends the connections of the network clients, guests or paired, whose
    /// certificate `matches` picks.
    pub fn close_peers(&self, matches: impl Fn(Fingerprint) -> bool) {
        for client in self.clients.values() {
            if client.peer.is_some_and(|peer| matches(peer.fingerprint())) {
                client.outbox.close();
            }
        }
    }

    pub fn remove_client(&mut self, client: u64) {
        self.clients.remove(&client);
        for (pending, result) in self.seat.left(client) {
            self.reply_to(pending.requester, pending.reply_id, result);
        }
    }

    /// A client counts until its hello says it only watches: a connection
    /// whose hello has not arrived yet may be a window.
    pub fn has_clients(&self) -> bool {
        self.clients.values().any(|client| !client.watcher)
    }

    pub fn set_window_afar(&mut self, client: u64) {
        if let Some(slot) = self.clients.get_mut(&client) {
            slot.window_afar = true;
        }
    }

    pub fn is_window_afar(&self, client: u64) -> bool {
        self.clients.get(&client).is_some_and(|c| c.window_afar)
    }

    pub fn set_watcher(&mut self, client: u64) {
        if let Some(slot) = self.clients.get_mut(&client) {
            slot.watcher = true;
        }
    }

    /// The snapshot and the switch to "send me what follows", as one step.
    /// `state` is everybody's: the extra keys stay with phones.
    pub fn subscribe(&mut self, client: u64, reply_id: u32, mut state: DaemonState) {
        let Some(slot) = self.clients.get_mut(&client) else { return };
        if !slot.is_device() {
            state.extra_keys = None;
        }
        slot.subscribed = true;
        slot.outbox.reply(reply_id, CallResult::State(state));
    }

    /// To every subscriber, what of it is theirs: the extra keys to paired
    /// phones only, and nothing to one for whom nothing is left.
    pub fn tell_changed(&self, change: &StateChange) {
        for client in self.clients.values().filter(|c| c.subscribed) {
            let mut change = change.clone();
            if !client.is_device() {
                change.extra_keys = None;
            }
            if !change.is_empty() {
                client.outbox.update(Update::StateChanged(change));
            }
        }
    }

    /// The values now, then every change.
    pub fn subscribe_settings(&mut self, client: u64, reply_id: u32, state: DaemonSettingsState) {
        let Some(slot) = self.clients.get_mut(&client) else { return };
        slot.settings = true;
        slot.outbox.reply(reply_id, CallResult::DaemonSettings(state));
    }

    pub fn tell_settings(&self, state: DaemonSettingsState) {
        for client in self.clients.values().filter(|c| c.settings) {
            client.outbox.update(Update::DaemonSettings(state.clone()));
        }
    }

    /// Paired phones connected now.
    pub fn devices_connected(&self) -> u32 {
        self.clients.values().filter(|c| c.is_device()).count() as u32
    }

    /// Whether a paired phone with this fingerprint is connected now.
    pub fn device_connected(&self, fingerprint: Fingerprint) -> bool {
        self.clients.values().any(|c| c.peer == Some(Peer::Device(fingerprint)))
    }

    pub fn snapshot(&self) -> Vec<SessionInfo> {
        self.listed().map(|entry| entry.info()).collect()
    }

    /// To every client that subscribed.
    pub fn broadcast(&self, update: Update) {
        for client in self.clients.values().filter(|c| c.subscribed) {
            client.outbox.update(update.clone());
        }
    }

    /// To every client that subscribed, each its own.
    pub fn broadcast_each(&self, update: impl Fn(u64) -> Update) {
        for (id, client) in self.clients.iter().filter(|(_, c)| c.subscribed) {
            client.outbox.update(update(*id));
        }
    }

    /// To every client, subscribed or not.
    pub fn tell_everyone(&self, update: Update) {
        for client in self.clients.values() {
            client.outbox.update(update.clone());
        }
    }

    pub fn send_to(&self, client: u64, update: Update) {
        if let Some(slot) = self.clients.get(&client) {
            slot.outbox.update(update);
        }
    }

    pub fn reply_to(&self, client: u64, reply_id: u32, result: CallResult) {
        if let Some(slot) = self.clients.get(&client) {
            slot.outbox.reply(reply_id, result);
        }
    }

    /// Whether anything is still queued for some connection.
    pub fn undelivered(&self) -> bool {
        self.clients.values().any(|client| client.outbox.stats().pending > 0)
    }

    // ------------------------------------------------------------ the GUI seat

    pub fn register_gui(&mut self, client: u64) -> Result<(), CallError> {
        let clients = &self.clients;
        self.seat.register(client, |id| clients.contains_key(&id))
    }

    /// The client holding the seat, if it is still connected.
    pub fn gui(&self) -> Option<u64> {
        self.seat.holder(|id| self.clients.contains_key(&id))
    }

    pub fn open_window(&mut self, request_id: String, pending: Pending) -> Open {
        let clients = &self.clients;
        self.seat.open(request_id, pending, |id| clients.contains_key(&id))
    }

    pub fn window_opened(&mut self, request_id: &str) {
        if let Some(pending) = self.seat.opened(request_id) {
            self.reply_to(pending.requester, pending.reply_id, CallResult::Ok);
        }
    }

    // ------------------------------------------------------------ sessions

    pub fn get(&self, id: SessionId) -> Option<Arc<Entry>> {
        self.sessions.get(&id).cloned()
    }

    pub fn contains(&self, id: SessionId) -> bool {
        self.sessions.contains_key(&id)
    }

    /// Whether a new session may not take `id`: one has it, or one on disk
    /// does.
    pub fn is_taken(&self, id: SessionId) -> bool {
        self.contains(id) || self.reserved.contains(&id)
    }

    pub fn reserve(&mut self, ids: impl IntoIterator<Item = SessionId>) {
        self.reserved.extend(ids);
    }

    /// Registered, not yet in the list: a program that exits at once still
    /// finds the record its exit belongs to.
    pub fn register(&mut self, entry: Arc<Entry>) {
        self.sessions.insert(entry.id, entry);
    }

    /// Into the list, at its end. `false` when the session is already gone.
    pub fn list(&mut self, id: SessionId) -> bool {
        if !self.sessions.contains_key(&id) {
            return false;
        }
        if !self.listed.contains(&id) {
            self.listed.push(id);
        }
        true
    }

    /// Into the list at its place by creation (`Entry::order`): a session
    /// brought back from disk at the start goes among the ones taken over
    /// from holders where it was made, not after them all.
    pub fn list_in_order(&mut self, id: SessionId) -> bool {
        let Some(order) = self.sessions.get(&id).map(|entry| entry.order) else {
            return false;
        };
        if !self.listed.contains(&id) {
            let sessions = &self.sessions;
            let at = self
                .listed
                .iter()
                .position(|other| sessions.get(other).is_some_and(|entry| entry.order > order))
                .unwrap_or(self.listed.len());
            self.listed.insert(at, id);
        }
        true
    }

    pub fn remove(&mut self, id: SessionId) -> Removed {
        if self.sessions.remove(&id).is_none() {
            return Removed::Absent;
        }
        let before = self.listed.len();
        self.listed.retain(|other| *other != id);
        if self.listed.len() == before { Removed::Unlisted } else { Removed::Listed }
    }

    /// Every session in the list, in creation order.
    pub fn listed(&self) -> impl Iterator<Item = &Arc<Entry>> {
        self.listed.iter().filter_map(|id| self.sessions.get(id))
    }

    /// Every session, listed or only registered.
    pub fn all(&self) -> impl Iterator<Item = &Arc<Entry>> {
        self.sessions.values()
    }

    // ------------------------------------------------------------ conditions

    /// Every part's set together: the file first, then the network,
    /// then output history, then the sessions left for a newer daemon.
    pub fn conditions(&self) -> Vec<Condition> {
        let mut conditions = self.settings_conditions.clone();
        conditions.extend(self.net_conditions.iter().cloned());
        conditions.extend(self.history_conditions.iter().cloned());
        if self.newer_sessions > 0 {
            conditions.push(Condition {
                kind: molf_proto::ConditionKind::NewerSessions { count: self.newer_sessions },
                need: molf_proto::activity::Kind::Action,
                about: None,
                remedies: Vec::new(),
            });
        }
        conditions
    }

    /// Holders left alone at the start for a newer daemon: known
    /// once, before any client is served.
    pub fn set_newer_sessions(&mut self, count: u32) {
        self.newer_sessions = count;
    }

    /// Returns whether it changed.
    pub fn set_net_conditions(&mut self, conditions: Vec<Condition>) -> bool {
        if self.net_conditions == conditions {
            return false;
        }
        self.net_conditions = conditions;
        true
    }

    /// Returns whether it changed.
    pub fn set_history_conditions(&mut self, conditions: Vec<Condition>) -> bool {
        if self.history_conditions == conditions {
            return false;
        }
        self.history_conditions = conditions;
        true
    }

    /// Returns whether it changed.
    pub fn set_settings_conditions(&mut self, conditions: Vec<Condition>) -> bool {
        if self.settings_conditions == conditions {
            return false;
        }
        self.settings_conditions = conditions;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sessions brought back from disk go where they were made among the
    /// ones taken over, which are listed first; a new one goes at the end.
    #[test]
    fn a_restored_session_is_listed_at_its_place_by_creation() {
        let mut registry = Registry::new();
        let entry = |id: u64, order: u64| Entry::with_order(SessionId(id), crate::entry::Meta::default(), order);
        for (id, order) in [(1, 10), (3, 30)] {
            registry.register(entry(id, order));
            registry.list(SessionId(id));
        }
        for (id, order) in [(2, 20), (0, 5), (4, 40)] {
            registry.register(entry(id, order));
            registry.list_in_order(SessionId(id));
        }
        registry.register(entry(9, 1));
        registry.list(SessionId(9));
        assert_eq!(registry.listed().map(|e| e.id.0).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 9]);
        assert!(!registry.list_in_order(SessionId(77)), "not registered");
    }

    #[test]
    fn concurrent_producers_share_the_peak_and_delivery_drains_the_count() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let (waker, _reader) = molf_platform::wake::pair().unwrap();
        let outbox = Outbox::new(sender, Arc::new(waker));
        std::thread::scope(|scope| {
            for _ in 0..4 {
                let outbox = outbox.clone();
                scope.spawn(move || {
                    for _ in 0..100 {
                        outbox.update(Update::ShuttingDown);
                    }
                });
            }
        });
        assert_eq!(outbox.stats(), Queued { pending: 400, high_water: 400 });
        for remaining in (0..400).rev() {
            receiver.recv().unwrap();
            outbox.delivered(1);
            assert_eq!(outbox.stats(), Queued { pending: remaining, high_water: 400 });
        }
        drop(receiver);
        outbox.update(Update::ShuttingDown);
        assert_eq!(outbox.stats(), Queued { pending: 0, high_water: 400 });
    }
}
