//! The daemon on the network (spec/mobile.md, MB4, MB5, MB6, MB11; D122,
//! D126): pairing with its limits, who gets in and who is thrown out, the
//! listeners on named interfaces, the phone's list of calls, and the size
//! that follows whoever typed last (MB3). The phone here is `molf-client`
//! over TLS with a generated identity — what the phone's core does.

mod common;

use std::{
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use common::*;
use molf_proto::*;
use molf_server::{AddressSource, LOOPBACK};
use molf_tls::{Fingerprint, Identity, PairingLink};

const CONNECT: Duration = Duration::from_secs(5);

/// An interface whose addresses a test sets.
#[derive(Clone, Default)]
struct FakeAddresses(Arc<Mutex<Vec<IpAddr>>>);

impl AddressSource for FakeAddresses {
    fn addresses(&self, interface: &str) -> Vec<IpAddr> {
        if interface == "fake0" { self.0.lock().unwrap().clone() } else { Vec::new() }
    }
}

fn daemon_json(temp: &std::path::Path, body: &str) {
    let config = temp.join("config");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("daemon.json"), body).unwrap();
}

/// `daemon.json` with the network on and the loopback interface at a port
/// of the kernel's choosing, plus `more` — a `, "key": …` tail or nothing.
fn loopback_json(more: &str) -> String {
    format!(r#"{{ "net": {{ "enabled": true, "listen": ["{LOOPBACK}:0"] }}{more} }}"#)
}

/// A daemon with the network on, listening on the loopback interface at a
/// port of the kernel's choosing.
fn start_remote() -> Daemon {
    start_remote_with(&loopback_json(""), Box::new(molf_server::SystemAddresses))
}

fn start_remote_with(json: &str, addresses: Box<dyn AddressSource>) -> Daemon {
    start_remote_timed(json, addresses, molf_server::Timing::default())
}

/// The waits these tests prove, shortened (`molf_server::Timing`): what is
/// tested is that the daemon keeps its bound, not how long the bound is.
fn quick() -> molf_server::Timing {
    molf_server::Timing {
        net_handshake: Duration::from_secs(2),
        guest_wait: Duration::from_secs(2),
        ..Default::default()
    }
}

fn start_remote_timed(json: &str, addresses: Box<dyn AddressSource>, timing: molf_server::Timing) -> Daemon {
    let temp = common::temp_dir("molf-t");
    daemon_json(temp.path(), json);
    let dirs = molf_platform::Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    let hub = molf_server::run_in_process_with(dirs.clone(), addresses, timing).expect("daemon");
    Daemon { hub, dirs, _temp: temp }
}

fn listening(daemon: &Daemon) -> SocketAddr {
    if !until(|| !daemon.hub.net_addrs().is_empty()) {
        let peer = connect(daemon);
        let status = peer.call(Call::NetStatus);
        let problems = match peer.call(Call::Subscribe) {
            CallResult::State(state) => format!("{:?}", state.problems),
            other => format!("{other:?}"),
        };
        panic!("no listener came up: {status:?}; problems: {problems}");
    }
    daemon.hub.net_addrs()[0]
}

fn daemon_fingerprint(daemon: &Daemon) -> Fingerprint {
    assert!(until(|| daemon.hub.net_fingerprint().is_some()));
    Fingerprint::parse(&daemon.hub.net_fingerprint().unwrap()).unwrap()
}

fn phone() -> Identity {
    Identity::generate("Pixel 8")
}

fn connect_phone(addr: SocketAddr, identity: &Identity, daemon: Fingerprint) -> Result<Peer, ProtocolError> {
    let config = molf_tls::client_config(identity, daemon).unwrap();
    molf_client::connect_tls(addr, config, Encoding::MessagePack, "phone-test", CONNECT).map(peer)
}

/// Opens the pairing window from a local client and returns the link.
fn open_pairing(desk: &Peer) -> PairingLink {
    match desk.call(Call::OpenPairing) {
        CallResult::PairingOpened { link, addrs, fingerprint, .. } => {
            let parsed = PairingLink::parse(&link).expect("a pairing link");
            assert_eq!(parsed.addrs.iter().map(ToString::to_string).collect::<Vec<_>>(), addrs);
            assert_eq!(parsed.fingerprint.to_string(), fingerprint);
            parsed
        }
        other => panic!("OpenPairing: {other:?}"),
    }
}

/// Like `open_pairing`, with the number the daemon gave the pairing.
fn open_pairing_numbered(desk: &Peer) -> (u64, PairingLink) {
    match desk.call(Call::OpenPairing) {
        CallResult::PairingOpened { id, link, .. } => (id, PairingLink::parse(&link).expect("a pairing link")),
        other => panic!("OpenPairing: {other:?}"),
    }
}

fn pairing_closed_numbered(desk: &Peer) -> Option<(u64, PairingClosedReason)> {
    desk.wait_for(|u| match u {
        Update::PairingClosed { id, reason } => Some((*id, *reason)),
        _ => None,
    })
}

fn pairing_closed(desk: &Peer) -> Option<PairingClosedReason> {
    pairing_closed_numbered(desk).map(|(_, reason)| reason)
}

fn pair(link: &PairingLink, identity: &Identity, name: &str) -> (Peer, CallResult) {
    let phone = connect_phone(link.addrs[0], identity, link.fingerprint).expect("a guest is admitted while pairing");
    let result = phone.call(Call::Pair { secret: link.secret.clone(), name: name.into() });
    (phone, result)
}

fn devices(desk: &Peer) -> Vec<DeviceInfo> {
    match desk.call(Call::ListDevices) {
        CallResult::Devices { devices } => devices,
        other => panic!("ListDevices: {other:?}"),
    }
}

fn subscribe(peer: &Peer) -> DaemonState {
    match peer.call(Call::Subscribe) {
        CallResult::State(state) => state,
        other => panic!("Subscribe: {other:?}"),
    }
}

/// Whether the daemon's problems come to satisfy `accept`: those of the
/// snapshot, then each set told after it.
fn problems_reach(peer: &Peer, state: &DaemonState, accept: impl Fn(&[DaemonProblem]) -> bool) -> bool {
    if accept(&state.problems) {
        return true;
    }
    while let Some(problems) = peer.wait_for(|u| match u {
        Update::StateChanged(StateChange { problems: Some(problems), .. }) => Some(problems.clone()),
        _ => None,
    }) {
        if accept(&problems) {
            return true;
        }
    }
    false
}

/// The next value of one part of the state told after the snapshot.
fn changed<T>(peer: &Peer, part: impl Fn(&StateChange) -> Option<T>) -> Option<T> {
    peer.wait_for(|u| match u {
        Update::StateChanged(change) => part(change),
        _ => None,
    })
}

// ------------------------------------------------------------------ pairing

#[test]
fn the_right_secret_pairs_and_the_device_then_logs_in_on_its_own() {
    let daemon = start_remote();
    let addr = listening(&daemon);
    let desk = connect(&daemon);
    subscribe(&desk);
    let identity = phone();
    let link = open_pairing(&desk);
    // Exactly what is bound: the loopback interface has an IPv6 address
    // too on most machines.
    assert_eq!(link.addrs, daemon.hub.net_addrs());
    assert!(link.addrs.contains(&addr));
    assert_eq!(link.name, molf_platform::system::hostname());

    let (guest, result) = pair(&link, &identity, "Pixel 8");
    assert!(matches!(result, CallResult::Ok), "{result:?}");
    assert_eq!(pairing_closed(&desk), Some(PairingClosedReason::Paired));
    let paired = desk.wait_for(|u| match u {
        Update::DevicePaired { device } => Some(device.clone()),
        _ => None,
    });
    assert_eq!(paired.as_ref().map(|d| d.name.as_str()), Some("Pixel 8"));
    assert_eq!(paired.map(|d| d.fingerprint), Some(identity.fingerprint.to_string()));
    let listed = devices(&desk);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].fingerprint, identity.fingerprint.to_string());

    // The same connection goes on as a paired one.
    assert!(matches!(guest.call(Call::ListSessions), CallResult::Sessions { .. }));
    // And the certificate alone gets in from now on.
    drop(guest);
    let back = connect_phone(addr, &identity, daemon_fingerprint(&daemon)).expect("paired certificate");
    assert!(matches!(back.call(Call::ListSessions), CallResult::Sessions { .. }));
    assert!(devices(&desk)[0].last_seen.is_some());
    // The list says which phone is on the line now, for the settings
    // window's "Connected now".
    assert!(devices(&desk)[0].connected);
    drop(back);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while devices(&desk)[0].connected {
        assert!(std::time::Instant::now() < deadline, "still connected after the phone hung up");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The phone forgot this host and the host still remembers the
/// phone: its certificate is let in as paired, and `Pair` with the code on
/// screen pairs it again — the code is the proof (D130). A wrong code closes
/// the window, and the known phone's connection goes on.
#[test]
fn a_phone_the_daemon_remembers_pairs_again_after_forgetting_it() {
    let daemon = start_remote();
    let addr = listening(&daemon);
    let desk = connect(&daemon);
    subscribe(&desk);
    let identity = phone();
    let (_, result) = pair(&open_pairing(&desk), &identity, "Pixel 8");
    assert!(matches!(result, CallResult::Ok), "{result:?}");
    assert_eq!(pairing_closed(&desk), Some(PairingClosedReason::Paired));

    let link = open_pairing(&desk);
    let back = connect_phone(addr, &identity, daemon_fingerprint(&daemon)).expect("paired certificate");
    let result = back.call(Call::Pair { secret: link.secret.clone(), name: "Pixel 8 again".into() });
    assert!(matches!(result, CallResult::Ok), "{result:?}");
    assert_eq!(pairing_closed(&desk), Some(PairingClosedReason::Paired));
    let listed = devices(&desk);
    assert_eq!(listed.len(), 1, "one record per certificate");
    assert_eq!(listed[0].name, "Pixel 8 again");
    assert!(matches!(back.call(Call::ListSessions), CallResult::Sessions { .. }));
    // The code is spent: a stranger with it is not let in.
    assert!(connect_phone(addr, &phone(), daemon_fingerprint(&daemon)).is_err());

    // A wrong code from the known phone closes the window and nothing else.
    let _link = open_pairing(&desk);
    let error = back.error(Call::Pair { secret: "00".repeat(16), name: "Pixel 8".into() });
    assert_eq!(error.reason(), Some(RefusedReason::PairingClosed));
    assert_eq!(pairing_closed(&desk), Some(PairingClosedReason::Failed));
    assert!(matches!(back.call(Call::ListSessions), CallResult::Sessions { .. }), "the known phone was thrown out");
    assert_eq!(devices(&desk).len(), 1);

    // No window open: refused like any code.
    let error = back.error(Call::Pair { secret: "00".repeat(16), name: "Pixel 8".into() });
    assert_eq!(error.reason(), Some(RefusedReason::PairingClosed));
}

#[test]
fn a_used_secret_an_expired_one_and_a_wrong_one_are_refused_and_nothing_is_written() {
    let daemon = start_remote();
    listening(&daemon);
    let desk = connect(&daemon);

    // Wrong: the window closes, the guest's connection ends.
    let link = open_pairing(&desk);
    let stranger = phone();
    let guest = connect_phone(link.addrs[0], &stranger, link.fingerprint).unwrap();
    let error = guest.error(Call::Pair { secret: "0".repeat(32), name: "Pixel".into() });
    assert_eq!(error.reason(), Some(RefusedReason::PairingClosed));
    assert!(guest.closed());
    assert_eq!(pairing_closed(&desk), Some(PairingClosedReason::Failed));
    assert!(devices(&desk).is_empty());
    // The window is closed: nobody unknown gets past the handshake now.
    assert!(connect_phone(link.addrs[0], &stranger, link.fingerprint).is_err());

    // Used: the first one pairs, the second one with the same secret does not.
    let link = open_pairing(&desk);
    let (first, result) = pair(&link, &phone(), "first");
    assert!(matches!(result, CallResult::Ok));
    assert_eq!(pairing_closed(&desk), Some(PairingClosedReason::Paired));
    assert!(connect_phone(link.addrs[0], &phone(), link.fingerprint).is_err(), "the window stayed open");
    assert_eq!(devices(&desk).len(), 1);
    drop(first);

    // Replaced: a second OpenPairing kills the first secret.
    let (first_id, first_link) = open_pairing_numbered(&desk);
    let (second_id, second_link) = open_pairing_numbered(&desk);
    // The closing names the replaced one: the opener is the same client and
    // hears it right before the new code, so it must be able to tell.
    assert_eq!(pairing_closed_numbered(&desk), Some((first_id, PairingClosedReason::Expired)));
    assert_ne!(first_id, second_id);
    assert_ne!(first_link.secret, second_link.secret);
    let guest = connect_phone(second_link.addrs[0], &phone(), second_link.fingerprint).unwrap();
    let error = guest.error(Call::Pair { secret: first_link.secret.clone(), name: "Pixel".into() });
    assert_eq!(error.reason(), Some(RefusedReason::PairingClosed));
    assert!(guest.closed());
    assert_eq!(devices(&desk).len(), 1);
}

#[test]
fn a_guest_that_does_anything_but_pair_is_thrown_out() {
    let daemon = start_remote();
    listening(&daemon);
    let desk = connect(&daemon);
    let link = open_pairing(&desk);
    let guest = connect_phone(link.addrs[0], &phone(), link.fingerprint).unwrap();
    let error = guest.error(Call::ListSessions);
    assert_eq!(error.reason(), Some(RefusedReason::PairingClosed));
    assert!(guest.closed());
    assert!(devices(&desk).is_empty());
    // The window itself is still open: the order was wrong, not the secret.
    let (_paired, result) = pair(&link, &phone(), "second try");
    assert!(matches!(result, CallResult::Ok));
}

#[test]
fn only_four_unknown_certificates_are_let_in_at_once() {
    let daemon = start_remote();
    listening(&daemon);
    let desk = connect(&daemon);
    let link = open_pairing(&desk);
    let guests: Vec<Peer> =
        (0..4).map(|_| connect_phone(link.addrs[0], &phone(), link.fingerprint).expect("a guest slot")).collect();
    let fifth = connect_phone(link.addrs[0], &phone(), link.fingerprint);
    // The handshake may pass — the count is taken after it — but the
    // connection does not stay.
    if let Ok(peer) = fifth {
        assert!(peer.closed(), "a fifth guest was kept");
    }
    drop(guests);
}

#[test]
fn a_silent_guest_is_gone_after_its_wait() {
    let timing = quick();
    let daemon = start_remote_timed(&loopback_json(""), Box::new(molf_server::SystemAddresses), timing);
    listening(&daemon);
    let desk = connect(&daemon);
    let link = open_pairing(&desk);
    let guest = connect_phone(link.addrs[0], &phone(), link.fingerprint).unwrap();
    let started = Instant::now();
    // The daemon's wait against one of the same length raced: the wait is
    // the bound below, not the daemon's own.
    let bound = timing.guest_wait + Duration::from_secs(5);
    assert!(guest.closed_within(bound));
    assert!(started.elapsed() >= timing.guest_wait * 9 / 10, "closed too early: {:?}", started.elapsed());
    assert!(started.elapsed() < bound);
}

#[test]
fn a_guest_learns_nothing_of_the_host_until_it_has_paired() {
    let daemon = start_remote();
    listening(&daemon);
    let desk = connect(&daemon);
    let link = open_pairing(&desk);
    let guest = connect_phone(link.addrs[0], &phone(), link.fingerprint).expect("a guest");
    let told = |peer: &Peer| {
        let mut count = 0;
        while let Ok(event) = peer.events.recv_timeout(Duration::from_secs(1)) {
            if matches!(event, molf_client::Event::Update(_)) {
                count += 1;
            }
        }
        count
    };
    assert_eq!(told(&guest), 0, "a certificate nobody paired was told something");
    assert!(matches!(guest.call(Call::Pair { secret: link.secret.clone(), name: "Pixel 8".into() }), CallResult::Ok));
    let rows = subscribe(&guest).extra_keys.expect("the paired phone was not given its extra keys");
    assert_eq!(rows.len(), 2);
}

/// A TLS record header that promises more than will ever come.
const TLS_RECORD_START: [u8; 5] = [0x16, 0x03, 0x01, 0x02, 0x00];

/// Whether the daemon closed this socket within `wait`.
fn closed_within(socket: &mut std::net::TcpStream, wait: Duration) -> bool {
    use std::io::Read;
    socket.set_read_timeout(Some(wait)).unwrap();
    let mut byte = [0u8; 1];
    // An end of stream, or a reset: either way it is gone.
    !matches!(socket.read(&mut byte), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut)
}

#[test]
fn a_handshake_that_trickles_is_cut_at_its_wait_in_all() {
    use std::io::Write;
    let timing = quick();
    let daemon = start_remote_timed(&loopback_json(""), Box::new(molf_server::SystemAddresses), timing);
    let addr = listening(&daemon);
    let mut socket = std::net::TcpStream::connect(addr).unwrap();
    let started = Instant::now();
    socket.write_all(&TLS_RECORD_START).unwrap();
    // A byte every fifth of the wait: each read is quick, the handshake
    // never ends.
    let wait = timing.net_handshake;
    let mut writer = socket.try_clone().unwrap();
    std::thread::spawn(move || {
        while writer.write_all(&[0]).is_ok() {
            std::thread::sleep(wait / 5);
        }
    });
    assert!(closed_within(&mut socket, wait + Duration::from_secs(5)), "still open long after its wait");
    assert!(started.elapsed() >= wait * 9 / 10, "closed too early: {:?}", started.elapsed());
    assert!(started.elapsed() < wait + Duration::from_secs(3), "closed late: {:?}", started.elapsed());
}

#[test]
fn handshakes_beyond_the_limit_are_closed_at_once() {
    let daemon = start_remote();
    let addr = listening(&daemon);
    let silent: Vec<std::net::TcpStream> =
        (0..molf_server::HANDSHAKES).map(|_| std::net::TcpStream::connect(addr).unwrap()).collect();
    let mut one_more = std::net::TcpStream::connect(addr).unwrap();
    assert!(closed_within(&mut one_more, Duration::from_secs(3)), "a handshake beyond the limit was kept");
    drop(silent);
    // The slots come back with their connections.
    let desk = connect(&daemon);
    let link = open_pairing(&desk);
    assert!(until(|| connect_phone(link.addrs[0], &phone(), link.fingerprint).is_ok()));
}

// ------------------------------------------------------------------ logging in

#[test]
fn strangers_and_revoked_phones_fail_the_handshake_and_a_revoke_ends_a_live_connection() {
    let daemon = start_remote();
    let addr = listening(&daemon);
    let desk = connect(&daemon);
    let fingerprint = daemon_fingerprint(&daemon);

    // Refused by the daemon, and told apart from a line that broke (D250).
    let stranger = connect_phone(addr, &phone(), fingerprint).err().expect("a stranger got in with no window open");
    assert!(matches!(stranger, ProtocolError::NotLetIn(_)), "{stranger}");

    let identity = phone();
    let (live, result) = pair(&open_pairing(&desk), &identity, "Pixel");
    assert!(matches!(result, CallResult::Ok));
    assert!(matches!(live.call(Call::ListSessions), CallResult::Sessions { .. }));

    desk.ok(Call::RevokeDevice { fingerprint: identity.fingerprint.to_string() });
    assert!(live.closed(), "the revoked phone's connection stayed");
    assert!(devices(&desk).is_empty());
    let revoked = connect_phone(addr, &identity, fingerprint).err().expect("a revoked certificate got in");
    assert!(matches!(revoked, ProtocolError::NotLetIn(_)), "{revoked}");
    let error = desk.error(Call::RevokeDevice { fingerprint: identity.fingerprint.to_string() });
    assert_eq!(error.reason(), Some(RefusedReason::NoSuchDevice));
}

#[test]
fn a_daemon_that_is_not_the_pinned_one_is_dropped_by_the_phone() {
    let daemon = start_remote();
    let addr = listening(&daemon);
    let desk = connect(&daemon);
    let identity = phone();
    let (_live, result) = pair(&open_pairing(&desk), &identity, "Pixel");
    assert!(matches!(result, CallResult::Ok));
    let other = Identity::generate("impostor").fingerprint;
    let error = connect_phone(addr, &identity, other).err().expect("the phone accepted another daemon");
    assert!(matches!(error, ProtocolError::Handshake(_)), "{error}");
}

#[test]
fn the_daemon_hands_out_no_resumption_tickets() {
    let daemon = start_remote();
    let addr = listening(&daemon);
    let desk = connect(&daemon);
    let identity = phone();
    let (_live, result) = pair(&open_pairing(&desk), &identity, "Pixel");
    assert!(matches!(result, CallResult::Ok));
    // A client that would take tickets, to see whether any come.
    let fingerprint = daemon_fingerprint(&daemon);
    let mut config = (*molf_tls::client_config(&identity, fingerprint).unwrap()).clone();
    config.resumption = rustls::client::Resumption::in_memory_sessions(4);
    let config = Arc::new(config);
    let socket = std::net::TcpStream::connect(addr).unwrap();
    let name = rustls::pki_types::ServerName::try_from("molf").unwrap();
    let mut stream =
        molf_tls::ClientStream::new(rustls::ClientConnection::new(config, socket_name(name)).unwrap(), socket);
    stream.complete_handshake().unwrap();
    // Read what the server sends right after the handshake for a moment:
    // with tickets on, NewSessionTicket records arrive here.
    stream.socket().set_read_timeout(Some(Duration::from_millis(500))).unwrap();
    let mut buffer = [0u8; 16];
    let _ = std::io::Read::read(&mut stream, &mut buffer);
    assert!(stream.connection().tls13_tickets_received() == 0, "a ticket arrived");
}

fn socket_name(name: rustls::pki_types::ServerName<'static>) -> rustls::pki_types::ServerName<'static> {
    name
}

// ------------------------------------------------------------------ listeners

#[test]
fn a_named_interface_is_listened_on_as_its_addresses_come_and_go() {
    let addresses = FakeAddresses::default();
    let daemon =
        start_remote_with(r#"{ "net": { "enabled": true, "listen": ["fake0:0"] } }"#, Box::new(addresses.clone()));
    let desk = connect(&daemon);
    subscribe(&desk);
    std::thread::sleep(Duration::from_millis(300));
    assert!(daemon.hub.net_addrs().is_empty(), "listened with no address");
    let error = desk.error(Call::OpenPairing);
    assert_eq!(error.reason(), Some(RefusedReason::NoAddress));

    addresses.0.lock().unwrap().push("127.0.0.1".parse().unwrap());
    daemon.hub.poke_net();
    assert!(until(|| !daemon.hub.net_addrs().is_empty()), "the address that appeared was not listened on");
    let addr = daemon.hub.net_addrs()[0];
    assert_eq!(addr.ip(), "127.0.0.1".parse::<IpAddr>().unwrap());
    assert_eq!(open_pairing(&desk).addrs, vec![addr]);

    addresses.0.lock().unwrap().clear();
    daemon.hub.poke_net();
    assert!(until(|| daemon.hub.net_addrs().is_empty()), "the vanished address stayed bound");
    assert!(std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_err());
}

#[test]
fn a_wildcard_is_a_problem_and_not_a_port() {
    let daemon = start_remote_with(
        &format!(r#"{{ "net": {{ "enabled": true, "listen": ["0.0.0.0:0", "{LOOPBACK}:0"] }} }}"#),
        Box::new(molf_server::SystemAddresses),
    );
    let desk = connect(&daemon);
    let state = subscribe(&desk);
    let found = problems_reach(&desk, &state, |problems| {
        problems.iter().any(|p| matches!(p, DaemonProblem::NetListen { listen, .. } if listen == "0.0.0.0:0"))
    });
    assert!(found, "no problem about the wildcard");
    // The good entry is served all the same.
    let addr = listening(&daemon);
    assert!(addr.ip().is_loopback());
}

#[test]
fn an_unreadable_key_is_a_problem_and_never_a_new_key() {
    let temp = common::temp_dir("molf-t");
    let remote_dir = temp.path().join("state").join("net");
    std::fs::create_dir_all(&remote_dir).unwrap();
    std::fs::write(remote_dir.join("key.pem"), "garbage").unwrap();
    std::fs::write(remote_dir.join("cert.pem"), "garbage").unwrap();
    daemon_json(temp.path(), &loopback_json(""));
    let dirs = molf_platform::Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    let hub = molf_server::run_in_process_with(dirs.clone(), Box::new(FakeAddresses::default()), Default::default())
        .expect("daemon");
    let daemon = Daemon { hub, dirs, _temp: temp };
    let desk = connect(&daemon);
    let state = subscribe(&desk);
    let found = problems_reach(&desk, &state, |problems| {
        problems.iter().any(|p| matches!(p, DaemonProblem::NetIdentity { .. }))
    });
    assert!(found, "no problem about the key");
    std::thread::sleep(Duration::from_millis(300));
    assert!(daemon.hub.net_addrs().is_empty(), "listened without an identity");
    assert_eq!(std::fs::read_to_string(remote_dir.join("key.pem")).unwrap(), "garbage", "the key was replaced");
}

#[test]
fn switching_the_network_off_closes_the_port_and_every_phone() {
    let daemon = start_remote();
    let addr = listening(&daemon);
    let desk = connect(&daemon);
    let identity = phone();
    let (live, result) = pair(&open_pairing(&desk), &identity, "Pixel");
    assert!(matches!(result, CallResult::Ok));

    daemon_json(
        daemon.dirs.config.parent().unwrap(),
        &format!(r#"{{ "net": {{ "enabled": false, "listen": ["{LOOPBACK}:0"] }} }}"#),
    );
    assert!(live.closed(), "the phone's connection survived enabled: false");
    assert!(until(|| daemon.hub.net_addrs().is_empty()));
    assert!(until(|| std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_err()));
    let error = desk.error(Call::OpenPairing);
    assert_eq!(error.reason(), Some(RefusedReason::NetDisabled));
    // And the device is still known: on again, it logs in.
    daemon_json(daemon.dirs.config.parent().unwrap(), &loopback_json(""));
    let addr = listening(&daemon);
    assert!(connect_phone(addr, &identity, daemon_fingerprint(&daemon)).is_ok());
}

#[test]
fn with_the_network_on_the_daemon_outlives_its_last_window() {
    let daemon = start_remote_with(
        &format!(r#"{{ "idle_exit_seconds": 1, "net": {{ "enabled": true, "listen": ["{LOOPBACK}:0"] }} }}"#),
        Box::new(molf_server::SystemAddresses),
    );
    let addr = listening(&daemon);
    {
        let desk = connect(&daemon);
        assert!(matches!(desk.call(Call::ListSessions), CallResult::Sessions { .. }));
    }
    std::thread::sleep(Duration::from_secs(3));
    assert!(!daemon.hub.has_left(), "the daemon left although the network is on (MB11)");
    let desk = connect(&daemon);
    let (_phone, result) = pair(&open_pairing(&desk), &phone(), "Pixel");
    assert!(matches!(result, CallResult::Ok));
    let _ = addr;
}

// ------------------------------------------------------------------ what a phone may do

#[test]
fn the_phone_gets_the_extra_keys_with_its_state_and_on_every_reread_and_the_window_never() {
    let daemon = start_remote();
    listening(&daemon);
    let desk = connect(&daemon);
    let identity = phone();
    let (live, result) = pair(&open_pairing(&desk), &identity, "Pixel");
    assert!(matches!(result, CallResult::Ok));
    // Voice is off until daemon.json says (V8), and every subscriber is
    // told with the list, then on every change.
    let phone_state = subscribe(&live);
    let desk_state = subscribe(&desk);
    let rows = phone_state.extra_keys.expect("the extra keys with the phone's state");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0][0].key, "ESC");
    assert_eq!(rows[0][2], ExtraKey { key: "-".into(), popup: Some("|".into()) });
    assert_eq!(desk_state.extra_keys, None, "the window got the extra keys");
    assert!(!phone_state.voice && !desk_state.voice, "voice on before daemon.json said so");

    daemon_json(
        daemon.dirs.config.parent().unwrap(),
        &loopback_json(
            r#", "voice": { "enabled": true }, "mobile": { "extra_keys": [["F1", { "key": "a", "popup": "b" }]] }"#,
        ),
    );
    // One change, both parts in it.
    let change = changed(&live, |c| c.extra_keys.is_some().then(|| c.clone())).expect("a change after the reread");
    assert_eq!(
        change.extra_keys.unwrap(),
        vec![vec![ExtraKey { key: "F1".into(), popup: None }, ExtraKey { key: "a".into(), popup: Some("b".into()) }]]
    );
    assert_eq!(change.voice, Some(true), "voice on, to the phone");
    let change = changed(&desk, |c| c.voice.map(|_| c.clone())).expect("voice on, to the window");
    assert_eq!((change.voice, change.extra_keys), (Some(true), None), "the window got the extra keys");
}

#[test]
fn a_phone_may_not_stop_the_daemon_or_take_the_seat() {
    let daemon = start_remote();
    listening(&daemon);
    let desk = connect(&daemon);
    let (live, result) = pair(&open_pairing(&desk), &phone(), "Pixel");
    assert!(matches!(result, CallResult::Ok));
    for call in [
        Call::Shutdown,
        Call::RegisterGui,
        Call::OpenPairing,
        Call::ListDevices,
        Call::RevokeDevice { fingerprint: "0".repeat(64) },
        Call::Pair { secret: "0".repeat(32), name: "again".into() },
        // A new account's folder and login terminal are the desk's (D372).
        Call::AddAccount { provider: Provider::Codex, name: "phone".into(), title: None, cols: 80, rows: 24 },
        // OpenRouter's key is used from the desk, as it is connected there
        // (D459).
        Call::SpawnOpenRouter {
            cwd: WirePath::new(std::path::Path::new("~")),
            model: "deepseek/deepseek-v3.2".into(),
            small_model: "deepseek/deepseek-v3.2".into(),
            flags: Vec::new(),
            cols: 80,
            rows: 24,
            name: None,
        },
        // A conversation deleted for good is the desk's, as their list is
        // (D444).
        Call::DeleteConversation {
            conversation: WhichConversation::Listed { agent: "claude".into(), id: "c1".into(), config_dir: None },
        },
        Call::RestoreConversation { trashed: "1-c1".into() },
    ] {
        let error = live.error(call.clone());
        assert!(
            matches!(error.reason(), Some(RefusedReason::LocalOnly | RefusedReason::PairingClosed)),
            "{call:?}: {error:?}"
        );
    }
    assert!(!daemon.hub.has_left());
    // And what it may do, it does: its theme is no other screen's (T11).
    live.ok(Call::SetTheme(Theme { fg: 0, bg: 0, ansi: [0; 16] }));
    let session = live.spawn(daemon.dirs.state.parent().unwrap());
    assert!(daemon.hub.has_session(session.id));
    let CallResult::Uploaded { path } = live.call(Call::Upload(molf_proto::Upload {
        session: session.id,
        upload: 1,
        name: "pic.png".into(),
        size: 4,
        offset: 0,
        bytes: b"test".to_vec(),
    })) else {
        panic!("a paired phone may upload")
    };
    let CallResult::Enqueued { id } = live.call(Call::Enqueue {
        session: session.id,
        incarnation: session.incarnation,
        text: "next".into(),
        attachments: vec![molf_proto::Attachment { at: 0, path }],
    }) else {
        panic!("a paired phone may enqueue")
    };
    live.ok(Call::Dequeue { session: session.id, id });
    // The service may be disabled, but the connection gate must admit it.
    if let CallResult::Error(error) = live.call(Call::PrepareTranscribe) {
        assert_ne!(error.reason(), Some(RefusedReason::LocalOnly));
    }
    live.ok(Call::Submit {
        session: session.id,
        incarnation: session.incarnation,
        text: String::new(),
        attachments: Vec::new(),
    });
    live.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

/// `start_remote` in a home with two Claude Code accounts and no token
/// (`common::claude::home`): the usage is never asked of the service.
fn start_remote_at_home() -> (Daemon, std::path::PathBuf) {
    let temp = common::temp_dir("molf-t");
    daemon_json(temp.path(), &loopback_json(""));
    let home = common::claude::home(temp.path());
    let mut dirs =
        molf_platform::Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    dirs.home = Some(home.clone());
    let addresses = Box::new(molf_server::SystemAddresses);
    let hub = molf_server::run_in_process_with(dirs.clone(), addresses, Default::default()).expect("daemon");
    (Daemon { hub, dirs, _temp: temp }, home)
}

/// The owner away from the desk (D340): the paired phone holds the host's
/// accounts like a window, and its choice moves the host — the window
/// hears it too.
#[test]
fn a_paired_phone_sees_the_hosts_accounts_and_chooses_one() {
    let (daemon, home) = start_remote_at_home();
    listening(&daemon);
    let desk = connect(&daemon);
    let (live, result) = pair(&open_pairing(&desk), &phone(), "iPhone");
    assert!(matches!(result, CallResult::Ok));
    subscribe(&desk);
    // The accounts thread's first look may come after the first snapshot.
    let mut held = None;
    assert!(
        until(|| {
            held = subscribe(&live).accounts;
            held.as_ref().is_some_and(|a| a.list.len() == 2)
        }),
        "the phone's snapshot has no accounts: {held:?}"
    );
    let held = held.unwrap();
    assert_eq!(held.active.0, home.join(".claude"));
    assert_eq!(held.list[1].email.as_deref(), Some("second@example.com"));

    let secondary = home.join(".claude-secondary");
    live.ok(Call::SetAccount { dir: WirePath::new(&secondary), provider: Provider::Claude });
    let active = |c: &StateChange| c.accounts.as_ref().map(|a| a.active.0.clone()).filter(|dir| *dir == secondary);
    assert_eq!(changed(&live, active), Some(secondary.clone()), "the phone was not told its own choice");
    assert_eq!(changed(&desk, active), Some(secondary.clone()), "the window was not told the phone's choice");
    let shim_reads =
        std::fs::read_to_string(molf_agents::account_file(&daemon.dirs.runtime, molf_agents::Agent::Claude)).unwrap();
    assert_eq!(shim_reads, format!("{}\n", secondary.display()));
    live.ok(Call::SetProjectAccount {
        provider: Provider::Claude,
        folder: home.clone().into(),
        account: Some(secondary.clone().into()),
    });
    let mapped = |c: &StateChange| c.accounts.as_ref().map(|a| a.folders.projects.clone()).filter(|p| !p.is_empty());
    let expected = vec![molf_proto::ProjectAccount { folder: home.into(), account: secondary.into() }];
    assert_eq!(changed(&live, mapped), Some(expected.clone()));
    assert_eq!(changed(&desk, mapped), Some(expected));
    live.ok(Call::RefreshUsage);
}

#[test]
fn transcribe_from_the_phone_reaches_the_daemons_service() {
    if std::env::var_os(molf_voice::API_KEY_VARIABLE).is_some() {
        eprintln!("skipped: GEMINI_API_KEY is set");
        return;
    }
    let daemon = start_remote();
    listening(&daemon);
    let desk = connect(&daemon);
    let (live, result) = pair(&open_pairing(&desk), &phone(), "Pixel");
    assert!(matches!(result, CallResult::Ok));
    // Off until daemon.json says (V8): told, not served.
    let error = live.error(Call::Transcribe { audio: molf_voice::wav::wrap(&[0; 3200]) });
    assert_eq!(error.voice_failure(), Some(&VoiceFailure::Disabled));
    subscribe(&live);
    daemon_json(
        daemon.dirs.config.parent().unwrap(),
        r#"{ "net": { "enabled": true, "listen": ["lo:0"] }, "voice": { "enabled": true } }"#,
    );
    assert_eq!(changed(&live, |c| c.voice), Some(true));
    let error = live.error(Call::Transcribe { audio: molf_voice::wav::wrap(&[0; 3200]) });
    assert_eq!(error.voice_failure(), Some(&VoiceFailure::NoApiKey), "the call did not reach the service");
    let error = live.error(Call::Transcribe { audio: vec![0; molf_voice::MAX_AUDIO_BYTES + 1] });
    assert_eq!(error.voice_failure(), Some(&VoiceFailure::TooLong));
}

#[test]
fn the_size_follows_whoever_typed_last() {
    let daemon = start_remote();
    listening(&daemon);
    let desk = connect(&daemon);
    desk.ok(Call::RegisterGui);
    let (live, result) = pair(&open_pairing(&desk), &phone(), "Pixel");
    assert!(matches!(result, CallResult::Ok));
    let session = desk.spawn(daemon.dirs.state.parent().unwrap());
    let mut window = desk.attach(session.id);
    // A prompt: `$` or `%` of a Unix shell, PowerShell's `PS …>`.
    #[cfg(unix)]
    assert!(desk.wait_for_text(session.id, &mut window, "$") || desk.wait_for_text(session.id, &mut window, "%"));
    #[cfg(windows)]
    assert!(desk.wait_for_text(session.id, &mut window, ">"));
    let phone_screen = live.call(Call::Attach {
        session: session.id,
        cols: 40,
        rows: 12,
        interval_ms: Some(250),
        observer: false,
        overscan: 0,
    });
    assert!(matches!(phone_screen, CallResult::Screen { .. }));
    let size = |daemon: &Daemon| {
        let info = daemon.hub.sessions().into_iter().find(|s| s.id == session.id).unwrap();
        (info.cols, info.rows)
    };
    // Attaching resizes as before (DM8): the phone's size holds now.
    assert!(until(|| size(&daemon) == (40, 12)));
    // The window types: the pty is the window's size again.
    desk.type_line(&session, "echo back");
    assert!(until(|| size(&daemon) == (80, 24)), "the window's key did not take the size back");
    // The phone types: the pty shrinks to the phone.
    live.type_line(&session, "echo phone");
    assert!(until(|| size(&daemon) == (40, 12)), "the phone's key did not take the size");
    // The other showing gets the new geometry as a whole screen.
    let full = desk.wait_for(|u| match u {
        Update::Screen { delta } if delta.session == session.id && delta.full && delta.cols == Some(40) => Some(()),
        _ => None,
    });
    assert!(full.is_some(), "the window was not sent the pty's new size");
}

#[test]
fn a_tilde_is_the_daemons_home_which_a_phone_cannot_know() {
    let daemon = start_remote();
    listening(&daemon);
    let desk = connect(&daemon);
    let (live, result) = pair(&open_pairing(&desk), &phone(), "Pixel");
    assert!(matches!(result, CallResult::Ok));
    let spawned = live.call(Call::Spawn(Spawn {
        cwd: WirePath::new(std::path::Path::new("~")),
        program: None,
        args: Vec::new(),
        cols: 40,
        rows: 12,
        name: None,
    }));
    let CallResult::Spawned { session } = spawned else { panic!("{spawned:?}") };
    let home = molf_platform::system::home().unwrap();
    assert_eq!(session.cwd.as_path(), home.as_path());
    // It is told the home instead, to show folders from `~`.
    assert_eq!(live.client.hello.machine.home.as_ref().map(|h| h.as_path()), Some(home.as_path()));
    live.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

/// D400, MB5: a paired phone sees what the host is connected to and may
/// publish through it — it can already type into every shell there — but
/// a token is connected and forgotten at the desk only.
#[test]
fn a_phone_publishes_through_the_hosts_integrations_and_connects_none() {
    let service = common::paste::start();
    let daemon = start_remote();
    listening(&daemon);
    let desk = connect(&daemon);
    let (live, result) = pair(&open_pairing(&desk), &phone(), "Pixel");
    assert!(matches!(result, CallResult::Ok));

    let connect = |peer: &Peer| {
        peer.call(Call::ConnectIntegration {
            id: PASTEDEV.into(),
            token: Secret::new(common::paste::TOKEN),
            base_url: Some(service.base.clone()),
        })
    };
    let CallResult::Error(error) = connect(&live) else { panic!("a phone connected an integration") };
    assert_eq!(error.reason(), Some(RefusedReason::LocalOnly));
    let error = live.error(Call::DisconnectIntegration { id: PASTEDEV.into() });
    assert_eq!(error.reason(), Some(RefusedReason::LocalOnly));
    assert!(service.heard().is_empty(), "nothing the phone sent reached the service");

    assert!(matches!(connect(&desk), CallResult::Integrations { .. }));
    let state = subscribe(&live);
    assert!(state.integrations.is_some_and(|list| list[0].connected));
    assert!(matches!(live.call(Call::ListIntegrations), CallResult::Integrations { .. }));
    let publish =
        Call::PublishPaste { source: PasteSource::Text { content: "from the phone".into() }, name: None, kind: None };
    assert!(matches!(live.call(publish), CallResult::Published { .. }));
}
