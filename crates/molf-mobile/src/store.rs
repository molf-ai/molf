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
    /// `None` on a fresh install; an error when something is kept but
    /// cannot be read back — on Android, a file whose Keystore key is gone
    /// or no longer opens it (`AEADBadTagException`).
    fn load(&self) -> Result<Option<Vec<u8>>, StorageError>;
    fn save(&self, bytes: Vec<u8>);
}

/// What kept bytes failed to come back as.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Error)]
pub enum StorageError {
    Unreadable { reason: String },
}

impl std::fmt::Display for StorageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StorageError::Unreadable { reason } => write!(f, "unreadable: {reason}"),
        }
    }
}

impl std::error::Error for StorageError {}

// Any other exception the interface throws from `load` is still an
// unreadable store, not a panic across the boundary.
impl From<uniffi::UnexpectedUniFFICallbackError> for StorageError {
    fn from(error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        StorageError::Unreadable { reason: error.reason }
    }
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
    pub order: molf_core::order::Order<crate::types::SessionId>,
    /// The host home shows, by fingerprint (D149): the app opens on it.
    /// Which one it is is no secret, but one keeper of the phone's choices
    /// beats two (D239). Kept as an earlier build wrote it — a host in a
    /// variant, or the word for all of them — it names no host: home opens
    /// on the first one once, and the blob with the identity in it still
    /// loads.
    #[serde(default, deserialize_with = "lenient")]
    pub current: Option<String>,
}

/// A value that does not read is no value, rather than a blob that does
/// not load.
fn lenient<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| serde_json::from_value(value).ok()))
}

impl Stored {
    pub const VERSION: u32 = 1;

    /// What was kept, or nothing. Bytes that cannot be read back — the
    /// key gone, or a blob that does not parse — start the phone empty, as
    /// a fresh install: there is nothing to recover them with here, and
    /// refusing to start would keep the person from pairing again.
    pub fn load(storage: &dyn Storage) -> Self {
        let bytes = match storage.load() {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return Self::default(),
            Err(error) => {
                tracing::error!("stored state not loaded: {error}");
                return Self::default();
            }
        };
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

    /// The blob as it would be written now. Made under the lock of the
    /// state, written after it is let go (`Inner::write`).
    pub fn bytes(&self) -> Option<Vec<u8>> {
        serde_json::to_vec(&Stored { version: Self::VERSION, ..self.clone() })
            .map_err(|error| tracing::error!("stored state not written: {error}"))
            .ok()
    }

    pub fn identity(&self) -> Option<Identity> {
        let (key, cert) = self.identity.as_ref()?;
        Identity::from_pem(key, cert).map_err(|e| tracing::error!("stored identity unreadable: {e}")).ok()
    }
}

/// In memory, for tests and for the JVM screenshots.
#[derive(Default)]
pub struct MemoryStorage(parking_lot::Mutex<Option<Vec<u8>>>);

impl Storage for MemoryStorage {
    fn load(&self) -> Result<Option<Vec<u8>>, StorageError> {
        Ok(self.0.lock().clone())
    }
    fn save(&self, bytes: Vec<u8>) {
        *self.0.lock() = Some(bytes);
    }
}

impl MemoryStorage {
    pub fn bytes(&self) -> Option<Vec<u8>> {
        self.0.lock().clone()
    }

    pub fn with(bytes: Vec<u8>) -> Arc<Self> {
        Arc::new(Self(parking_lot::Mutex::new(Some(bytes))))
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

    /// The current host as an earlier build kept it — a host in a variant,
    /// or "all" — is no choice, and the hosts with it are still read; one
    /// kept now comes back as it was.
    #[test]
    fn a_current_of_an_earlier_build_is_no_choice() {
        let hosts = ["ab".to_string()];
        let kept = br#"{"version":1,"hosts":[{"fingerprint":"ab","name":"desk","addrs":[]}],"current":"All"}"#;
        let stored = Stored::load(MemoryStorage::with(kept.to_vec()).as_ref());
        assert_eq!(stored.hosts.len(), 1);
        assert_eq!(crate::types::current(None, stored.current.clone(), &hosts).as_deref(), Some("ab"), "the first");
        let kept = br#"{"version":1,"hosts":[],"current":{"Host":{"id":"ab"}}}"#;
        assert_eq!(Stored::load(MemoryStorage::with(kept.to_vec()).as_ref()).current, None);
        let now = Stored { current: Some("ab".into()), ..stored };
        let again = Stored::load(MemoryStorage::with(now.bytes().unwrap()).as_ref());
        assert_eq!(again.current.as_deref(), Some("ab"));
    }

    struct Unopenable;

    impl Storage for Unopenable {
        fn load(&self) -> Result<Option<Vec<u8>>, StorageError> {
            Err(StorageError::Unreadable { reason: "AEADBadTagException".into() })
        }
        fn save(&self, _bytes: Vec<u8>) {}
    }

    /// A key that no longer opens the blob starts the phone as a fresh
    /// install, rather than failing to start at all.
    #[test]
    fn an_unopenable_store_starts_empty() {
        assert_eq!(Stored::load(&Unopenable), Stored::default());
    }
}
