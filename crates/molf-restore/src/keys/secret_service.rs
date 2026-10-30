//! The key in the Secret Service (gnome-keyring, KWallet, KeePassXC), over
//! the session bus with `oo7`.
//!
//! Lookups go to the default collection only, and never create one:
//! `oo7::dbus::Service::default_collection` would, and creating a collection
//! asks the person for a new keyring password — a prompt out of nowhere at
//! the daemon's start. A missing default collection is reported as locked,
//! and Unlock… is what creates it, on the person's word.

use futures_lite::StreamExt;
use oo7::dbus::{Collection, Error, Service, ServiceError};
use oo7::zbus;

use super::{Key, KeyStore, Lookup};

/// Identifies our item. Not shown to anyone; the label is.
const ATTRIBUTES: [(&str, &str); 2] = [("application", "molf"), ("purpose", "session-output")];

const DEFAULT: &str = "default";

pub struct SecretService {
    label: String,
}

impl SecretService {
    pub fn new(label: String) -> Self {
        Self { label }
    }
}

impl KeyStore for SecretService {
    fn lookup(&self) -> Lookup {
        async_io::block_on(lookup())
    }

    fn create(&self, key: &Key) -> Result<(), String> {
        async_io::block_on(async {
            let service = Service::new().await.map_err(describe)?;
            let collection =
                default(&service).await.map_err(describe)?.ok_or("the keyring has no default collection")?;
            collection
                .create_item(&self.label, &ATTRIBUTES, key.as_bytes(), false, None)
                .await
                .map(drop)
                .map_err(describe)
        })
    }

    fn unlock(&self) -> Result<(), String> {
        async_io::block_on(async {
            let service = Service::new().await.map_err(describe)?;
            // Here, and only here, a missing default collection is created:
            // the person asked, and the keyring's prompt is the answer.
            let collection = service.default_collection().await.map_err(describe)?;
            if collection.is_locked().await.map_err(describe)? {
                collection.unlock(None).await.map_err(describe)?;
            }
            Ok(())
        })
    }

    /// `CollectionChanged` of the service: gnome-keyring sends it when a
    /// collection is locked or unlocked, and when an item in it changes.
    fn watch(&self, changed: Box<dyn Fn() + Send + Sync>) -> bool {
        let Ok(service) = async_io::block_on(Service::new()) else {
            return false;
        };
        let watching = std::thread::Builder::new().name("keyring-watch".into()).spawn(move || {
            async_io::block_on(async move {
                let stream = match service.receive_collection_changed().await {
                    Ok(stream) => stream,
                    Err(error) => {
                        tracing::debug!("restore: the keyring's changes cannot be watched: {}", describe(error));
                        return;
                    }
                };
                let mut stream = std::pin::pin!(stream);
                while stream.next().await.is_some() {
                    changed();
                }
            });
        });
        watching.is_ok()
    }
}

async fn default(service: &Service) -> Result<Option<Collection>, Error> {
    service.with_alias(DEFAULT).await
}

async fn lookup() -> Lookup {
    let service = match Service::new().await {
        Ok(service) => service,
        Err(error) => return unreachable_store(error),
    };
    let collection = match default(&service).await {
        Ok(Some(collection)) => collection,
        Ok(None) => return Lookup::Locked,
        Err(error) => return failed(error),
    };
    match collection.is_locked().await {
        Ok(true) => return Lookup::Locked,
        Ok(false) => {}
        Err(error) => return failed(error),
    }
    let items = match collection.search_items(&ATTRIBUTES).await {
        Ok(items) => items,
        Err(error) => return failed(error),
    };
    // More than one is possible — two creates racing, a copy restored by
    // the person. The first is taken; none is deleted.
    let Some(item) = items.first() else {
        return Lookup::NoItem;
    };
    match item.secret().await {
        Ok(secret) => match Key::from_bytes(secret.as_bytes()) {
            Some(key) => Lookup::Found(key),
            None => Lookup::Failed(format!("the keyring's item is not a key ({} bytes)", secret.as_bytes().len())),
        },
        Err(error) => failed(error),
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
