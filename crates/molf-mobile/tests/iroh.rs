//! A phone reaches a daemon that listens on no address at all (D176): the
//! pairing link carries only the iroh node, and pairing, the live list and
//! input go through the tunnel. Needs the internet (n0's discovery and
//! relay): `cargo test -p molf-mobile --test iroh -- --ignored`.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use molf_mobile::{Core, HostState, Listener, MemoryStorage};
use molf_platform::Dirs;
use molf_proto::*;

const WAIT: Duration = Duration::from_secs(60);

fn until(mut check: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        if check() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

struct Quiet;

impl Listener for Quiet {
    fn hosts_changed(&self) {}
    fn sessions_changed(&self, _host: String) {}
    fn screen_changed(&self, _host: String, _session: u64) {}
    fn settings_changed(&self, _host: String) {}
    fn notice(&self, _host: String, _code: String) {}
    fn attention(&self, _host: String, _session: u64, _name: String, _state: molf_mobile::AgentDot) {}
    fn attention_gone(&self, _host: String, _session: u64) {}
    fn dictation_done(&self, _host: String, _session: u64, _text: String, _delivered: bool, _notice: String) {}
    fn chat_changed(&self, _host: String, _session: u64) {}
}

#[test]
#[ignore = "needs the internet"]
fn a_phone_pairs_and_connects_by_the_node_alone() {
    let temp = tempfile::Builder::new().prefix("molf-i").tempdir_in("/tmp").unwrap();
    let dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    std::fs::create_dir_all(&dirs.config).unwrap();
    std::fs::write(dirs.daemon_file(), r#"{ "remote": { "enabled": true, "listen": [] } }"#).unwrap();
    molf_daemon::use_holder(env!("CARGO_BIN_EXE_molf-mobile-hold"));
    let daemon = molf_daemon::run_in_process(dirs.clone()).expect("daemon");
    let (framed, hello) = molf_client::connect(&dirs.socket(), Encoding::MessagePack, "desk").unwrap();
    let desk = molf_client::Client::start(framed, hello, Box::new(|_| {})).unwrap();
    let mut link = String::new();
    assert!(until(|| match desk.call_blocking(Call::OpenPairing, WAIT) {
        CallResult::PairingOpened { link: opened, .. } => {
            link = opened;
            true
        }
        _ => false,
    }));
    assert!(link.contains("node=") && !link.contains("addr="), "{link}");

    let core = Core::new(Arc::new(MemoryStorage::default()), Arc::new(Quiet), "Phone".into());
    core.start();
    let host = core.pair(link).expect("paired over iroh");
    assert!(until(|| core.hosts()[0].state == HostState::Connected), "{:?}", core.hosts());
    let session = core.spawn(host.clone(), 40, 10).expect("spawned over iroh");
    assert!(until(|| core.sessions(host.clone()).iter().any(|s| s.id == session)));
    core.attach(host.clone(), session, 40, 10);
    assert!(until(|| core.screen(host.clone(), session).is_some()), "no screen");
    let picture: Vec<u8> = (0..1_500_000u32).map(|i| (i.wrapping_mul(2654435761) >> 11) as u8).collect();
    assert!(core.attach_image(host.clone(), session, picture.clone(), "jpg".into()), "the picture did not go over iroh");
    let kept = std::fs::read_dir(dirs.uploads_dir()).unwrap().next().unwrap().unwrap().path();
    assert_eq!(std::fs::read(&kept).unwrap(), picture);
    drop(daemon);
}
