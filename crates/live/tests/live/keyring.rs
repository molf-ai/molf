//! The real Secret Service, a `gnome-keyring-daemon` of the test's own on a
//! bus of its own (DM12b): what the stand-in `MemoryKeys` only pretends.
//! A key is made only on a plain "no such item" — once, however many ask
//! at once — and a locked keyring, one with no default collection, or an
//! item that is not a key gets none.

use std::{sync::Arc, time::Duration};

use live::keyring::{SecretService, Start};
use molf_restore::{Failure, KeyState, KeyStore, Keyring, keys};

const WAIT: Duration = Duration::from_secs(20);

fn store(service: &SecretService) -> Arc<dyn KeyStore> {
    Arc::new(keys::SecretService::new("molf test key".into(), "molf test keyring".into(), Some(service.bus.clone())))
}

fn ask(service: &SecretService) -> KeyState {
    let keyring = Keyring::start(store(service), |_| {}).unwrap();
    keyring.ask();
    keyring.wait(WAIT).expect("the keyring answers")
}

/// An open keyring with nothing of molf's: "no such item", and one key is
/// made and found from then on.
#[test]
fn an_empty_open_keyring_gets_exactly_one_key() {
    let service = SecretService::start(Start::Unlocked);
    assert!(service.items().is_empty());
    let KeyState::Ready { keys: made, created: true } = ask(&service) else { panic!("a key is made") };
    assert_eq!(service.items().len(), 1);
    let KeyState::Ready { keys: found, created: false } = ask(&service) else { panic!("and found") };
    assert_eq!(made, found);
    assert_eq!(service.items().len(), 1);
}

/// Two daemons' questions at once — two keyrings asking the same empty
/// collection — end on one key: whoever stored one too, the oldest seals
/// for both, so neither discards what the other wrote.
#[test]
fn two_at_once_seal_with_the_same_key() {
    let service = SecretService::start(Start::Unlocked);
    let (one, two) =
        (Keyring::start(store(&service), |_| {}).unwrap(), Keyring::start(store(&service), |_| {}).unwrap());
    one.ask();
    two.ask();
    let (one, two) = (one.wait(WAIT).unwrap(), two.wait(WAIT).unwrap());
    let (Some(one), Some(two)) = (one.keys(), two.keys()) else { panic!("{one:?} {two:?}") };
    assert_eq!(one.sealing(), two.sealing());
    assert!((1..=2).contains(&service.items().len()));
}

/// Locked: nothing is made, nothing is read.
#[test]
fn a_locked_keyring_gets_no_key() {
    let service = SecretService::start(Start::Unlocked);
    service.lock();
    assert_eq!(ask(&service), KeyState::Locked);
    assert!(service.items().is_empty(), "nothing made");
}

/// No default collection at all — a fresh account before anything made
/// one: its own answer, not "locked", and none is made here (Unlock…
/// makes it, on the person's word; D337).
#[test]
fn no_default_collection_is_its_own_answer_and_none_is_made() {
    let service = SecretService::start(Start::Empty);
    assert_eq!(ask(&service), KeyState::NoCollection);
    assert!(service.default_collection().is_none(), "nothing made");
}

/// An item under molf's name that is not a key: not used, not replaced.
#[test]
fn an_item_that_is_not_a_key_is_left_alone() {
    let service = SecretService::start(Start::Unlocked);
    service.put(b"short");
    assert_eq!(ask(&service), KeyState::Failed(Failure::NotAKey));
    assert_eq!(service.items().len(), 1, "no key made beside it");
}
