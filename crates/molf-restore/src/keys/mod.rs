//! The key the output is sealed with, and the system keyring it lives in
//! (D329, D330; plan restore.md, step 3).
//!
//! One rule above the rest: **a key is created only when the keyring said
//! plainly that it has no such item.** A keyring that is locked, silent or
//! failing says nothing about the key, and a new one would make every file
//! written under the old one unreadable for good. So in those cases nothing
//! is touched — neither the key nor the files — and history waits.
//!
//! The keyrings: the Secret Service on Linux, the Keychain on macOS, the
//! Credential Manager on Windows (DPAPI underneath, never locked).

use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

#[cfg(target_os = "linux")]
mod secret_service;
#[cfg(target_os = "linux")]
pub use secret_service::SecretService;

#[cfg(target_os = "macos")]
mod keychain;
#[cfg(target_os = "macos")]
pub use keychain::Keychain;

#[cfg(windows)]
mod credentials;
#[cfg(windows)]
pub use credentials::CredentialManager;

pub mod testing;

/// How long the daemon waits for the keyring at its start (restore.md,
/// step 5): a keyring that does not answer must not hold back the sessions,
/// which come back without history instead.
pub const START_TIMEOUT: Duration = Duration::from_secs(2);

pub const KEY_LEN: usize = 32;

/// A 256-bit key. Wiped when dropped, and never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct Key([u8; KEY_LEN]);

impl Key {
    /// A fresh key from the system's random source.
    pub fn generate() -> Result<Self, String> {
        use ring::rand::SecureRandom;
        let mut bytes = [0u8; KEY_LEN];
        ring::rand::SystemRandom::new().fill(&mut bytes).map_err(|_| "the system's random source failed")?;
        Ok(Self(bytes))
    }

    /// `None` for anything that is not exactly a key: an item somebody else
    /// put under our name is not ours to use, nor to replace.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        Some(Self(bytes.try_into().ok()?))
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(..)")
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        for byte in &mut self.0 {
            // Volatile, so the wipe of memory about to be freed is not
            // optimised away.
            unsafe { std::ptr::write_volatile(byte, 0) };
        }
    }
}

/// What a keyring answered when asked for the key, without creating it.
#[derive(Debug)]
pub enum Lookup {
    Found(Key),
    /// The keyring is there, open, and has no such item: the one answer
    /// that allows a new key.
    NoItem,
    /// There is a keyring, but it is locked (or has no default collection
    /// yet, which unlocking creates).
    Locked,
    /// No keyring to ask: no session bus, nothing on it that keeps secrets.
    NoStore(String),
    Failed(String),
}

/// A system keyring, as molf uses it: one item, the key.
pub trait KeyStore: Send + Sync {
    /// The key, or why not. Never creates anything and never shows a
    /// prompt.
    fn lookup(&self) -> Lookup;

    /// Store a new key. Called only after [`lookup`](Self::lookup) said
    /// [`Lookup::NoItem`].
    fn create(&self, key: &Key) -> Result<(), String>;

    /// Ask the system to unlock the keyring; this may show the system's own
    /// password prompt, and waits until it is answered. Only on the
    /// person's word (`Call::UnlockKeyring`).
    fn unlock(&self) -> Result<(), String>;

    /// Call `changed` whenever the keyring may have changed its answer —
    /// locked, unlocked, an item gone — for the conditions to be worked out
    /// again. `false` where the keyring gives no such signal; then the
    /// answer is asked again at start, on a reread of `daemon.json` and
    /// after Unlock.
    fn watch(&self, changed: Box<dyn Fn() + Send + Sync>) -> bool {
        let _ = changed;
        false
    }
}

/// The key, or why there is none — what history on disk depends on.
#[derive(Debug)]
pub enum KeyState {
    /// `created` when this very call made it: there was none before.
    Ready {
        key: Key,
        created: bool,
    },
    Locked,
    NoStore {
        detail: String,
    },
    /// The keyring did not answer in time; asked again later, its answer
    /// is used from then on.
    Silent,
    Failed {
        detail: String,
    },
}

impl KeyState {
    pub fn key(&self) -> Option<&Key> {
        match self {
            KeyState::Ready { key, .. } => Some(key),
            _ => None,
        }
    }
}

/// Ask `store` for the key, creating it only on a plain "no such item",
/// and give up after `timeout` without touching anything.
///
/// The question runs on a thread of its own: a keyring that never answers
/// must not hold up the daemon's start, and a D-Bus call cannot be
/// cancelled from outside. The thread is left to finish on its own; its
/// late answer is dropped. If that late answer was "no such item", it
/// creates the key, which the next call then finds — still never a second
/// key over an existing one.
pub fn obtain(store: Arc<dyn KeyStore>, timeout: Duration) -> KeyState {
    let (answer, answered) = mpsc::sync_channel(1);
    let asked = std::thread::Builder::new().name("keyring".into()).spawn(move || {
        let _ = answer.send(resolve(store.as_ref()));
    });
    if let Err(error) = asked {
        return KeyState::Failed { detail: format!("could not ask the keyring: {error}") };
    }
    answered.recv_timeout(timeout).unwrap_or(KeyState::Silent)
}

