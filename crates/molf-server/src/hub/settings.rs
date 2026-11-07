//! `daemon.json` as the daemon reads and serves it (C1, C13), and what this
//! machine is called (D218).

use std::sync::Arc;

use molf_proto::{DaemonSettingsState, StateChange};

use super::Hub;
use molf_settings::DaemonSettings;

use crate::settings::{SettingsFile, extra_keys};

impl Hub {
    pub fn config(&self) -> DaemonSettings {
        self.config.read().unwrap().clone()
    }

    pub fn set_config(self: &Arc<Self>, config: DaemonSettings) {
        self.tray.want(config.tray);
        self.net.configure(&config.net);
        // The keyring is asked again on every reread while output is kept
        // (D330): the person may have just turned history on, or unlocked
        // it and come to look. Its answer is published when it comes.
        if self.keeping.configure(&config, || self.entries()) {
            self.keeping.ask();
        }
        self.publish_history();
        // Written and told under the registry lock, which `subscribe` reads
        // the configuration under: a subscriber gets the new values either
        // in its answer or in the change, never the old ones last.
        let registry = self.registry.lock().unwrap();
        let change = {
            let mut current = self.config.write().unwrap();
            let host = &self.machine.hostname;
            let name = |settings: &DaemonSettings| name_of(settings).unwrap_or_else(|| host.clone());
            let (was, now) = (name(&current), name(&config));
            // One name in every window and on every phone (D218); the rows
            // are this host's, and the phone hears of them the moment
            // daemon.json is reread (MB6); so does everyone of voice (V8).
            let change = StateChange {
                conditions: None,
                voice: (current.voice.enabled != config.voice.enabled).then_some(config.voice.enabled),
                files: (current.files != config.files).then_some(config.files),
                name: (was != now).then_some(now),
                extra_keys: (current.mobile.extra_keys != config.mobile.extra_keys).then(|| extra_keys(&config)),
            };
            *current = config;
            change
        };
        registry.tell_changed(&change);
    }

    /// What this host is called: `name` in daemon.json, else its hostname (D218).
    pub fn name(&self) -> String {
        name_of(&self.config.read().unwrap()).unwrap_or_else(|| self.machine.hostname.clone())
    }

    /// The machine as a hello tells it: with the name as it is now.
    pub fn machine(&self) -> molf_proto::Machine {
        molf_proto::Machine { name: self.name(), ..self.machine.clone() }
    }

    pub fn settings(&self) -> &Arc<SettingsFile> {
        &self.settings
    }

    /// Answers `reply_id` with `daemon.json`'s values, and from then on
    /// tells `client` every change. Under the store's lock: a change made
    /// in between is either in the answer or comes after it.
    pub fn subscribe_settings(&self, client: u64, reply_id: u32) {
        self.settings.with_state(|state| self.registry.lock().unwrap().subscribe_settings(client, reply_id, state));
    }

    /// What `daemon.json` could not apply, after every read: every
    /// subscriber hears the whole set again when it differs (D330).
    pub fn set_settings_conditions(&self, conditions: Vec<molf_proto::Condition>) {
        let mut registry = self.registry.lock().unwrap();
        if registry.set_settings_conditions(conditions) {
            let conditions = Some(registry.conditions());
            registry.tell_changed(&StateChange { conditions, ..Default::default() });
        }
    }

    /// The system's password window for the keyring output history keeps
    /// its key in (D329, D330). It opens on this machine's screen, so a
    /// window of another machine or a phone is refused: nobody there would
    /// see it. Answered once the window is: `None` here, the reply later —
    /// with a code, never a sentence: the window words it, and says nothing
    /// for a prompt the person closed.
    pub fn unlock_keyring(self: &Arc<Self>, client: u64, reply_id: u32) -> Option<molf_proto::CallResult> {
        use molf_proto::{CallError, CallResult, KeyringFailure, RefusedReason};
        use molf_restore::UnlockError;
        {
            let registry = self.registry.lock().unwrap();
            if registry.is_window_afar(client) || registry.is_peer(client) {
                return Some(CallResult::Error(CallError::refused(RefusedReason::LocalOnly)));
            }
        }
        let hub = Arc::downgrade(self);
        self.keeping.unlock(move |result| {
            let Some(hub) = hub.upgrade() else { return };
            let answer = match result {
                Ok(()) => CallResult::Ok,
                Err(error) => CallResult::Error(CallError::keyring(match error {
                    UnlockError::Dismissed => KeyringFailure::Dismissed,
                    UnlockError::NoKeyring => KeyringFailure::NoKeyring,
                    UnlockError::StillLocked => KeyringFailure::StillLocked,
                    UnlockError::Failed(message) => KeyringFailure::Failed { message },
                })),
            };
            hub.registry.lock().unwrap().reply_to(client, reply_id, answer);
        });
        None
    }

    pub fn settings_changed(&self, state: DaemonSettingsState) {
        self.registry.lock().unwrap().tell_settings(state);
    }
}

/// `name` in daemon.json, if it says anything: blank is the hostname.
fn name_of(settings: &DaemonSettings) -> Option<String> {
    settings.name.as_deref().map(str::trim).filter(|name| !name.is_empty()).map(str::to_string)
}
