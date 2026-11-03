//! The key the output is sealed with, and the system keyring it lives in
//! (D329, D330; spec/daemon.md DM12b).
//!
//! One rule above the rest: **a key is created only when the keyring said
//! plainly that it has no such item.** A keyring that is locked, silent or
//! failing says nothing about the key, and a new one would make every file
//! written under the old one unreadable for good. So in those cases nothing
//! is touched — neither the key nor the files — and history waits.
//!
//! The keyrings: the Secret Service on Linux, the Keychain on macOS, the
//! Credential Manager on Windows (DPAPI underneath, never locked). Every
//! question to one goes through [`Keyring`], one at a time, on a thread of
//! its own: a lookup and a create can never race each other into two keys,
//! and on macOS the process-wide "no dialogs" switch of a lookup can never
//! be up while an unlock wants its dialog.

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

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

#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub const KEY_LEN: usize = 32;

/// A 256-bit key. Wiped when dropped, and never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct Key([u8; KEY_LEN]);

impl Key {
    /// A fresh key from the system's random source; `None` when it failed,
    /// and then nothing is created rather than a key that might repeat.
    pub fn generate() -> Option<Self> {
        use ring::rand::SecureRandom;
        let mut bytes = [0u8; KEY_LEN];
        ring::rand::SystemRandom::new().fill(&mut bytes).ok()?;
        Some(Self(bytes))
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

/// Every key the keyring holds under molf's name, the oldest first: the
/// first seals, and all of them are tried to open. More than one is rare —
/// a copy the person restored, a key made by a build before keys were made
/// one at a time — and none is ever deleted: output sealed under any of them
/// still opens, and the same one seals every time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keys(Vec<Key>);

impl Keys {
    /// `None` for no keys at all.
    pub fn new(keys: Vec<Key>) -> Option<Self> {
        (!keys.is_empty()).then_some(Self(keys))
    }

    pub fn one(key: Key) -> Self {
        Self(vec![key])
    }

    /// The key new output is sealed with.
    pub fn sealing(&self) -> &Key {
        &self.0[0]
    }

    pub fn all(&self) -> &[Key] {
        &self.0
    }
}

/// What a keyring answered when asked for the key, without creating it.
#[derive(Debug)]
pub enum Lookup {
    Found(Keys),
    /// The keyring is there, open, and has no such item: the one answer
    /// that allows a new key.
    NoItem,
    /// There is a keyring, but it is locked.
    Locked,
    /// A keyring service with nothing to keep the key in: no default
    /// collection. Unlock… creates it, on the person's word only — the
    /// keyring then asks for a new password, never worth a prompt out of
    /// nowhere (D337).
    NoCollection,
    /// No keyring to ask: no session bus, nothing on it that keeps secrets.
    /// The detail is for the log.
    NoStore(String),
    Failed(Failure),
}

/// Why a keyring that is there gave no key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// Items under molf's name, none of them a key: left as they are.
    NotAKey,
    /// The keyring's own error, in its own words — for "Details", never a
    /// label.
    Service(String),
}

/// The items a keyring holds under molf's name, oldest first, as a lookup:
/// the keys among them, or why there are none. One reading for every
/// keyring, so that what counts as a key is decided once.
pub fn lookup_of<B: AsRef<[u8]>>(secrets: impl IntoIterator<Item = B>) -> Lookup {
    let mut any = false;
    let mut keys = Vec::new();
    for secret in secrets {
        any = true;
        keys.extend(Key::from_bytes(secret.as_ref()));
    }
    match Keys::new(keys) {
        Some(keys) => Lookup::Found(keys),
        None if any => Lookup::Failed(Failure::NotAKey),
        None => Lookup::NoItem,
    }
}

/// How an unlock ended without opening the keyring. Codes, not sentences:
/// the window words them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnlockError {
    /// The person closed the keyring's own window: they said no, and
    /// nothing more needs saying.
    Dismissed,
    /// There is no keyring here to unlock.
    NoKeyring,
    /// The keyring's window was answered and it is locked all the same.
    StillLocked,
    /// The keyring's own error, in its own words.
    Failed(String),
}

