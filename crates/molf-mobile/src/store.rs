//! What the phone keeps: its identity, its hosts, and what the person chose
//! among them (MB4, D126, D214, D239).
//!
//! One blob, handed to the foreign side as bytes: on Android it goes into a
//! file wrapped by a key from the Keystore, in tests into memory. The core
//! never touches a file itself, so the same code runs wherever the
//! interface decides to keep secrets.

use std::sync::Arc;

use molf_tls::{Fingerprint, Identity};
use serde::{Deserialize, Serialize};

/// Where the blob lives. Implemented by the interface (`with_foreign`).
#[uniffi::export(with_foreign)]
pub trait Storage: Send + Sync {
    /// `None` on a fresh install.
    fn load(&self) -> Option<Vec<u8>>;
    fn save(&self, bytes: Vec<u8>);
}

/// A daemon the phone is paired with. Its identity is the fingerprint;
/// the addresses are the last link's, refreshed by every rescan (MB4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredHost {
    pub fingerprint: String,
    pub name: String,
    pub addrs: Vec<String>,
}

impl StoredHost {
    pub fn fingerprint(&self) -> Option<Fingerprint> {
        Fingerprint::parse(&self.fingerprint)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stored {
    #[serde(default)]
    pub version: u32,
    /// `key_pem` and `cert_pem`; `None` before the first pairing.
    #[serde(default)]
    pub identity: Option<(String, String)>,
    #[serde(default)]
    pub hosts: Vec<StoredHost>,
    /// The host that turns dictation into text, by fingerprint (D203):
    /// Runs on in the phone's settings (D214). `None` lets the core choose.
    #[serde(default)]
    pub voice_host: Option<String>,
    /// The person's order of the sessions, by host fingerprint and the
    /// host's id (D210): the phone's own, not the window's.
    #[serde(default)]
    pub order: molf_core::order::Order<(String, u64)>,
    /// The computer home shows, by fingerprint, or the interface's word for
    /// all of them (D149): the app opens on it. Which one it is is no
    /// secret, but one keeper of the phone's choices beats two (D239).
    #[serde(default)]
    pub current: Option<String>,
}

impl Stored {
    pub const VERSION: u32 = 1;

    pub fn load(storage: &dyn Storage) -> Self {
        let Some(bytes) = storage.load() else { return Self::default() };
        match serde_json::from_slice::<Self>(&bytes) {
            Ok(stored) => stored,
            Err(error) => {
                // Unreadable is not a reason to start over silently: the
                // key would be gone and every host with it. Nothing is
                // written until something is paired again.
                tracing::error!("stored state unreadable: {error}");
                Self::default()
            }
        }
    }

    pub fn save(&self, storage: &dyn Storage) {
        match serde_json::to_vec(&Stored { version: Self::VERSION, ..self.clone() }) {
            Ok(bytes) => storage.save(bytes),
            Err(error) => tracing::error!("stored state not written: {error}"),
        }
    }

    pub fn identity(&self) -> Option<Identity> {
        let (key, cert) = self.identity.as_ref()?;
        Identity::from_pem(key, cert).map_err(|e| tracing::error!("stored identity unreadable: {e}")).ok()
    }
}

/// In memory, for tests and for the JVM screenshots.
#[derive(Default)]
pub struct MemoryStorage(std::sync::Mutex<Option<Vec<u8>>>);

impl Storage for MemoryStorage {
    fn load(&self) -> Option<Vec<u8>> {
        self.0.lock().unwrap().clone()
    }
    fn save(&self, bytes: Vec<u8>) {
        *self.0.lock().unwrap() = Some(bytes);
    }
}

impl MemoryStorage {
    pub fn bytes(&self) -> Option<Vec<u8>> {
        self.0.lock().unwrap().clone()
    }

    pub fn with(bytes: Vec<u8>) -> Arc<Self> {
        Arc::new(Self(std::sync::Mutex::new(Some(bytes))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a phone kept before a field was added is read, not lost: the
    /// blob holds the identity, and an unreadable one would cost every
    /// pairing.
    #[test]
    fn a_blob_without_the_newer_fields_is_read() {
        let kept = br#"{"version":1,"identity":null,"hosts":[{"fingerprint":"ab","name":"desk","addrs":[]}]}"#;
        let stored = Stored::load(MemoryStorage::with(kept.to_vec()).as_ref());
        assert_eq!(stored.hosts.len(), 1);
        assert_eq!((stored.voice_host, stored.current), (None, None));
    }
}
