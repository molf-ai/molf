//! The key in the macOS Keychain, as a generic password.
//!
//! Not verified on a Mac (D330): written against `security-framework` 3.7
//! and Apple's documented status codes. What it assumes — that a lookup
//! with user interaction disabled answers `errSecInteractionNotAllowed`
//! for a locked keychain or an access the person has not allowed, instead
//! of showing a dialog — is the assumption to check on the laptop first.

use security_framework::os::macos::keychain::SecKeychain;
use security_framework::passwords::{PasswordOptions, generic_password, set_generic_password_options};

use super::{Failure, Key, KeyStore, Lookup, UnlockError, lookup_of};

const SERVICE: &str = "molf";
const ACCOUNT: &str = "session-output";

// Security framework status codes (SecBase.h).
const ITEM_NOT_FOUND: i32 = -25300;
const INTERACTION_NOT_ALLOWED: i32 = -25308;
const NOT_AVAILABLE: i32 = -25291;
const NO_SUCH_KEYCHAIN: i32 = -25294;

pub struct Keychain {
    label: String,
}

impl Keychain {
    pub fn new(label: String) -> Self {
        Self { label }
    }
}

fn options() -> PasswordOptions {
    PasswordOptions::new_generic_password(SERVICE, ACCOUNT)
}

fn read() -> Lookup {
    match generic_password(options()) {
        // One item per service and account: the Keychain keeps no second.
        Ok(bytes) => lookup_of([bytes]),
        Err(error) => match error.code() {
            ITEM_NOT_FOUND => Lookup::NoItem,
            INTERACTION_NOT_ALLOWED => Lookup::Locked,
            NOT_AVAILABLE | NO_SUCH_KEYCHAIN => Lookup::NoStore(format!("no keychain: {error}")),
            _ => Lookup::Failed(Failure::Service(error.to_string())),
        },
    }
}

impl KeyStore for Keychain {
    fn lookup(&self) -> Lookup {
        // Process-wide while the guard lives: a lookup at the daemon's start
        // must not put a dialog in front of the person (D330 — the check
        // goes without UI, Unlock… with it). Process-wide is why every
        // question goes through `Keyring`'s one thread: an unlock can never
        // run while this is up, and so never fails for want of its dialog.
        let _quiet = match SecKeychain::disable_user_interaction() {
            Ok(guard) => guard,
            Err(error) => return Lookup::Failed(Failure::Service(error.to_string())),
        };
        read()
    }

    fn create(&self, key: &Key) -> Result<(), Failure> {
        let mut options = options();
        options.set_label(&self.label);
        set_generic_password_options(key.as_bytes(), options).map_err(|error| Failure::Service(error.to_string()))
    }

    /// The same read, with the dialogs allowed: unlocking the keychain, or
    /// "Always Allow" for a build signed differently from the one that
    /// stored the key.
    fn unlock(&self) -> Result<(), UnlockError> {
        match read() {
            Lookup::Found(_) | Lookup::NoItem => Ok(()),
            Lookup::Locked | Lookup::NoCollection => Err(UnlockError::StillLocked),
            Lookup::NoStore(_) => Err(UnlockError::NoKeyring),
            Lookup::Failed(Failure::NotAKey) => Ok(()),
            Lookup::Failed(Failure::Service(detail)) => Err(UnlockError::Failed(detail)),
        }
    }
}