/// A system keyring, as molf uses it: items under one name, the key. Only
/// [`Keyring`] calls it, one call at a time.
pub trait KeyStore: Send + Sync {
    /// The keys, or why not. Never creates anything and never shows a
    /// prompt.
    fn lookup(&self) -> Lookup;

    /// Store a new key. Called only after [`lookup`](Self::lookup) said
    /// [`Lookup::NoItem`].
    fn create(&self, key: &Key) -> Result<(), Failure>;

    /// Ask the system to unlock the keyring; this may show the system's own
    /// password prompt, and waits until it is answered. On the person's
    /// word (`Call::UnlockKeyring`), or at a daemon's start with output on
    /// disk to open and a person at this screen (DM12b).
    fn unlock(&self) -> Result<(), UnlockError>;

    /// Call `changed` whenever the keyring may have changed its answer —
    /// locked, unlocked, an item gone, the keyring itself started — for the
    /// question to be asked again. `false` where the keyring gives no such
    /// signal; then the answer is asked again on a reread of `daemon.json`
    /// and after Unlock.
    fn watch(&self, changed: Box<dyn Fn() + Send + Sync>) -> bool {
        let _ = changed;
        false
    }
}

/// The key, or why there is none — what history on disk depends on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyState {
    /// `created` when this very question made the key: there was none
    /// before.
    Ready {
        keys: Keys,
        created: bool,
    },
    Locked,
    NoCollection,
    NoStore,
    Failed(Failure),
}

impl KeyState {
    pub fn keys(&self) -> Option<&Keys> {
        match self {
            KeyState::Ready { keys, .. } => Some(keys),
            _ => None,
        }
    }
}

/// Look, and create a key only on a plain "no such item". After a create
/// the keyring is asked again, so the keys are always what the keyring
/// holds — whoever else stored one in the same moment, the same one seals.
fn resolve(store: &dyn KeyStore) -> KeyState {
    match store.lookup() {
        Lookup::Found(keys) => KeyState::Ready { keys, created: false },
        Lookup::NoItem => {
            let Some(key) = Key::generate() else {
                tracing::warn!("restore: the system's random source failed; no key is made");
                return KeyState::Failed(Failure::Service("no random source".into()));
            };
            if let Err(failure) = store.create(&key) {
                return state_of(Lookup::Failed(failure));
            }
            tracing::info!("restore: the keyring had no key for session output; a new one is stored");
            match store.lookup() {
                Lookup::Found(keys) => KeyState::Ready { keys, created: true },
                // Stored and not found: a keyring that does not keep what
                // it is given is a failing one, and the key made here is
                // not used — output sealed with it could never open.
                Lookup::NoItem => KeyState::Failed(Failure::Service("the stored key is not found".into())),
                other => state_of(other),
            }
        }
        other => state_of(other),
    }
}

fn state_of(lookup: Lookup) -> KeyState {
    match lookup {
        Lookup::Found(keys) => KeyState::Ready { keys, created: false },
        Lookup::NoItem => KeyState::Failed(Failure::Service("no item after all".into())),
        Lookup::Locked => KeyState::Locked,
        Lookup::NoCollection => KeyState::NoCollection,
        Lookup::NoStore(detail) => {
            tracing::debug!("restore: no keyring: {detail}");
            KeyState::NoStore
        }
        Lookup::Failed(failure) => {
            tracing::warn!("restore: the keyring failed: {failure:?}");
            KeyState::Failed(failure)
        }
    }
}

type Unlocked = Box<dyn FnOnce(Result<(), UnlockError>) + Send>;

enum Ask {
    Look,
    Unlock(Unlocked),
}

/// The last answer and how many there were: [`Keyring::wait`] waits for
/// the first.
#[derive(Default)]
struct Latest {
    state: Mutex<Option<KeyState>>,
    answered: Condvar,
}

/// The one way to the keyring: a thread that asks it one question at a
/// time and hands every answer on as it comes — a keyring that answers
/// late is not answered for, its answer is taken whenever it arrives.
/// Asks that queue up while one is under way are answered by one look.
pub struct Keyring {
    asks: Sender<Ask>,
    latest: Arc<Latest>,
    store: Arc<dyn KeyStore>,
}

