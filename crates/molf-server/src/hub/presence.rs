//! Which client notifies (D300): the hub's side of `presence.rs` — the
//! clock, the setting, and telling the clients.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use molf_proto::Update;
use molf_settings::daemon::NotifyDevices;

use super::Hub;
use crate::presence::Told;

impl Hub {
    /// The person is at `client` now.
    pub fn active(self: &Arc<Self>, client: u64) {
        let (devices, away) = self.notify_setting();
        if devices == NotifyDevices::All {
            // Every client notifies; one told otherwise before the setting
            // changed hears it now.
            let told = self.presence.lock().unwrap().gone_all();
            self.tell(told);
            return;
        }
        let (told, generation) = self.presence.lock().unwrap().active(client, Instant::now(), away);
        self.tell(told);
        let hub = Arc::downgrade(self);
        self.clock.after(away, move || {
            if let Some(hub) = hub.upgrade() {
                let told = hub.presence.lock().unwrap().away(generation);
                hub.tell(told);
            }
        });
    }

    /// Whether `client` is the one to notify now.
    pub(super) fn notifies(&self, client: u64) -> bool {
        let (devices, away) = self.notify_setting();
        devices == NotifyDevices::All || self.presence.lock().unwrap().notifies(client, Instant::now(), away)
    }

    pub(super) fn client_gone(&self, client: u64) {
        let told = self.presence.lock().unwrap().gone(client);
        self.tell(told);
    }

    fn tell(&self, told: Option<Told>) {
        let Some(told) = told else { return };
        self.registry.lock().unwrap().broadcast_each(|id| Update::Presence {
            notify: match told {
                Told::Only(only) => id == only,
                Told::Everyone => true,
            },
        });
    }

    fn notify_setting(&self) -> (NotifyDevices, Duration) {
        let notify = self.config().notify;
        (notify.devices, Duration::from_secs(u64::from(notify.away_minutes) * 60))
    }
}
