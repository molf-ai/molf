//! The list of sessions and who is listening (DM6, S3): the sessions in the
//! list's order, the connected clients with their outboxes, and what is
//! written down of it all.
//!
//! Everything here lives under the hub's one `registry` lock. Whatever is
//! sent to subscribers is built while it is held, so a client that
//! subscribes gets a snapshot and then strictly what happened after it
//! (PR11) — never an older picture arriving on top of a newer one.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::Sender,
    },
};

use molf_platform::{persist::Writer, wake::Waker};
use molf_proto::{
    CallError, CallResult, DaemonProblem, DaemonSettingsState, Reply, ServerMessage, SessionId, SessionInfo, Update,
};
use molf_tls::Fingerprint;

use crate::{
    entry::Entry,
    remote::Peer,
    seat::{Open, Pending, Seat},
    state::{DaemonState, SessionState},
};

#[derive(Default)]
struct QueueCounts {
    pending: AtomicU64,
    high_water: AtomicU64,
    /// Somebody wants this connection ended: a revoked phone, the network
    /// switched off (MB4, MB5). Its thread sees the flag on its next wake.
    closing: AtomicBool,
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

    pub fn delivered(&self) {
        self.counts.pending.fetch_sub(1, Ordering::AcqRel);
    }

    /// Messages queued and not yet written, and the most there ever were.
    pub fn stats(&self) -> (u64, u64) {
        (self.counts.pending.load(Ordering::Acquire), self.counts.high_water.load(Ordering::Acquire))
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
    /// Asked for the list and what happens to it (`SubscribeSessions`).
    subscribed: bool,
    /// Said so in its hello: it looks, and does not keep the daemon (TR3).
    watcher: bool,
    /// Asked for `daemon.json` and every change of it (C13).
    settings: bool,
    /// Came over the network (MB5): a paired phone, or a guest that may
    /// only pair. `None` is the unix socket. The connection keeps its own
    /// copy for every message it reads; this one is for what is sent to
    /// many, and follows it when a guest pairs.
    remote: Option<Peer>,
    /// Said so in its hello: a window on another machine, through
    /// `molf-server proxy` (D206). Neither the seat's holder nor its
    /// observer.
    window_afar: bool,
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
    /// The order the list shows: creation, then whatever the person moved
    /// (S3). A session registered and not yet started is not in it.
    order: Vec<SessionId>,
    clients: HashMap<u64, Client>,
    next_client: u64,
    seat: Seat,
    /// Set by `Shutdown`: nothing new starts, and the ptys' ends are not
    /// natural exits (DM4). Set as well when the daemon decides to leave for
    /// being idle: from then on nobody new is served.
    pub shutting_down: bool,
    /// Why the state file could not be read, for this whole run.
    load_problem: Option<DaemonProblem>,
    /// Why the last write of the state file failed, until one succeeds.
    write_problem: Option<DaemonProblem>,
    /// What the network side reports: an entry of `remote.listen` not
    /// listened on, an unreadable key (MB5).
    remote_problems: Vec<DaemonProblem>,
}

impl Registry {
    pub fn new(load_problem: Option<DaemonProblem>) -> Self {
        Self { next_client: 1, load_problem, ..Default::default() }
    }

    // ------------------------------------------------------------ clients

    /// `None` once the daemon is leaving: a client served now would be
    /// talking to a daemon about to exit without telling it.
    pub fn add_client(&mut self, outbox: Outbox, remote: Option<Peer>) -> Option<u64> {
        if self.shutting_down {
            return None;
        }
        let id = self.next_client;
        self.next_client += 1;
        self.clients.insert(
            id,
            Client { outbox, subscribed: false, watcher: false, settings: false, remote, window_afar: false },
        );
        Some(id)
    }

    /// Whether a client came over the network.
    pub fn is_remote(&self, client: u64) -> bool {
        self.clients.get(&client).is_some_and(|c| c.remote.is_some())
    }

    /// A paired guest is a device from now on.
    pub fn set_remote(&mut self, client: u64, peer: Peer) {
        if let Some(slot) = self.clients.get_mut(&client) {
            slot.remote = Some(peer);
        }
    }

    /// Ends the connections of the network clients, guests or paired, whose
    /// certificate `matches` picks.
    pub fn close_remote_clients(&self, matches: impl Fn(Fingerprint) -> bool) {
        for client in self.clients.values() {
            if client.remote.is_some_and(|peer| matches(peer.fingerprint())) {
                client.outbox.close();
            }
        }
    }

