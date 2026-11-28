//! Connections and what they asked for: the list, the watch, the GUI seat
//! (A4, DM8, TR3).

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use molf_proto::{CallError, CallResult, DaemonState, RefusedReason, SessionId, SessionInfo, Update, WirePath};

use super::Hub;
use crate::{
    entry::Entry,
    net::Peer,
    registry::Outbox,
    seat::{Open, Pending},
    settings::extra_keys,
};

/// The most typists remembered. Each is a few numbers, and a client makes
/// one per host for its life; this is only so that nobody can make the
/// daemon remember without end. Forgetting them all costs one thing: a
/// client that reconnects at that very moment may have a line typed twice.
const TYPISTS: usize = 65536;

/// What the daemon remembers of one typist (D361): the last input it took
/// from it, session by session, and which connection it speaks through.
/// Every connection of that typist holds the same one.
#[derive(Default)]
pub struct Taken(Mutex<TakenState>);

#[derive(Default)]
struct TakenState {
    last: HashMap<SessionId, u64>,
    /// The client that said last that this typist types on it.
    speaks: u64,
}

impl Taken {
    /// Input `id` for `session`: `take` deals with it — unless it was
    /// taken already — and the last taken for that session is returned
    /// either way. Under one lock, the dealing included: two connections
    /// of one typist — the one that broke, not yet known to have, and the
    /// one after it — may bring input at once, and whichever asked first
    /// must also reach the session first, or two keys change places.
    pub fn once(&self, session: SessionId, id: u64, take: impl FnOnce()) -> u64 {
        let mut state = self.0.lock().unwrap();
        let last = state.last.entry(session).or_insert(0);
        if id > *last {
            *last = id;
            take();
        }
        *state.last.get(&session).unwrap_or(&id)
    }

    /// What is no typing — the focus, the mouse, a key let go — is not
    /// numbered and cannot be told old from new by itself: it is `take`n
    /// only from the connection the typist speaks through. From an older
    /// one still draining it would undo what the new one said — a focus
    /// lost there after it was gained here leaves the program thinking
    /// nobody looks.
    pub fn if_spoken_through(&self, client: u64, take: impl FnOnce()) {
        let state = self.0.lock().unwrap();
        if state.speaks == client {
            take();
        }
    }
}

impl Hub {
    /// What this start of the daemon remembers of `typist`, which speaks
    /// through `client` from here on.
    pub fn typist(&self, typist: u64, client: u64) -> Arc<Taken> {
        let mut typists = self.typists.lock().unwrap();
        if typists.len() >= TYPISTS && !typists.contains_key(&typist) {
            typists.clear();
        }
        let taken: Arc<Taken> = typists.entry(typist).or_default().clone();
        taken.0.lock().unwrap().speaks = client;
        taken
    }

    pub fn add_client(&self, outbox: Outbox, peer: Option<Peer>) -> Option<u64> {
        self.registry.lock().unwrap().add_client(outbox, peer)
    }

    pub fn remove_client(self: &Arc<Self>, client: u64) {
        let entries: Vec<Arc<Entry>> = {
            let mut registry = self.registry.lock().unwrap();
            registry.remove_client(client);
            registry.all().cloned().collect()
        };
        for entry in entries {
            entry.remove_watcher(client);
        }
        self.client_gone(client);
        self.launcher.client_gone(client);
        self.consider_idle_exit();
    }

    /// A window on another machine said so in its hello (D206).
    pub fn client_is_window_afar(&self, client: u64) {
        self.registry.lock().unwrap().set_window_afar(client);
    }

    /// The client said it only watches (TR3). It may have been the last thing
    /// keeping the daemon, so the idle check runs again.
    pub fn client_watches(self: &Arc<Self>, client: u64) {
        self.registry.lock().unwrap().set_watcher(client);
        self.consider_idle_exit();
    }

    /// Answers `reply_id` with the daemon's state, and from then on tells
    /// `client` what happens to it (D259). The configuration is read only
    /// once the registry is held: `set_config` changes it under the same
    /// lock, so a change is either in the answer or told after it. Read
    /// before, a change in between reached every subscriber but this one,
    /// which then held the old value until the next change.
    pub fn subscribe(&self, client: u64, reply_id: u32) {
        let mut registry = self.registry.lock().unwrap();
        let config = self.config();
        let state = DaemonState {
            sessions: registry.snapshot(),
            conditions: registry.conditions(),
            voice: config.voice.enabled,
            name: self.name(),
            extra_keys: Some(extra_keys(&config)),
        };
        registry.subscribe(client, reply_id, state);
        registry.send_to(client, Update::Presence { notify: self.notifies(client) });
    }

    pub fn snapshot(&self) -> Vec<SessionInfo> {
        self.registry.lock().unwrap().snapshot()
    }

    // ------------------------------------------------------------ the GUI seat (A4)

    /// The seat is this machine's (A4): a window from another one never
    /// takes it, or the window here would lose its own.
    pub fn register_gui(&self, client: u64) -> Result<(), CallError> {
        let mut registry = self.registry.lock().unwrap();
        if registry.is_window_afar(client) {
            return Err(CallError::refused(RefusedReason::LocalOnly));
        }
        registry.register_gui(client)
    }

    /// Whether `client` looks without touching: somebody else holds the
    /// seat (DM8). A phone never does, nor a window on another machine: each
    /// shows the session at its own size, and the size follows whoever typed
    /// last (MB3).
    pub fn is_observer(&self, client: u64) -> bool {
        let registry = self.registry.lock().unwrap();
        !registry.is_peer(client) && !registry.is_window_afar(client) && registry.gui().is_some_and(|gui| gui != client)
    }

    /// `None` means the answer comes later, when the GUI confirms.
    pub fn open_window(
        &self,
        requester: u64,
        reply_id: u32,
        request_id: String,
        cwd: Option<WirePath>,
        stop_all: bool,
    ) -> Option<CallResult> {
        let mut registry = self.registry.lock().unwrap();
        match registry.open_window(request_id.clone(), Pending { requester, reply_id }) {
            Open::Answer(result) => Some(result),
            Open::Ask { gui } => {
                registry.send_to(gui, Update::OpenWindow { request_id, cwd, stop_all });
                None
            }
        }
    }

    pub fn window_opened(&self, request_id: &str) {
        self.registry.lock().unwrap().window_opened(request_id);
    }
}

#[cfg(test)]
mod typist_tests {
    use super::*;

    /// Typed input is taken once, by its number; what is no typing is
    /// taken only from the connection the typist last said it types on.
    #[test]
    fn a_typist_is_taken_once_and_heard_through_one_connection() {
        let taken = Taken::default();
        let session = SessionId(1);
        let mut typed = Vec::new();
        for id in [1, 2, 2, 1, 3] {
            taken.once(session, id, || typed.push(id));
        }
        assert_eq!(typed, [1, 2, 3]);
        assert_eq!(taken.once(session, 2, || unreachable!("taken already")), 3);

        taken.0.lock().unwrap().speaks = 7;
        let mut heard = Vec::new();
        for client in [6, 7, 6] {
            taken.if_spoken_through(client, || heard.push(client));
        }
        assert_eq!(heard, [7]);
    }
}
