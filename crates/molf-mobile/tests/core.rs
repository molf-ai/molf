//! The phone's core against a daemon in this process, over TCP+TLS (layer
//! 1 of plan/mobile.md): pairing by link, the live list, rescanning,
//! forgetting, and coming back after the daemon restarts.

use std::{
    net::TcpListener,
    path::Path,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, channel},
    },
    time::{Duration, Instant},
};

use molf_client::{Client, Event};
use molf_mobile::{Core, HostState, Listener, MemoryStorage};
use molf_platform::Dirs;
use molf_proto::*;

const WAIT: Duration = Duration::from_secs(15);

struct Daemon {
    hub: molf_daemon::InProcess,
    dirs: Dirs,
    _temp: tempfile::TempDir,
}

fn daemon_json(config: &Path, port: u16) {
    std::fs::create_dir_all(config).unwrap();
    std::fs::write(
        config.join("daemon.json"),
        format!(r#"{{ "remote": {{ "enabled": true, "listen": ["127.0.0.1:{port}"] }} }}"#),
    )
    .unwrap();
}

/// A port nobody holds right now, so a restarted daemon can take the same
/// one and the phone finds it at the address it kept.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn start(port: u16) -> Daemon {
    let temp = tempfile::Builder::new().prefix("molf-m").tempdir_in("/tmp").expect("temp dir");
    start_in(temp, port)
}

fn start_in(temp: tempfile::TempDir, port: u16) -> Daemon {
    let dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    daemon_json(&dirs.config, port);
    let hub = molf_daemon::run_in_process(dirs.clone()).expect("daemon");
    assert!(until(|| !hub.remote_addrs().is_empty()), "no listener");
    Daemon { hub, dirs, _temp: temp }
}

fn until(mut check: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        if check() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

/// The window's kind of client, to open pairing and to spawn.
fn desk(daemon: &Daemon) -> (Arc<Client>, Receiver<Event>) {
    let (framed, hello) = molf_client::connect(&daemon.dirs.socket(), Encoding::MessagePack, "desk").unwrap();
    let (tx, rx) = channel();
    let client = Client::start(framed, hello, Box::new(move |e| {
        let _ = tx.send(e);
    }))
    .unwrap();
    (client, rx)
}

fn link_of(desk: &Client) -> String {
    match desk.call_blocking(Call::OpenPairing, WAIT) {
        CallResult::PairingOpened { link, .. } => link,
        other => panic!("OpenPairing: {other:?}"),
    }
}

fn devices(desk: &Client) -> usize {
    match desk.call_blocking(Call::ListDevices, WAIT) {
        CallResult::Devices { devices } => devices.len(),
        other => panic!("ListDevices: {other:?}"),
    }
}

#[derive(Default)]
struct Noted {
    hosts: Mutex<u32>,
    sessions: Mutex<Vec<String>>,
}

impl Listener for Noted {
    fn hosts_changed(&self) {
        *self.hosts.lock().unwrap() += 1;
    }
    fn sessions_changed(&self, host: String) {
        self.sessions.lock().unwrap().push(host);
    }
}

fn phone(storage: Arc<MemoryStorage>) -> (Arc<Core>, Arc<Noted>) {
    let noted = Arc::new(Noted::default());
    let core = Core::new(storage, noted.clone(), "Pixel 8".into());
    core.start();
    (core, noted)
}

fn names(core: &Core, host: &str) -> Vec<String> {
    core.sessions(host.to_string()).into_iter().map(|s| s.name).collect()
}

#[test]
fn a_link_pairs_and_the_list_follows_the_daemon_live() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let storage = Arc::new(MemoryStorage::default());
    let (core, noted) = phone(storage.clone());
    assert!(core.hosts().is_empty());
    assert!(core.fingerprint().is_none(), "an identity before the first pairing");

    let host = core.pair(link_of(&desk)).expect("paired");
    assert_eq!(devices(&desk), 1);
    assert!(core.fingerprint().is_some());
    let hosts = core.hosts();
    assert_eq!(hosts.len(), 1);
    assert_eq!(hosts[0].id, host);
    assert_eq!(hosts[0].name, molf_platform::host::name());
    assert!(until(|| core.hosts()[0].state == HostState::Connected), "not connected: {:?}", core.hosts());
    assert!(storage.bytes().is_some(), "nothing was saved");

    // A session started from the window shows up, renamed follows, gone goes.
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = match desk.call_blocking(
        Call::Spawn(Spawn {
            cwd: WirePath::new(&folder),
            program: None,
            args: Vec::new(),
            cols: 80,
            rows: 24,
            name: Some("from the desk".into()),
            colors: None,
            palette: None,
        }),
        WAIT,
    ) {
        CallResult::Spawned { session } => session,
        other => panic!("spawn: {other:?}"),
    };
    assert!(until(|| names(&core, &host) == vec!["from the desk".to_string()]), "{:?}", names(&core, &host));
    assert_eq!(core.hosts()[0].sessions, 1);
    assert!(matches!(desk.call_blocking(Call::Rename { session: session.id, name: Some("renamed".into()) }, WAIT), CallResult::Ok));
    assert!(until(|| names(&core, &host) == vec!["renamed".to_string()]));
    assert!(matches!(
        desk.call_blocking(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false }, WAIT),
        CallResult::Ok
    ));
    assert!(until(|| names(&core, &host).is_empty()));
    assert!(noted.sessions.lock().unwrap().iter().all(|h| *h == host));
    assert!(*noted.hosts.lock().unwrap() > 0);
}

