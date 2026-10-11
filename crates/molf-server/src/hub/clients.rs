//! Connections and what they asked for: the list, the watch, the GUI seat
//! (A4, DM8, TR3).

use std::sync::Arc;

use molf_proto::{CallError, CallResult, RefusedReason, SessionInfo, Update, WirePath};

use super::Hub;
use crate::{
    entry::Entry,
    net::Peer,
    registry::Outbox,
    seat::{Open, Pending},
};

impl Hub {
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

    /// Answers `reply_id` with the list, and from then on tells `client`
    /// what happens to it.
    pub fn subscribe(&self, client: u64, reply_id: u32) {
        let voice = self.config().voice.enabled;
        self.registry.lock().unwrap().subscribe(client, reply_id, voice);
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
    ) -> Option<CallResult> {
        let mut registry = self.registry.lock().unwrap();
        match registry.open_window(request_id.clone(), Pending { requester, reply_id }) {
            Open::Answer(result) => Some(result),
            Open::Ask { gui } => {
                registry.send_to(gui, Update::OpenWindow { request_id, cwd });
                None
            }
        }
    }

    pub fn window_opened(&self, request_id: &str) {
        self.registry.lock().unwrap().window_opened(request_id);
    }
}