    /// To every paired phone (MB6); a guest learns nothing of the host.
    pub fn tell_devices(&self, update: Update) {
        for client in self.clients.values().filter(|c| matches!(c.remote, Some(Peer::Device(_)))) {
            client.outbox.update(update.clone());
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

    /// The snapshot and the switch to "send me what follows", as one step:
    /// the answer, then the daemon's problems, then whether voice is on
    /// (V8), then whatever happens next.
    pub fn subscribe(&mut self, client: u64, reply_id: u32, voice: bool) {
        let sessions = self.snapshot();
        let problems = self.problems();
        let Some(slot) = self.clients.get_mut(&client) else { return };
        slot.subscribed = true;
        slot.outbox.reply(reply_id, CallResult::Sessions { sessions });
        slot.outbox.update(Update::Problems { problems });
        slot.outbox.update(Update::Voice { enabled: voice });
    }

    /// The values now, then every change (C13).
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
        self.clients.values().filter(|c| matches!(c.remote, Some(Peer::Device(_)))).count() as u32
    }

    /// Whether a paired phone with this fingerprint is connected now.
    pub fn device_connected(&self, fingerprint: Fingerprint) -> bool {
        self.clients.values().any(|c| c.remote == Some(Peer::Device(fingerprint)))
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
        self.clients.values().any(|client| client.outbox.stats().0 > 0)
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

    /// Registered, not yet in the list: a program that exits at once still
    /// finds the record its exit belongs to (DM6).
    pub fn register(&mut self, entry: Arc<Entry>) {
        self.sessions.insert(entry.id, entry);
    }

    /// Into the list, at the end of its section. `false` when the session
    /// is already gone.
    pub fn list(&mut self, id: SessionId) -> bool {
        let Some(entry) = self.sessions.get(&id) else { return false };
        if !self.order.contains(&id) {
            let at = if entry.meta.lock().unwrap().pinned { self.pinned_count() } else { self.order.len() };
            self.order.insert(at, id);
        }
        true
    }

    fn pinned(&self, id: SessionId) -> bool {
        self.sessions.get(&id).is_some_and(|entry| entry.meta.lock().unwrap().pinned)
    }

    fn pinned_count(&self) -> usize {
        self.order.iter().take_while(|id| self.pinned(**id)).count()
    }

    pub fn remove(&mut self, id: SessionId) -> Removed {
        if self.sessions.remove(&id).is_none() {
            return Removed::Absent;
        }
        let before = self.order.len();
        self.order.retain(|other| *other != id);
        if self.order.len() == before { Removed::Unlisted } else { Removed::Listed }
    }

    /// Moves a session to `index` of the list, into the section `pinned`
    /// names. Pinned sessions come first whatever the index says (D115): one
    /// dropped among the others stops at the boundary. Returns the new order
    /// and whether the session changed sides.
    pub fn reorder(&mut self, id: SessionId, index: u32, pinned: bool) -> Option<(Vec<SessionId>, bool)> {
        let from = self.order.iter().position(|other| *other == id)?;
        let flipped = {
            let mut meta = self.sessions.get(&id)?.meta.lock().unwrap();
            std::mem::replace(&mut meta.pinned, pinned) != pinned
        };
        self.order.remove(from);
        let to = (index as usize).min(self.order.len());
        self.order.insert(to, id);
        // Stable: within each section the person's order stays.
        let (mut first, rest): (Vec<SessionId>, Vec<SessionId>) =
            self.order.iter().partition(|other| self.pinned(**other));
        first.extend(rest);
        self.order = first;
        Some((self.order.clone(), flipped))
    }

    /// Every session in the list, in its order.
    pub fn listed(&self) -> impl Iterator<Item = &Arc<Entry>> {
        self.order.iter().filter_map(|id| self.sessions.get(id))
    }

    /// Every session, listed or only registered.
    pub fn all(&self) -> impl Iterator<Item = &Arc<Entry>> {
        self.sessions.values()
    }

    // ------------------------------------------------------------ problems

    pub fn problems(&self) -> Vec<DaemonProblem> {
        self.load_problem.iter().chain(&self.write_problem).chain(&self.remote_problems).cloned().collect()
    }

    /// Returns whether it changed.
    pub fn set_remote_problems(&mut self, problems: Vec<DaemonProblem>) -> bool {
        if self.remote_problems == problems {
            return false;
        }
        self.remote_problems = problems;
        true
    }

    /// Returns whether it changed.
    pub fn set_write_problem(&mut self, problem: Option<DaemonProblem>) -> bool {
        if self.write_problem == problem {
            return false;
        }
        self.write_problem = problem;
        true
    }

    fn document(&self) -> DaemonState {
        DaemonState {
            version: <DaemonState as molf_platform::persist::Versioned>::VERSION,
            sessions: self.listed().map(|entry| entry.saved()).collect::<Vec<SessionState>>(),
        }
    }
}

/// `state.json` (DM12): written when what it holds changes, and only then.
pub struct Persist {
    /// `None` when the state file could be neither read nor set aside: it is
    /// left alone rather than replaced (ST8).
    writer: Option<Writer>,
    /// What was last handed to the writer. Most changes of a session — an
    /// agent's state, a title — touch nothing written down, and are not a
    /// reason to serialise the whole list.
    last: Mutex<Option<DaemonState>>,
}

impl Persist {
    pub fn new(writer: Option<Writer>) -> Self {
        Self { writer, last: Mutex::new(None) }
    }

    /// Takes the registry's guard: the document is read under it, and the
    /// guard is let go before the document is compared and serialised. The
    /// turn is kept by `last`, taken before the registry is released, so two
    /// saves reach the writer in the order their documents were read.
    pub fn save(&self, registry: MutexGuard<'_, Registry>) {
        let Some(writer) = &self.writer else { return };
        let document = registry.document();
        let mut last = self.last.lock().unwrap();
        drop(registry);
        if last.as_ref() != Some(&document) {
            writer.save(&document);
            *last = Some(document);
        }
    }

    /// Writes whatever is pending, now. For leaving.
    pub fn flush(&self) {
        if let Some(writer) = &self.writer {
            writer.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(outbox.stats(), (400, 400));
        for remaining in (0..400).rev() {
            receiver.recv().unwrap();
            outbox.delivered();
            assert_eq!(outbox.stats(), (remaining, 400));
        }
        drop(receiver);
        outbox.update(Update::ShuttingDown);
        assert_eq!(outbox.stats(), (0, 400));
    }
}