impl Keyring {
    /// Starts the thread; nothing is asked until [`ask`](Self::ask).
    /// `answered` hears each answer, on that thread.
    pub fn start(store: Arc<dyn KeyStore>, answered: impl Fn(&KeyState) + Send + 'static) -> std::io::Result<Self> {
        let (asks, questions) = mpsc::channel();
        let latest = Arc::new(Latest::default());
        let (asking, telling) = (store.clone(), latest.clone());
        std::thread::Builder::new()
            .name("keyring".into())
            .spawn(move || serve(asking.as_ref(), questions, &telling, &answered))?;
        Ok(Self { asks, latest, store })
    }

    /// Look at the keyring (again): the daemon's start, a reread of
    /// `daemon.json`, a change it signalled.
    pub fn ask(&self) {
        let _ = self.asks.send(Ask::Look);
    }

    /// The system's password window for the keyring; `done` hears how it
    /// ended once the look that follows it has answered, so the keys it
    /// opened are already [`wait`](Self::wait)'s.
    pub fn unlock(&self, done: impl FnOnce(Result<(), UnlockError>) + Send + 'static) {
        if let Err(mpsc::SendError(Ask::Unlock(done))) = self.asks.send(Ask::Unlock(Box::new(done))) {
            done(Err(UnlockError::Failed("the keyring's thread is gone".into())));
        }
    }

    /// The answer, waiting at most `timeout` for the first one; `None`
    /// while the keyring has not answered at all.
    pub fn wait(&self, timeout: Duration) -> Option<KeyState> {
        let deadline = Instant::now() + timeout;
        let mut state = self.latest.state.lock().unwrap();
        while state.is_none() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            state = self.latest.answered.wait_timeout(state, left).unwrap().0;
        }
        state.clone()
    }

    /// Ask again whenever the keyring says it changed. `false` where it
    /// does not say.
    pub fn watch(self: &Arc<Self>) -> bool {
        let keyring = Arc::downgrade(self);
        self.store.watch(Box::new(move || {
            if let Some(keyring) = keyring.upgrade() {
                keyring.ask();
            }
        }))
    }
}

