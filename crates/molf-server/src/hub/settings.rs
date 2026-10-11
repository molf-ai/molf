//! `daemon.json` as the daemon reads and serves it (C1, C13), and what this
//! machine is called (D218).

use std::sync::Arc;

use molf_proto::{DaemonSettingsState, Update};

use super::Hub;
use crate::{config::Config, settings::SettingsFile};

impl Hub {
    pub fn config(&self) -> Config {
        self.config.read().unwrap().clone()
    }

    pub fn set_config(&self, config: Config) {
        self.tray.want(config.tray);
        self.net.configure(&config.remote);
        let (extra_keys_changed, voice_changed, name_changed) = {
            let mut current = self.config.write().unwrap();
            let changed = (
                current.extra_keys != config.extra_keys,
                current.voice.enabled != config.voice.enabled,
                current.name != config.name,
            );
            *current = config;
            changed
        };
        // One name in every window and on every phone (D218).
        if name_changed {
            let name = self.name();
            self.registry.lock().unwrap().tell_everyone(Update::Named { name });
        }
        // The rows are a property of this host, and the phone hears of a
        // change the moment daemon.json is reread (MB6); so does everyone
        // of the voice switch (V8).
        if extra_keys_changed {
            let extra_keys = self.config().extra_keys;
            self.registry.lock().unwrap().tell_devices(Update::MobileSettings { extra_keys });
        }
        if voice_changed {
            let enabled = self.config().voice.enabled;
            self.registry.lock().unwrap().broadcast(Update::Voice { enabled });
        }
    }

    /// What this computer is called: `name` in daemon.json, else its host
    /// name (D218).
    pub fn name(&self) -> String {
        self.config.read().unwrap().name.clone().unwrap_or_else(|| self.machine.host.clone())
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

    pub fn settings_changed(&self, state: DaemonSettingsState) {
        self.registry.lock().unwrap().tell_settings(state);
    }
}
