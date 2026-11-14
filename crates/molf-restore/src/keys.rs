//! The key the output is sealed with (D348; spec/daemon.md DM12b): 32
//! random bytes in `sessions/key`, beside the sessions it opens
//! ([`Store::key`](crate::Store::key)).
//!
//! What it is for: the terminal's output on disk — a token, a password
//! someone printed — is not text a `grep`, a desktop search or an indexer
//! can find. What it is not for: whoever copies the folder whole (a backup,
//! a sync, a disk taken out) takes the key with it; that is the disk
//! encryption's job (FileVault, LUKS, BitLocker), not molf's. A key in the
//! system's keyring guarded that too, at the price of three keyrings, their
//! locked and silent states, and on macOS a password window after every
//! update of an ad-hoc signed build (D347); D348 gave it up.

const KEY_LEN: usize = 32;

/// A 256-bit key, never printed. Not wiped from memory: `ring` keeps its
/// own expanded copy and the read leaves another, so a wipe here would
/// promise what it does not keep — and the output it guards is in the
/// daemon's memory anyway.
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

    /// `None` for anything that is not exactly a key.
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