#[test]
fn a_second_link_of_the_same_daemon_refreshes_addresses_without_pairing_again() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert_eq!(devices(&desk), 1);
    let again = link_of(&desk);
    // Another address in the link: what the phone keeps is the link's.
    let port = daemon.hub.remote_addrs()[0].port();
    let doctored = again.replace(&format!("addr=127.0.0.1:{port}"), &format!("addr=127.0.0.2:{port}&addr=127.0.0.1:{port}"));
    assert_ne!(doctored, again);
    assert_eq!(core.pair(doctored).expect("known host"), host);
    assert_eq!(devices(&desk), 1, "the device was paired twice");
    assert_eq!(core.hosts()[0].addrs.len(), 2, "{:?}", core.hosts());
    assert!(until(|| core.hosts()[0].state == HostState::Connected));
    // The second code was not used: it still works for another phone.
    let (other, _) = phone(Arc::new(MemoryStorage::default()));
    assert!(other.pair(again).is_ok(), "the unused code was spent");
    assert_eq!(devices(&desk), 2);
}

#[test]
fn a_used_or_wrong_link_is_refused_and_nothing_is_kept() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    assert_eq!(core.pair("https://example.com".into()), Err(molf_mobile::CoreError::NotAPairingLink));
    let link = link_of(&desk);
    let wrong = link.replace("secret=", "secret=0000");
    let wrong = format!("{}{}", &wrong[..wrong.find("secret=").unwrap() + 7], "0".repeat(32)) + &wrong[wrong.find("&name=").unwrap()..];
    assert_eq!(core.pair(wrong), Err(molf_mobile::CoreError::PairingRefused));
    assert!(core.hosts().is_empty());
    assert_eq!(devices(&desk), 0);
    // That attempt closed the window; a fresh code pairs.
    assert!(core.pair(link_of(&desk)).is_ok());
    // Nobody at the address: unreachable, and nothing kept.
    let (other, _) = phone(Arc::new(MemoryStorage::default()));
    let dead = link_of(&desk).replace(&format!("127.0.0.1:{}", daemon.hub.remote_addrs()[0].port()), "127.0.0.1:1");
    assert_eq!(other.pair(dead), Err(molf_mobile::CoreError::Unreachable));
    assert!(other.hosts().is_empty());
}

#[test]
fn forgetting_ends_the_connection_and_the_daemon_still_knows_the_device() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].state == HostState::Connected));
    core.forget(host.clone());
    assert!(core.hosts().is_empty());
    assert!(core.sessions(host).is_empty());
    assert_eq!(devices(&desk), 1, "Forget is the phone's alone");
}

#[test]
fn the_stored_state_brings_identity_and_hosts_back() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let storage = Arc::new(MemoryStorage::default());
    let (core, _) = phone(storage.clone());
    let host = core.pair(link_of(&desk)).expect("paired");
    let fingerprint = core.fingerprint().unwrap();
    core.stop();
    drop(core);

    let (again, _) = phone(MemoryStorage::with(storage.bytes().unwrap()));
    assert_eq!(again.fingerprint(), Some(fingerprint), "a new identity: a second device");
    assert_eq!(again.hosts().len(), 1);
    assert_eq!(again.hosts()[0].id, host);
    // And it logs in with the certificate alone: no pairing, one device.
    assert!(until(|| again.hosts()[0].state == HostState::Connected), "{:?}", again.hosts());
    assert_eq!(devices(&desk), 1);
}

#[test]
fn the_list_comes_back_by_itself_after_the_daemon_restarts() {
    let port = free_port();
    let daemon = start(port);
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].state == HostState::Connected));

    // Stopped on purpose: the phone sees it go and keeps trying.
    desk.send(Call::Shutdown);
    assert!(until(|| daemon.hub.has_left()));
    assert!(until(|| core.hosts()[0].state != HostState::Connected));
    let temp = daemon._temp;
    drop(daemon.hub);
    std::thread::sleep(Duration::from_millis(500));

    // The same directories: the same key, the same devices, the same port.
    let daemon = start_in(temp, port);
    let (desk, _) = self::desk(&daemon);
    assert!(until(|| core.hosts()[0].state == HostState::Connected), "{:?}", core.hosts());
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let spawned = desk.call_blocking(
        Call::Spawn(Spawn {
            cwd: WirePath::new(&folder),
            program: None,
            args: Vec::new(),
            cols: 80,
            rows: 24,
            name: Some("after".into()),
            colors: None,
            palette: None,
        }),
        WAIT,
    );
    assert!(matches!(spawned, CallResult::Spawned { .. }));
    assert!(until(|| names(&core, &host) == vec!["after".to_string()]), "{:?}", names(&core, &host));
}
