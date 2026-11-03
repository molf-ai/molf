//! The key in the Secret Service (gnome-keyring, KWallet, KeePassXC), with
//! `oo7`'s D-Bus API on a connection of our own.
//!
//! The connection goes to the bus the daemon was started with — the one it
//! asks the user's service manager on (D322) — named by its address, never
//! by this process's environment: by the time the keyring is asked, the
//! daemon's environment is the login shell's (D208), which names no bus, and
//! zbus would then guess `$XDG_RUNTIME_DIR/bus`. A daemon under test would
//! reach the person's own keyring that way. Hence the lower-level API: the
//! wrapper `oo7::dbus::Service` connects only through the environment.
//!
//! Lookups go to the default collection only, and never create one:
//! `oo7::dbus::Service::default_collection` would, and creating a collection
//! asks the person for a new keyring password — a prompt out of nowhere at
//! the daemon's start. A missing default collection is its own answer, and
//! Unlock… is what creates it, on the person's word (D337; the start's own
//! unlock is only for a collection that is there and locked).
//!
//! Only [`super::Keyring`] calls this, one question at a time.

use std::sync::Arc;
use std::time::Duration;

use futures_lite::StreamExt;
use oo7::dbus::api::{Collection, DBusSecret, Service, Session};
use oo7::dbus::{Error, ServiceError};
use oo7::zbus;

use super::{Failure, Key, KeyStore, Lookup, UnlockError, lookup_of};

/// Identifies our item. Not shown to anyone; the label is.
const ATTRIBUTES: [(&str, &str); 2] = [("application", "molf"), ("purpose", "session-output")];

const DEFAULT: &str = "default";

/// The service's well-known name, watched for coming and going.
const SECRETS: &str = "org.freedesktop.secrets";

/// zbus's own default; a prompt is waited for by its signal, not by this.
const METHOD_TIMEOUT: Duration = Duration::from_secs(30);

pub struct SecretService {
    label: String,
    keyring: String,
    bus: Option<String>,
}

impl SecretService {
    /// `label` names our item and `keyring` the default collection Unlock…
    /// creates when there is none, both in the keyring's own windows. `bus`
    /// is the session bus's address; `None` when the daemon knows of none.
    pub fn new(label: String, keyring: String, bus: Option<String>) -> Self {
        Self { label, keyring, bus }
    }
}

impl KeyStore for SecretService {
    fn lookup(&self) -> Lookup {
        async_io::block_on(async {
            let open = match Open::new(&self.bus).await {
                Ok(open) => open,
                Err(lookup) => return lookup,
            };
            open.lookup().await
        })
    }

    fn create(&self, key: &Key) -> Result<(), Failure> {
        async_io::block_on(async {
            let open = Open::new(&self.bus).await.map_err(|lookup| match lookup {
                Lookup::Failed(failure) => failure,
                other => Failure::Service(format!("{other:?}")),
            })?;
            let collection = open
                .service
                .read_alias(DEFAULT)
                .await
                .map_err(service)?
                .ok_or_else(|| Failure::Service("no default collection".into()))?;
            let secret = match &open.aes {
                Some(aes) => DBusSecret::new_encrypted(open.session.clone(), key.as_bytes(), aes).map_err(service)?,
                None => DBusSecret::new(open.session.clone(), key.as_bytes()),
            };
            // `replace: false`: an item already there under our name is a
            // key someone may need; the lookup after the create picks the
            // oldest of them, the same one every time.
            collection.create_item(&self.label, &ATTRIBUTES, &secret, false, None).await.map(drop).map_err(service)
        })
    }

    fn unlock(&self) -> Result<(), UnlockError> {
        async_io::block_on(async {
            let open = Open::new(&self.bus).await.map_err(|lookup| match lookup {
                Lookup::NoStore(_) => UnlockError::NoKeyring,
                other => UnlockError::Failed(format!("{other:?}")),
            })?;
            // Here, and only here, a missing default collection is created:
            // the person asked, and the keyring's prompt is the answer.
            let collection = match open.service.read_alias(DEFAULT).await.map_err(unlock_error)? {
                Some(collection) => collection,
                None => {
                    open.service.create_collection(&self.keyring, Some(DEFAULT), None).await.map_err(unlock_error)?
                }
            };
            if collection.is_locked().await.map_err(unlock_error)? {
                open.service.unlock(&[collection.inner().path()], None).await.map_err(unlock_error)?;
            }
            if collection.is_locked().await.map_err(unlock_error)? {
                return Err(UnlockError::StillLocked);
            }
            Ok(())
        })
    }

