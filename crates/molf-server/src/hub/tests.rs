//! The snapshot against a change of `daemon.json` (D259): what a subscriber
//! holds last is what the file says, whichever comes first.

use std::{
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

use molf_proto::{CallResult, DaemonState, ServerMessage, Update};
use molf_settings::DaemonSettings;

use super::Hub;
use crate::{launch::Launcher, net::Peer, registry::Outbox, tray::Tray};

/// Long enough for a thread to reach a lock somebody holds. Too short makes
/// the tests below pass when they should not, never fail when they should
/// pass.
const REACH: Duration = Duration::from_millis(200);

fn hub(temp: &tempfile::TempDir) -> Arc<Hub> {
    let dirs = molf_platform::Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    let file = crate::settings::open(&dirs);
    Hub::new(super::Parts {
        dirs: dirs.clone(),
        config: file.config(),
        // Nothing here starts a session.
        launcher: Launcher::install(&dirs, "molf-hold-not-started".into(), Box::new(crate::desktop::NoDesktop)),
        tray: Tray::new(None),
        leaving: mpsc::channel().0,
        addresses: Box::new(crate::SystemAddresses),
        settings: file.file(),
        timing: Default::default(),
        words: crate::Words::for_tests(),
        keys: None,
    })
}

/// A client of `hub`, and what is queued for it.
fn client(hub: &Hub, peer: Option<Peer>) -> (u64, mpsc::Receiver<ServerMessage>) {
    let (sender, receiver) = mpsc::channel();
    let (waker, reader) = molf_platform::wake::pair().unwrap();
    std::mem::forget(reader);
    (hub.add_client(Outbox::new(sender, Arc::new(waker)), peer).unwrap(), receiver)
}

/// The answer and every change after it, folded the way a client does.
fn held(messages: &mpsc::Receiver<ServerMessage>) -> DaemonState {
    let mut state = None;
    for message in messages.try_iter() {
        match message {
            ServerMessage::Reply(reply) => {
                let CallResult::State(answer) = reply.result else { panic!("not a state: {:?}", reply.result) };
                state = Some(answer);
            }
            ServerMessage::Update(Update::StateChanged(change)) => {
                let state = state.as_mut().expect("a change before the snapshot");
                if let Some(voice) = change.voice {
                    state.voice = voice;
                }
                if let Some(rows) = change.extra_keys {
                    state.extra_keys = Some(rows);
                }
            }
            _ => {}
        }
    }
    state.expect("no snapshot")
}

/// `subscribe` waits for the registry while `set_config` holds it and
/// changes the file's values: what it answers must be the new ones, since
/// the change was told before this client counted as a subscriber.
fn subscribe_during_a_change(hub: &Arc<Hub>, client: u64, change: impl FnOnce(&mut DaemonSettings)) {
    let registry = hub.registry.lock().unwrap();
    let subscriber = {
        let hub = hub.clone();
        thread::spawn(move || hub.subscribe(client, 1))
    };
    thread::sleep(REACH);
    // What `set_config` does under the lock: the value is new, and the
    // change goes to the subscribers there are — not yet this one.
    change(&mut hub.config.write().unwrap());
    drop(registry);
    subscriber.join().unwrap();
}

#[test]
fn a_window_that_subscribes_while_voice_is_switched_on_holds_it_on() {
    let temp = tempfile::tempdir().unwrap();
    let hub = hub(&temp);
    let (window, messages) = client(&hub, None);
    subscribe_during_a_change(&hub, window, |config| config.voice.enabled = true);
    assert!(held(&messages).voice, "the snapshot read voice before the lock and missed the change");
}

#[test]
fn a_phone_that_subscribes_while_its_rows_change_holds_the_new_rows() {
    let temp = tempfile::tempdir().unwrap();
    let hub = hub(&temp);
    let fingerprint = molf_tls::Fingerprint::parse(&"ab".repeat(32)).unwrap();
    let (phone, messages) = client(&hub, Some(Peer::Device(fingerprint)));
    let rows: molf_settings::daemon::Mobile =
        serde_json::from_value(serde_json::json!({ "extra_keys": [["F1"]] })).unwrap();
    subscribe_during_a_change(&hub, phone, move |config| config.mobile = rows);
    let held = held(&messages).extra_keys.expect("a paired phone gets its rows");
    assert_eq!(held.iter().flatten().map(|key| key.key.as_str()).collect::<Vec<_>>(), ["F1"], "stale rows");
}

#[test]
fn a_change_reaches_a_subscriber_and_the_rows_only_a_phone() {
    let temp = tempfile::tempdir().unwrap();
    let hub = hub(&temp);
    let fingerprint = molf_tls::Fingerprint::parse(&"cd".repeat(32)).unwrap();
    let (window, to_window) = client(&hub, None);
    let (phone, to_phone) = client(&hub, Some(Peer::Device(fingerprint)));
    hub.subscribe(window, 1);
    hub.subscribe(phone, 1);
    assert_eq!(held(&to_window).extra_keys, None, "a window got the phone's rows");
    let mut config = hub.config();
    config.voice.enabled = true;
    config.mobile = serde_json::from_value(serde_json::json!({ "extra_keys": [["F2"]] })).unwrap();
    hub.set_config(config);
    let changes = |messages: &mpsc::Receiver<ServerMessage>| {
        messages
            .try_iter()
            .filter_map(|m| match m {
                ServerMessage::Update(Update::StateChanged(change)) => Some(change),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let window = changes(&to_window);
    assert_eq!(window.len(), 1);
    assert_eq!((window[0].voice, window[0].extra_keys.is_some()), (Some(true), false));
    let phone = changes(&to_phone);
    assert_eq!(phone.len(), 1);
    assert_eq!((phone[0].voice, phone[0].extra_keys.is_some()), (Some(true), true));
}
