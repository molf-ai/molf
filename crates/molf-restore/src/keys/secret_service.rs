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
//! the daemon's start. A missing default collection is reported as locked,
//! and Unlock… is what creates it, on the person's word (an assumption:
//! gnome-keyring behaves so; spec/sessions.md says where it is recorded).

use std::sync::Arc;
use std::time::Duration;

use futures_lite::StreamExt;
use oo7::dbus::api::{Collection, DBusSecret, Service, Session};
use oo7::dbus::{Error, ServiceError};
use oo7::zbus;

use super::{Key, KeyStore, Lookup};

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

    fn create(&self, key: &Key) -> Result<(), String> {
        async_io::block_on(async {
            let open = Open::new(&self.bus).await.map_err(|lookup| format!("{lookup:?}"))?;
            let collection = open
                .service
                .read_alias(DEFAULT)
                .await
                .map_err(describe)?
                .ok_or("the keyring has no default collection")?;
            let secret = match &open.aes {
                Some(aes) => DBusSecret::new_encrypted(open.session.clone(), key.as_bytes(), aes).map_err(describe)?,
                None => DBusSecret::new(open.session.clone(), key.as_bytes()),
            };
            collection.create_item(&self.label, &ATTRIBUTES, &secret, false, None).await.map(drop).map_err(describe)
        })
    }

    fn unlock(&self) -> Result<(), String> {
        async_io::block_on(async {
            let open = Open::new(&self.bus).await.map_err(|lookup| format!("{lookup:?}"))?;
            // Here, and only here, a missing default collection is created:
            // the person asked, and the keyring's prompt is the answer.
            let collection = match open.service.read_alias(DEFAULT).await.map_err(describe)? {
                Some(collection) => collection,
                None => open.service.create_collection(&self.keyring, Some(DEFAULT), None).await.map_err(describe)?,
            };
            if collection.is_locked().await.map_err(describe)? {
                open.service.unlock(&[collection.inner().path()], None).await.map_err(describe)?;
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
            Ok(None) => return Lookup::Locked,
            Err(error) => return failed(error),
        };
        match collection.is_locked().await {
            Ok(true) => return Lookup::Locked,
            Ok(false) => {}
            Err(error) => return failed(error),
        }
        self.find(&collection).await
    }

    async fn find(&self, collection: &Collection) -> Lookup {
        let items = match collection.search_items(&ATTRIBUTES).await {
            Ok(items) => items,
            Err(error) => return failed(error),
        };
        // More than one is possible — two creates racing, a copy restored by
        // the person. The first is taken; none is deleted.
        let Some(item) = items.first() else {
            return Lookup::NoItem;
        };
        let secret = match item.secret(&self.session).await.and_then(|secret| secret.decrypt(self.aes.as_ref())) {
            Ok(secret) => secret,
            Err(error) => return failed(error),
        };
        match Key::from_bytes(secret.as_bytes()) {
            Some(key) => Lookup::Found(key),
            None => Lookup::Failed(format!("the keyring's item is not a key ({} bytes)", secret.as_bytes().len())),
        }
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
            Lookup::NoStore(format!("no session bus: {}", describe(error)))
        }
        Some(wire) if no_such_service(wire) => {
            Lookup::NoStore(format!("nothing on the session bus keeps secrets: {}", describe(error)))
        }
        _ => failed(error),
    }
}

fn no_such_service(error: &zbus::Error) -> bool {
    let name = match error {
        zbus::Error::MethodError(name, _, _) => name.as_str().to_string(),
        zbus::Error::FDO(fdo) => match fdo.as_ref() {
            zbus::fdo::Error::ServiceUnknown(_) | zbus::fdo::Error::NameHasNoOwner(_) => return true,
            _ => return false,
        },
        _ => return false,
    };
    name.ends_with(".ServiceUnknown") || name.ends_with(".NameHasNoOwner")
}

fn failed(error: Error) -> Lookup {
    if matches!(error, Error::Service(ServiceError::IsLocked(_))) {
        return Lookup::Locked;
    }
    Lookup::Failed(describe(error))
}

fn describe(error: Error) -> String {
    match error {
        Error::Dismissed => "the keyring's prompt was dismissed".into(),
        error => format!("{error}"),
    }
}