    /// `CollectionChanged` of the service — gnome-keyring sends it when a
    /// collection is locked or unlocked, and when an item in it changes —
    /// and the service's name changing hands: a keyring that starts after
    /// the daemon did, or one that is replaced.
    fn watch(&self, changed: Box<dyn Fn() + Send + Sync>) -> bool {
        let Some(bus) = self.bus.clone() else { return false };
        let watching = std::thread::Builder::new().name("keyring-watch".into()).spawn(move || {
            async_io::block_on(async move {
                if let Err(error) = watch(&bus, changed.as_ref()).await {
                    tracing::debug!("restore: the keyring's changes are not watched: {error}");
                }
            });
        });
        watching.is_ok()
    }
}

/// Until the bus goes. A change of owner starts the collections' stream
/// again: the new service is another object with signals of its own.
async fn watch(bus: &str, changed: &(dyn Fn() + Send + Sync)) -> zbus::Result<()> {
    let connection = connect(bus).await?;
    let dbus = zbus::fdo::DBusProxy::new(&connection).await?;
    let mut owners = dbus.receive_name_owner_changed_with_args(&[(0, SECRETS)]).await?;
    loop {
        let service = Service::new(&connection).await.ok();
        let collections = match &service {
            Some(service) => service.receive_collection_changed().await.ok(),
            None => None,
        };
        let owner_changed = async { Event::Owner(owners.next().await.is_some()) };
        let event = match collections {
            Some(stream) => {
                let mut stream = std::pin::pin!(stream);
                futures_lite::future::or(owner_changed, async {
                    match stream.next().await {
                        Some(_) => Event::Collection,
                        // The service's stream ends with it; its owner
                        // changing says what comes next.
                        None => std::future::pending().await,
                    }
                })
                .await
            }
            None => owner_changed.await,
        };
        match event {
            Event::Owner(false) => return Ok(()),
            Event::Owner(true) | Event::Collection => changed(),
        }
    }
}

enum Event {
    /// `false` when the bus itself is gone.
    Owner(bool),
    Collection,
}

async fn connect(bus: &str) -> zbus::Result<zbus::Connection> {
    zbus::connection::Builder::address(bus)?.method_timeout(METHOD_TIMEOUT).build().await
}

/// The service and a session with it: encrypted when the service offers it,
/// plain otherwise, as `oo7` itself does.
struct Open {
    service: Service,
    session: Arc<Session>,
    aes: Option<Arc<oo7::Key>>,
}

impl Open {
    async fn new(bus: &Option<String>) -> Result<Self, Lookup> {
        let Some(bus) = bus else {
            return Err(Lookup::NoStore("no session bus is known".into()));
        };
        let connection = match connect(bus).await {
            Ok(connection) => connection,
            Err(error) => return Err(unreachable_store(Error::ZBus(error))),
        };
        let service = Service::new(&connection).await.map_err(unreachable_store)?;
        let private = oo7::Key::generate_private_key().map_err(|error| failed(Error::Crypto(error)))?;
        let public = oo7::Key::generate_public_key(&private).map_err(|error| failed(Error::Crypto(error)))?;
        let (aes, session) = match service.open_session(Some(public)).await {
            Ok((Some(theirs), session)) => {
                let aes =
                    oo7::Key::generate_aes_key(&private, &theirs).map_err(|error| failed(Error::Crypto(error)))?;
                (Some(Arc::new(aes)), session)
            }
            Ok((None, session)) => (None, session),
            Err(error) if is_unsupported(&error) => {
                let (_, session) = service.open_session(None).await.map_err(unreachable_store)?;
                (None, session)
            }
            Err(error) => return Err(unreachable_store(error)),
        };
        Ok(Self { service, session: Arc::new(session), aes })
    }

    async fn lookup(&self) -> Lookup {
        let collection = match self.service.read_alias(DEFAULT).await {
            Ok(Some(collection)) => collection,
            Ok(None) => return Lookup::NoCollection,
            Err(error) => return failed(error),
        };
        match collection.is_locked().await {
            Ok(true) => return Lookup::Locked,
            Ok(false) => {}
            Err(error) => return failed(error),
        }
        self.find(&collection).await
    }

    /// Every item under our name, oldest first (by the time the keyring
    /// says it was made, then by its path), read as keys.
    async fn find(&self, collection: &Collection) -> Lookup {
        let items = match collection.search_items(&ATTRIBUTES).await {
            Ok(items) => items,
            Err(error) => return failed(error),
        };
        let mut dated = Vec::with_capacity(items.len());
        for item in items {
            let created = match item.created().await {
                Ok(created) => created,
                Err(error) => return failed(error),
            };
            dated.push((created, item.inner().path().to_string(), item));
        }
        dated.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        let mut secrets = Vec::with_capacity(dated.len());
        for (_, _, item) in dated {
            match item.secret(&self.session).await.and_then(|secret| secret.decrypt(self.aes.as_ref())) {
                Ok(secret) => secrets.push(secret),
                Err(error) => return failed(error),
            }
        }
        lookup_of(secrets.iter().map(|secret| secret.as_bytes()))
    }
}