fn resolve(store: &dyn KeyStore) -> KeyState {
    match store.lookup() {
        Lookup::Found(key) => KeyState::Ready { key, created: false },
        Lookup::NoItem => {
            let key = match Key::generate() {
                Ok(key) => key,
                Err(detail) => return KeyState::Failed { detail },
            };
            match store.create(&key) {
                Ok(()) => {
                    tracing::info!("restore: the keyring had no key for session output; a new one is stored");
                    KeyState::Ready { key, created: true }
                }
                Err(detail) => KeyState::Failed { detail },
            }
        }
        Lookup::Locked => KeyState::Locked,
        Lookup::NoStore(detail) => KeyState::NoStore { detail },
        Lookup::Failed(detail) => KeyState::Failed { detail },
    }
}

/// What the key's state means for the person (D330), for the daemon to
/// turn into its conditions: `HistoryNoKeyring`, `HistoryKeyringLocked`,
/// `HistoryKeyringFailed`, or an `Info` beside the setting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Availability {
    Ready,
    /// A host without a desktop — a server over ssh, no session bus — and
    /// no keyring: history is quietly not kept there. `Info` at the
    /// setting, nothing in the icon.
    NoDesktop,
    /// A desktop, but nothing on it keeps secrets: "attention".
    NoKeyring,
    /// "Attention", with Unlock… among the remedies.
    Locked,
    /// A keyring that failed or did not answer: "attention".
    Failed(String),
}

/// `desktop`: whether this host has a desktop by the definition of D321 and
/// D322 (the daemon's `DesktopSource`) — known to the daemon, not here.
pub fn availability(state: &KeyState, desktop: bool) -> Availability {
    match state {
        KeyState::Ready { .. } => Availability::Ready,
        KeyState::NoStore { .. } if !desktop => Availability::NoDesktop,
        KeyState::NoStore { .. } => Availability::NoKeyring,
        KeyState::Locked => Availability::Locked,
        KeyState::Silent => Availability::Failed("the keyring did not answer".into()),
        KeyState::Failed { detail } => Availability::Failed(detail.clone()),
    }
}

/// This system's keyring. `label` is what the keyring's own window shows
/// for the item, and `keyring` what it calls a default collection Unlock…
/// has to create — a person reads both, so they come from the caller's
/// catalogue. `bus` is the session bus's address the daemon was started
/// with (Linux only; elsewhere the keyring is the logged-in user's).
pub fn system(label: String, keyring: String, bus: Option<String>) -> Arc<dyn KeyStore> {
    #[cfg(target_os = "linux")]
    return Arc::new(SecretService::new(label, keyring, bus));
    #[cfg(target_os = "macos")]
    {
        let _ = (keyring, bus);
        return Arc::new(Keychain::new(label));
    }
    #[cfg(windows)]
    {
        let _ = (keyring, bus);
        return Arc::new(CredentialManager::new(label));
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = (label, keyring, bus);
        Arc::new(NoKeyring)
    }
}

/// A system molf knows no keyring on.
pub struct NoKeyring;

impl KeyStore for NoKeyring {
    fn lookup(&self) -> Lookup {
        Lookup::NoStore("no keyring on this system".into())
    }

    fn create(&self, _: &Key) -> Result<(), String> {
        Err("no keyring on this system".into())
    }

    fn unlock(&self) -> Result<(), String> {
        Err("no keyring on this system".into())
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{Answer, MemoryKeys};
    use super::*;

    #[test]
    fn a_key_is_created_only_on_no_such_item_and_found_after() {
        let store = Arc::new(MemoryKeys::new(Answer::Empty));
        let KeyState::Ready { key: first, created: true } = obtain(store.clone(), START_TIMEOUT) else {
            panic!("an empty keyring gets a key");
        };
        let KeyState::Ready { key: again, created: false } = obtain(store.clone(), START_TIMEOUT) else {
            panic!("the stored key is found");
        };
        assert_eq!(first, again);
        assert_eq!(store.created(), 1);
    }

    #[test]
    fn a_locked_failing_absent_or_silent_keyring_gets_no_new_key() {
        for (answer, expect) in [
            (Answer::Locked, "Locked"),
            (Answer::NoStore, "NoStore"),
            (Answer::Failed, "Failed"),
            (Answer::Silent(Duration::from_millis(400)), "Silent"),
        ] {
            let store = Arc::new(MemoryKeys::new(answer));
            let state = obtain(store.clone(), Duration::from_millis(100));
            assert!(format!("{state:?}").starts_with(expect), "{state:?}");
            assert!(state.key().is_none());
            assert_eq!(store.created(), 0, "{expect}: no key is created");
        }
    }

    #[test]
    fn an_item_that_is_not_a_key_is_neither_used_nor_replaced() {
        let store = Arc::new(MemoryKeys::new(Answer::Garbage));
        assert!(matches!(obtain(store.clone(), START_TIMEOUT), KeyState::Failed { .. }));
        assert_eq!(store.created(), 0);
    }

    #[test]
    fn a_host_without_a_desktop_only_informs() {
        let none = KeyState::NoStore { detail: "no session bus".into() };
        assert_eq!(availability(&none, false), Availability::NoDesktop);
        assert_eq!(availability(&none, true), Availability::NoKeyring);
        assert_eq!(availability(&KeyState::Locked, false), Availability::Locked);
        assert!(matches!(availability(&KeyState::Silent, true), Availability::Failed(_)));
    }
}