fn serve(store: &dyn KeyStore, questions: Receiver<Ask>, latest: &Latest, answered: &dyn Fn(&KeyState)) {
    while let Ok(first) = questions.recv() {
        let mut unlocks = Vec::new();
        for ask in std::iter::once(first).chain(questions.try_iter()) {
            if let Ask::Unlock(done) = ask {
                unlocks.push(done);
            }
        }
        let mut ended = Vec::with_capacity(unlocks.len());
        for done in unlocks {
            let result = store.unlock();
            if let Err(error) = &result {
                tracing::info!("restore: the keyring was not unlocked: {error:?}");
            }
            ended.push((done, result));
        }
        let state = resolve(store);
        *latest.state.lock().unwrap() = Some(state.clone());
        latest.answered.notify_all();
        answered(&state);
        // Told after the look, not before: whoever waits for an unlock
        // reads the keys it opened at once (the start, DM12b), and a window
        // hears its answer with the condition already gone.
        for (done, result) in ended {
            done(result);
        }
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

    fn create(&self, _: &Key) -> Result<(), Failure> {
        Err(Failure::Service("no keyring on this system".into()))
    }

    fn unlock(&self) -> Result<(), UnlockError> {
        Err(UnlockError::NoKeyring)
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{Answer, MemoryKeys};
    use super::*;

    fn key(byte: u8) -> Key {
        Key::from_bytes(&[byte; KEY_LEN]).unwrap()
    }

    const WAIT: Duration = Duration::from_secs(10);

    fn keyring(store: &Arc<MemoryKeys>) -> Keyring {
        Keyring::start(store.clone(), |_| {}).unwrap()
    }

    #[test]
    fn a_key_is_created_only_on_no_such_item_and_found_after() {
        let store = Arc::new(MemoryKeys::new(Answer::Empty));
        let keyring = keyring(&store);
        keyring.ask();
        let Some(KeyState::Ready { keys: first, created: true }) = keyring.wait(WAIT) else {
            panic!("an empty keyring gets a key");
        };
        let again = resolve(store.as_ref());
        assert_eq!(again, KeyState::Ready { keys: first, created: false });
        assert_eq!(store.created(), 1);
    }

    #[test]
    fn a_locked_failing_or_absent_keyring_gets_no_new_key() {
        for answer in [Answer::Locked, Answer::NoStore, Answer::Failed] {
            let store = Arc::new(MemoryKeys::new(answer.clone()));
            let state = resolve(store.as_ref());
            assert!(state.keys().is_none(), "{answer:?}: {state:?}");
            assert_eq!(store.created(), 0, "{answer:?}: no key is created");
        }
    }

    /// One reading of what a keyring holds, for all three of them: keys
    /// oldest first, an item that is not a key passed over, and nothing but
    /// such items a failure — never "no item", which would make a new key
    /// beside them.
    #[test]
    fn what_a_keyring_holds_reads_as_keys_or_as_not_a_key() {
        assert!(matches!(lookup_of(Vec::<Vec<u8>>::new()), Lookup::NoItem));
        let Lookup::Found(keys) = lookup_of([vec![1; KEY_LEN], b"not a key".to_vec(), vec![2; KEY_LEN]]) else {
            panic!("two keys among them");
        };
        assert_eq!(keys.all(), [key(1), key(2)]);
        assert_eq!(keys.sealing(), &key(1));
        assert!(matches!(lookup_of([b"short".to_vec()]), Lookup::Failed(Failure::NotAKey)));
        assert!(matches!(lookup_of([vec![0; KEY_LEN + 1]]), Lookup::Failed(Failure::NotAKey)));
    }

    /// A keyring that answers after the daemon stopped waiting is not
    /// forgotten: its answer comes, and is the answer from then on.
    #[test]
    fn a_late_answer_is_taken_when_it_comes() {
        let store =
            Arc::new(MemoryKeys::new(Answer::Slow(Duration::from_millis(300), Box::new(Answer::Holds(key(4))))));
        let (heard, hear) = mpsc::channel();
        let keyring = Keyring::start(store.clone(), move |state| {
            let _ = heard.send(state.clone());
        })
        .unwrap();
        keyring.ask();
        assert_eq!(keyring.wait(Duration::from_millis(50)), None, "not yet");
        let late = hear.recv_timeout(WAIT).expect("the late answer is heard");
        assert_eq!(late.keys().map(Keys::sealing), Some(&key(4)));
        assert_eq!(keyring.wait(Duration::ZERO), Some(late));
    }

    /// Asks that pile up while the keyring is slow — the start, a reread,
    /// the keyring's own signal — are one look after the one under way, and
    /// an empty keyring gets exactly one key however many asked.
    #[test]
    fn asks_made_together_make_one_key() {
        let store = Arc::new(MemoryKeys::new(Answer::Slow(Duration::from_millis(100), Box::new(Answer::Empty))));
        let looks = Arc::new(Mutex::new(0));
        let counted = looks.clone();
        let keyring = Keyring::start(store.clone(), move |_| *counted.lock().unwrap() += 1).unwrap();
        for _ in 0..10 {
            keyring.ask();
        }
        assert!(matches!(keyring.wait(WAIT), Some(KeyState::Ready { .. })));
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(store.created(), 1);
        assert!(*looks.lock().unwrap() <= 2, "{} looks for ten asks", looks.lock().unwrap());
    }

    /// Unlock goes through the same thread, and a look follows it — before
    /// the unlock is answered: whoever waited for it reads the key at once,
    /// the one that was locked inside, not a new one.
    #[test]
    fn an_unlock_is_answered_after_the_look_it_brings() {
        let store = Arc::new(MemoryKeys::new(Answer::LockedOver(key(3))));
        let keyring = keyring(&store);
        let (done, unlocked) = mpsc::channel();
        keyring.unlock(move |result| done.send(result).unwrap());
        assert_eq!(unlocked.recv_timeout(WAIT).unwrap(), Ok(()));
        let Some(KeyState::Ready { keys, created: false }) = keyring.wait(Duration::ZERO) else {
            panic!("no key read by the time the unlock was answered: {:?}", keyring.wait(Duration::ZERO));
        };
        assert_eq!(keys.sealing().as_bytes(), key(3).as_bytes());
        assert_eq!(store.created(), 0);
    }
}