/// The service knows no encrypted session: a method error on `OpenSession`.
fn is_unsupported(error: &Error) -> bool {
    matches!(
        error,
        Error::ZBus(zbus::Error::MethodError(..)) | Error::Service(ServiceError::ZBus(zbus::Error::MethodError(..)))
    ) && !no_such_service_in(error)
}

fn no_such_service_in(error: &Error) -> bool {
    match error {
        Error::ZBus(wire) | Error::Service(ServiceError::ZBus(wire)) => no_such_service(wire),
        _ => false,
    }
}

/// Connecting failed: no bus at all, or nothing on it that keeps secrets,
/// is "no keyring"; anything else is a keyring that failed.
fn unreachable_store(error: Error) -> Lookup {
    let wire = match &error {
        Error::ZBus(wire) | Error::Service(ServiceError::ZBus(wire)) => Some(wire),
        _ => None,
    };
    match wire {
        Some(zbus::Error::Address(_) | zbus::Error::InputOutput(_) | zbus::Error::Handshake(_)) => {
            Lookup::NoStore(format!("no session bus: {error}"))
        }
        Some(wire) if no_such_service(wire) => {
            Lookup::NoStore(format!("nothing on the session bus keeps secrets: {error}"))
        }
        _ => failed(error),
    }
}

fn no_such_service(error: &zbus::Error) -> bool {
    let name = match error {
        zbus::Error::MethodError(name, _, _) => name.as_str().to_string(),
        zbus::Error::FDO(fdo) => {
            return matches!(fdo.as_ref(), zbus::fdo::Error::ServiceUnknown(_) | zbus::fdo::Error::NameHasNoOwner(_));
        }
        _ => return false,
    };
    name.ends_with(".ServiceUnknown") || name.ends_with(".NameHasNoOwner")
}

/// A lookup that failed: "locked" when the service said so, otherwise its
/// own words.
fn failed(error: Error) -> Lookup {
    if matches!(error, Error::Service(ServiceError::IsLocked(_))) {
        return Lookup::Locked;
    }
    Lookup::Failed(service(error))
}

fn service(error: Error) -> Failure {
    Failure::Service(error.to_string())
}

/// An unlock that did not happen: the person closing the prompt is their
/// answer, not an error.
fn unlock_error(error: Error) -> UnlockError {
    match error {
        Error::Dismissed => UnlockError::Dismissed,
        error => UnlockError::Failed(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn method_error(name: &str) -> zbus::Error {
        let name = zbus::names::OwnedErrorName::try_from(name.to_string()).unwrap();
        zbus::Error::MethodError(
            name,
            None,
            zbus::message::Message::method_call("/", "Ping").unwrap().build(&()).unwrap(),
        )
    }

    /// No bus, or nobody on it keeping secrets, is "no keyring" — on a
    /// desktop "attention", on a server only a fact; anything else the
    /// keyring says is its failure, never a reason to make a key.
    #[test]
    fn what_connecting_says_is_no_keyring_or_a_failure() {
        let no_bus = Error::ZBus(zbus::Error::Address("no address".into()));
        assert!(matches!(unreachable_store(no_bus), Lookup::NoStore(_)));
        let nobody = Error::ZBus(method_error("org.freedesktop.DBus.Error.ServiceUnknown"));
        assert!(matches!(unreachable_store(nobody), Lookup::NoStore(_)));
        let owner = Error::ZBus(zbus::Error::FDO(Box::new(zbus::fdo::Error::NameHasNoOwner("gone".into()))));
        assert!(matches!(unreachable_store(owner), Lookup::NoStore(_)));
        let refused = Error::ZBus(method_error("org.freedesktop.DBus.Error.AccessDenied"));
        assert!(matches!(unreachable_store(refused), Lookup::Failed(Failure::Service(_))));
    }

    /// The service's own "locked" is locked; a dismissed prompt is the
    /// person's no, not an error to show.
    #[test]
    fn locked_and_dismissed_are_told_apart_from_failures() {
        assert!(matches!(failed(Error::Service(ServiceError::IsLocked("locked".into()))), Lookup::Locked));
        assert!(matches!(failed(Error::Dismissed), Lookup::Failed(Failure::Service(_))));
        assert_eq!(unlock_error(Error::Dismissed), UnlockError::Dismissed);
        assert!(matches!(unlock_error(Error::ZBus(method_error("x.y.Failed"))), UnlockError::Failed(_)));
    }

    /// A service without encrypted sessions answers `OpenSession` with a
    /// method error, and the plain session is asked for instead; a service
    /// that is not there at all is not mistaken for one.
    #[test]
    fn an_unsupported_algorithm_is_told_from_a_missing_service() {
        assert!(is_unsupported(&Error::ZBus(method_error("org.freedesktop.DBus.Error.NotSupported"))));
        assert!(!is_unsupported(&Error::ZBus(method_error("org.freedesktop.DBus.Error.ServiceUnknown"))));
        assert!(!is_unsupported(&Error::Dismissed));
    }
}
