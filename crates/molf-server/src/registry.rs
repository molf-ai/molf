//! The list of sessions and who is listening (DM6, S3): the sessions in
//! creation order, the connected clients with their outboxes, and what is
//! written down of it all.
//!
//! Everything here lives under the hub's one `registry` lock. Whatever is
//! sent to subscribers is built while it is held, so a client that
//! subscribes gets a snapshot and then strictly what happened after it
//! (PR11) — never an older picture arriving on top of a newer one.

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
    CallError, CallResult, DaemonProblem, DaemonSettingsState, DaemonState, InWindow, RefusedReason, Reply,
    ServerMessage, SessionId, SessionInfo, StateChange, TrayFeed, Update,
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
    /// Asked for the daemon's state and what happens to it (`Subscribe`).
    subscribed: bool,
    /// Said so in its hello: it looks, and does not keep the daemon (TR3).
    watcher: bool,
    /// Asked for `daemon.json` and every change of it (C13).
    settings: bool,
    /// Came over the network (MB5): a paired phone, or a guest that may
    /// only pair. `None` is the unix socket. The connection keeps its own
    /// copy for every message it reads; this one is for what is sent to
    /// many, and follows it when a guest pairs.
    peer: Option<Peer>,
    /// Said so in its hello: a window on another machine, through
    /// `molf-server proxy` (D206). Neither the seat's holder nor its
    /// observer.
    window_afar: bool,
    /// Asked for the window's feed for the tray (`WatchTrayFeed`, D411).
    tray_feed: bool,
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
    /// creation (S3). Nothing moves in it: where a row stands for a person
    /// is their client's (D210, D233), pinned or not. A session registered
    /// and not yet started is not in it.
    listed: Vec<SessionId>,
    clients: HashMap<u64, Client>,
    next_client: u64,
    seat: Seat,
    /// Set by `Shutdown`: nothing new starts, and the ptys' ends are not
    /// natural exits (DM4). Set as well when the daemon decides to leave for
    /// being idle: from then on nobody new is served.
    pub shutting_down: bool,
    /// Kept for late subscribers, but never carried into another daemon run.
    pub restarted: Vec<molf_proto::RestartedSession>,
    /// What the network side reports: an entry of `net.listen` not
    /// listened on, an unreadable key (MB5).
    net_problems: Vec<DaemonProblem>,
    /// The seat holder's last `FeedTray` (D411); empty without a holder.
    tray_feed: TrayFeed,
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
            Client {
                outbox,
                subscribed: false,
                watcher: false,
                settings: false,
                peer,
                window_afar: false,
                tray_feed: false,
            },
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
        // The feed is the holder's view; a window process that is gone
        // shows nothing any more, and the tray must not show it either.
        let holder_left = self.seat.is_holder(client);
        for (pending, result) in self.seat.left(client) {
            self.reply_to(pending.requester, pending.reply_id, result);
        }
        if holder_left && self.tray_feed != TrayFeed::default() {
            self.tray_feed = TrayFeed::default();
            self.tell_tray_feed();
        }
    }

    /// A client counts until its hello says it only watches: a connection
    /// whose hello has not arrived yet may be a window.
    pub fn has_clients(&self) -> bool {
        self.clients.values().any(|client| !client.watcher)
    }

    /// Whether somebody shows the accounts to a person: a window, here or
    /// afar, or a paired phone holds the daemon's state. What the accounts'
    /// usage is asked for (D295, D340). Not the tray, nor a guest — which
    /// never subscribes.
    pub fn has_viewers(&self) -> bool {
        self.clients.values().any(|client| client.subscribed && !client.watcher)
    }

    /// Only subscribed windows need the port chips, not the tray or phones.
    pub fn has_port_viewers(&self) -> bool {
        self.clients.values().any(|client| client.subscribed && !client.watcher && client.peer.is_none())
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

    /// The snapshot and the switch to "send me what follows", as one step
    /// (D259). `state` is everybody's: the extra keys stay with phones. The
    /// accounts go to phones too (D340): the person away from the desk
    /// sees the limits and switches from there.
    pub fn subscribe(&mut self, client: u64, reply_id: u32, mut state: DaemonState) {
        let Some(slot) = self.clients.get_mut(&client) else { return };
        if !slot.is_device() {
            state.extra_keys = None;
        }
        slot.subscribed = true;
        slot.outbox.reply(reply_id, CallResult::State(state));
    }

    /// To every subscriber, what of it is theirs: the extra keys to paired
    /// phones only (MB6), and nothing to one for whom nothing is left.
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

    /// The seat, and what the tray asked to show while nobody held it
    /// (D412), sent to the new holder behind the answer.
    pub fn register_gui(&mut self, client: u64) -> Result<Option<InWindow>, CallError> {
        let clients = &self.clients;
        self.seat.register(client, |id| clients.contains_key(&id))?;
        Ok(self.seat.take_waiting_show(std::time::Instant::now()))
    }

    /// A click in the tray (D412): to the seat's holder, or kept for the
    /// next one and refused with `no_gui`.
    pub fn show_in_window(&mut self, what: InWindow) -> Result<(), CallError> {
        let clients = &self.clients;
        let gui = self.seat.show(what.clone(), std::time::Instant::now(), |id| clients.contains_key(&id))?;
        self.send_to(gui, Update::ShowInWindow { what });
        Ok(())
    }

    /// The holder's view for the tray (D411), to everyone watching it when
    /// it is different. Anybody else is refused: a second window process
    /// is handing over and leaving, and a window afar has its own tray.
    pub fn feed_tray(&mut self, client: u64, feed: TrayFeed) -> Result<(), CallError> {
        match self.gui() {
            Some(gui) if gui == client => {}
            Some(_) => return Err(CallError::refused(RefusedReason::GuiAlreadyRegistered)),
            None => return Err(CallError::refused(RefusedReason::NoGui)),
        }
        if self.tray_feed != feed {
            self.tray_feed = feed;
            self.tell_tray_feed();
        }
        Ok(())
    }

    /// The feed as it is now, then every new one (D411).
    pub fn watch_tray_feed(&mut self, client: u64) {
        let Some(slot) = self.clients.get_mut(&client) else { return };
        slot.tray_feed = true;
        slot.outbox.update(Update::TrayFeed(self.tray_feed.clone()));
    }

    fn tell_tray_feed(&self) {
        for client in self.clients.values().filter(|c| c.tray_feed) {
            client.outbox.update(Update::TrayFeed(self.tray_feed.clone()));
        }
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

    pub fn remove(&mut self, id: SessionId) -> Removed {
        if self.sessions.remove(&id).is_none() {
            return Removed::Absent;
        }
        let before = self.listed.len();
        self.listed.retain(|other| *other != id);
        if self.listed.len() == before { Removed::Unlisted } else { Removed::Listed }
    }

    /// Pins a session or unpins it (D115). Only the flag: where the row
    /// then stands is its client's (D210, D233). Whether the session changed
    /// sides; `None` when there is no such session in the list.
    pub fn set_pinned(&mut self, id: SessionId, pinned: bool) -> Option<bool> {
        if !self.listed.contains(&id) {
            return None;
        }
        let mut meta = self.sessions.get(&id)?.meta.lock().unwrap();
        Some(std::mem::replace(&mut meta.pinned, pinned) != pinned)
    }

    /// Every session in the list, in creation order.
    pub fn listed(&self) -> impl Iterator<Item = &Arc<Entry>> {
        self.listed.iter().filter_map(|id| self.sessions.get(id))
    }

    /// Every session, listed or only registered.
    pub fn all(&self) -> impl Iterator<Item = &Arc<Entry>> {
        self.sessions.values()
    }

    // ------------------------------------------------------------ problems

    pub fn problems(&self) -> Vec<DaemonProblem> {
        self.net_problems.clone()
    }

    /// Returns whether it changed.
    pub fn set_net_problems(&mut self, problems: Vec<DaemonProblem>) -> bool {
        if self.net_problems == problems {
            return false;
        }
        self.net_problems = problems;
        true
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
