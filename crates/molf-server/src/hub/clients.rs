//! Connections and what they asked for: the list, the watch, the GUI seat
//! (A4, DM8, TR3).

use std::sync::Arc;

use molf_proto::{
    CallError, CallResult, DaemonState, InWindow, RefusedReason, SessionInfo, TrayFeed, Update, WirePath,
};

use super::Hub;
use crate::{
    entry::Entry,
    net::Peer,
    registry::Outbox,
    seat::{Open, Pending},
    settings::extra_keys,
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
        self.chat_forget(client, &entries);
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

    /// Answers `reply_id` with the daemon's state, and from then on tells
    /// `client` what happens to it (D259). The configuration is read only
    /// once the registry is held: `set_config` changes it under the same
    /// lock, so a change is either in the answer or told after it. Read
    /// before, a change in between reached every subscriber but this one,
    /// which then held the old value until the next change.
    pub fn subscribe(self: &Arc<Self>, client: u64, reply_id: u32) {
        let mut registry = self.registry.lock().unwrap();
        let config = self.config();
        let state = DaemonState {
            sessions: registry.snapshot(),
            problems: registry.problems(),
            voice: config.voice.enabled,
            name: self.name(),
            extra_keys: Some(extra_keys(&config)),
            accounts: Some(self.accounts.claude.shown.lock().unwrap().clone()),
            codex_accounts: Some(self.accounts.codex.shown.lock().unwrap().clone()),
            integrations: Some(self.integrations.list()),
            restarted: (!registry.restarted.is_empty()).then(|| Box::new(registry.restarted.clone())),
        };
        registry.subscribe(client, reply_id, state);
        drop(registry);
        // A window or a phone may be the first to watch: the usage is asked
        // now.
        self.accounts.wake.raise();
        self.arm_periodic_ports();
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
        // A click in the tray that started this window process (D412).
        if let Some(what) = registry.register_gui(client)? {
            registry.send_to(client, Update::ShowInWindow { what });
        }
        Ok(())
    }

    // ------------------------------------------------------------ the tray (D411, D412)

    /// The tray is this machine's, and so is what it asks: a window afar
    /// neither feeds it nor is shown its clicks.
    fn this_machine(registry: &crate::registry::Registry, client: u64) -> Result<(), CallError> {
        if registry.is_window_afar(client) {
            return Err(CallError::refused(RefusedReason::LocalOnly));
        }
        Ok(())
    }

    pub fn feed_tray(&self, client: u64, feed: TrayFeed) -> Result<(), CallError> {
        let mut registry = self.registry.lock().unwrap();
        Self::this_machine(&registry, client)?;
        registry.feed_tray(client, feed)
    }

    pub fn watch_tray_feed(&self, client: u64) -> Result<(), CallError> {
        let mut registry = self.registry.lock().unwrap();
        Self::this_machine(&registry, client)?;
        registry.watch_tray_feed(client);
        Ok(())
    }

    pub fn show_in_window(&self, client: u64, what: InWindow) -> Result<(), CallError> {
        let mut registry = self.registry.lock().unwrap();
        Self::this_machine(&registry, client)?;
        registry.show_in_window(what)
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
