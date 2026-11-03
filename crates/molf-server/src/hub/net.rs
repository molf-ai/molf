//! The phone's network meets the list of clients (MB5): who is connected,
//! what the network's conditions are, which connections end with a device.
//! The network itself is `crate::net`; this is only what needs the registry.

use std::sync::Arc;

use molf_proto::{DeviceInfo, NetStatus, StateChange};

use super::Hub;
use crate::net::{Net, Peer};

impl Hub {
    pub fn net(&self) -> &Arc<Net> {
        &self.net
    }

    /// What the network side does now (MB5), for the settings window.
    pub fn net_status(&self) -> NetStatus {
        let connected = self.registry.lock().unwrap().devices_connected();
        self.net.status(connected)
    }

    /// The paired phones, each marked with whether it is connected now.
    pub fn devices(&self) -> Vec<DeviceInfo> {
        let registry = self.registry.lock().unwrap();
        let mut devices = self.net.devices();
        for device in &mut devices {
            device.connected = molf_tls::Fingerprint::parse(&device.fingerprint)
                .is_some_and(|fingerprint| registry.device_connected(fingerprint));
        }
        devices
    }

    /// The network side's conditions changed: every subscriber hears the
    /// whole set again (D91, D330).
    pub fn net_conditions_changed(&self) {
        let conditions = self.net.conditions();
        let mut registry = self.registry.lock().unwrap();
        if registry.set_net_conditions(conditions) {
            let conditions = Some(registry.conditions());
            registry.tell_changed(&StateChange { conditions, ..Default::default() });
        }
    }

    pub fn close_peers(&self, matches: impl Fn(molf_tls::Fingerprint) -> bool) {
        self.registry.lock().unwrap().close_peers(matches);
    }

    pub fn set_peer(&self, client: u64, peer: Peer) {
        self.registry.lock().unwrap().set_peer(client, peer);
    }
}
