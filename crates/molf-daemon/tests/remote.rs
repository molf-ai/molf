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
use molf_daemon::{AddressSource, LOOPBACK};
use molf_proto::*;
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
    format!(r#"{{ "remote": {{ "enabled": true, "iroh": false, "listen": ["{LOOPBACK}:0"] }}{more} }}"#)
}

/// A daemon with the network on, listening on the loopback interface at a
/// port of the kernel's choosing.
fn start_remote() -> Daemon {
    start_remote_with(&loopback_json(""), Box::new(molf_daemon::SystemAddresses))
}

fn start_remote_with(json: &str, addresses: Box<dyn AddressSource>) -> Daemon {
    let temp = tempfile::Builder::new().prefix("molf-t").tempdir_in("/tmp").expect("temp dir");
    daemon_json(temp.path(), json);
    let dirs = molf_platform::Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    molf_daemon::use_holder(env!("CARGO_BIN_EXE_molf-daemon-hold"));
    let hub = molf_daemon::run_in_process_with(dirs.clone(), addresses).expect("daemon");
    Daemon { hub, dirs, _temp: temp }
}

fn listening(daemon: &Daemon) -> SocketAddr {
    assert!(until(|| !daemon.hub.remote_addrs().is_empty()), "no listener came up");
    daemon.hub.remote_addrs()[0]
}

fn daemon_fingerprint(daemon: &Daemon) -> Fingerprint {
    assert!(until(|| daemon.hub.remote_fingerprint().is_some()));
    Fingerprint::parse(&daemon.hub.remote_fingerprint().unwrap()).unwrap()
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

fn subscribe(peer: &Peer) {
    assert!(matches!(peer.call(Call::SubscribeSessions), CallResult::Sessions { .. }));
}

fn problems(peer: &Peer) -> Vec<DaemonProblem> {
    peer.wait_for(|u| match u {
        Update::Problems { problems } => Some(problems.clone()),
        _ => None,
    })
    .expect("a Problems update")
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
    assert_eq!(link.addrs, daemon.hub.remote_addrs());
    assert!(link.addrs.contains(&addr));
    assert_eq!(link.name, molf_platform::host::name());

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

/// The phone forgot this computer and the computer still remembers the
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
fn a_silent_guest_is_gone_after_ten_seconds() {
    let daemon = start_remote();
    listening(&daemon);
    let desk = connect(&daemon);
    let link = open_pairing(&desk);
    let guest = connect_phone(link.addrs[0], &phone(), link.fingerprint).unwrap();
    let started = Instant::now();
    assert!(guest.closed());
    assert!(started.elapsed() >= Duration::from_secs(9), "closed too early: {:?}", started.elapsed());
    assert!(started.elapsed() < Duration::from_secs(15));
}

#[test]
fn a_guest_learns_nothing_of_the_host_until_it_has_paired() {
    let daemon = start_remote();
    listening(&daemon);
    let desk = connect(&daemon);
    let link = open_pairing(&desk);
    let guest = connect_phone(link.addrs[0], &phone(), link.fingerprint).expect("a guest");
    let settings = |peer: &Peer| {
        let mut count = 0;
        while let Ok(event) = peer.events.recv_timeout(Duration::from_secs(1)) {
            if let molf_client::Event::Update(update) = event
                && matches!(*update, Update::MobileSettings { .. })
            {
                count += 1;
            }
        }
        count
    };
    assert_eq!(settings(&guest), 0, "the extra keys went to a certificate nobody paired");
    assert!(matches!(guest.call(Call::Pair { secret: link.secret.clone(), name: "Pixel 8".into() }), CallResult::Ok));
    assert_eq!(settings(&guest), 1, "the paired phone was not told its extra keys");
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
fn a_handshake_that_trickles_is_cut_at_ten_seconds_in_all() {
    use std::io::Write;
    let daemon = start_remote();
    let addr = listening(&daemon);
    let mut socket = std::net::TcpStream::connect(addr).unwrap();
    let started = Instant::now();
    socket.write_all(&TLS_RECORD_START).unwrap();
    // A byte every two seconds: each read is quick, the handshake never ends.
    let mut writer = socket.try_clone().unwrap();
    std::thread::spawn(move || {
        while writer.write_all(&[0]).is_ok() {
            std::thread::sleep(Duration::from_secs(2));
        }
    });
    assert!(closed_within(&mut socket, Duration::from_secs(15)), "still open after 15 s");
    assert!(started.elapsed() >= Duration::from_secs(9), "closed too early: {:?}", started.elapsed());
    assert!(started.elapsed() < Duration::from_secs(13), "closed late: {:?}", started.elapsed());
}

#[test]
fn handshakes_beyond_the_limit_are_closed_at_once() {
    let daemon = start_remote();
    let addr = listening(&daemon);
    let silent: Vec<std::net::TcpStream> =
        (0..molf_daemon::HANDSHAKES).map(|_| std::net::TcpStream::connect(addr).unwrap()).collect();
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

    assert!(connect_phone(addr, &phone(), fingerprint).is_err(), "a stranger got in with no window open");

    let identity = phone();
    let (live, result) = pair(&open_pairing(&desk), &identity, "Pixel");
    assert!(matches!(result, CallResult::Ok));
    assert!(matches!(live.call(Call::ListSessions), CallResult::Sessions { .. }));

    desk.ok(Call::RevokeDevice { fingerprint: identity.fingerprint.to_string() });
    assert!(live.closed(), "the revoked phone's connection stayed");
    assert!(devices(&desk).is_empty());
    assert!(connect_phone(addr, &identity, fingerprint).is_err(), "a revoked certificate got in");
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
    let daemon = start_remote_with(
        r#"{ "remote": { "enabled": true, "iroh": false, "listen": ["fake0:0"] } }"#,
        Box::new(addresses.clone()),
    );
    let desk = connect(&daemon);
    subscribe(&desk);
    let _ = problems(&desk);
    std::thread::sleep(Duration::from_millis(300));
    assert!(daemon.hub.remote_addrs().is_empty(), "listened with no address");
    let error = desk.error(Call::OpenPairing);
    assert_eq!(error.reason(), Some(RefusedReason::NoAddress));

    addresses.0.lock().unwrap().push("127.0.0.1".parse().unwrap());
    daemon.hub.poke_remote();
    assert!(until(|| !daemon.hub.remote_addrs().is_empty()), "the address that appeared was not listened on");
    let addr = daemon.hub.remote_addrs()[0];
    assert_eq!(addr.ip(), "127.0.0.1".parse::<IpAddr>().unwrap());
    assert_eq!(open_pairing(&desk).addrs, vec![addr]);

    addresses.0.lock().unwrap().clear();
    daemon.hub.poke_remote();
    assert!(until(|| daemon.hub.remote_addrs().is_empty()), "the vanished address stayed bound");
    assert!(std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_err());
}

#[test]
fn a_wildcard_is_a_problem_and_not_a_port() {
    let daemon = start_remote_with(
        &format!(r#"{{ "remote": {{ "enabled": true, "iroh": false, "listen": ["0.0.0.0:0", "{LOOPBACK}:0"] }} }}"#),
        Box::new(molf_daemon::SystemAddresses),
    );
    let desk = connect(&daemon);
    subscribe(&desk);
    let found = until(|| {
        let problems = problems(&desk);
        problems.iter().any(|p| matches!(p, DaemonProblem::RemoteListen { listen, .. } if listen == "0.0.0.0:0"))
    });
    assert!(found, "no problem about the wildcard");
    // The good entry is served all the same.
    let addr = listening(&daemon);
    assert!(addr.ip().is_loopback());
}

#[test]
fn an_unreadable_key_is_a_problem_and_never_a_new_key() {
    let temp = tempfile::Builder::new().prefix("molf-t").tempdir_in("/tmp").expect("temp dir");
    let remote_dir = temp.path().join("state").join("remote");
    std::fs::create_dir_all(&remote_dir).unwrap();
    std::fs::write(remote_dir.join("key.pem"), "garbage").unwrap();
    std::fs::write(remote_dir.join("cert.pem"), "garbage").unwrap();
    daemon_json(temp.path(), &loopback_json(""));
    let dirs = molf_platform::Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    molf_daemon::use_holder(env!("CARGO_BIN_EXE_molf-daemon-hold"));
    let hub = molf_daemon::run_in_process_with(dirs.clone(), Box::new(FakeAddresses::default())).expect("daemon");
    let daemon = Daemon { hub, dirs, _temp: temp };
    let desk = connect(&daemon);
    subscribe(&desk);
    let found = until(|| problems(&desk).iter().any(|p| matches!(p, DaemonProblem::RemoteIdentity { .. })));
    assert!(found, "no problem about the key");
    std::thread::sleep(Duration::from_millis(300));
    assert!(daemon.hub.remote_addrs().is_empty(), "listened without an identity");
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
        &format!(r#"{{ "remote": {{ "enabled": false, "listen": ["{LOOPBACK}:0"] }} }}"#),
    );
    assert!(live.closed(), "the phone's connection survived enabled: false");
    assert!(until(|| daemon.hub.remote_addrs().is_empty()));
    assert!(until(|| std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_err()));
    let error = desk.error(Call::OpenPairing);
    assert_eq!(error.reason(), Some(RefusedReason::RemoteDisabled));
    // And the device is still known: on again, it logs in.
    daemon_json(daemon.dirs.config.parent().unwrap(), &loopback_json(""));
    let addr = listening(&daemon);
    assert!(connect_phone(addr, &identity, daemon_fingerprint(&daemon)).is_ok());
}

#[test]
fn with_the_network_on_the_daemon_outlives_its_last_window() {
    let daemon = start_remote_with(
        &format!(
            r#"{{ "idle_exit_seconds": 1, "remote": {{ "enabled": true, "iroh": false, "listen": ["{LOOPBACK}:0"] }} }}"#
        ),
        Box::new(molf_daemon::SystemAddresses),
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
fn the_phone_gets_the_extra_keys_after_hello_and_on_every_reread_and_the_window_never() {
    let daemon = start_remote();
    listening(&daemon);
    let desk = connect(&daemon);
    let identity = phone();
    let (live, result) = pair(&open_pairing(&desk), &identity, "Pixel");
    assert!(matches!(result, CallResult::Ok));
    let rows = live.wait_for(|u| match u {
        Update::MobileSettings { extra_keys } => Some(extra_keys.clone()),
        _ => None,
    });
    let rows = rows.expect("MobileSettings after Hello");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0][0].key, "esc");
    assert_eq!(rows[0][2], ExtraKey { key: "-".into(), popup: Some("|".into()) });
    // Voice is off until daemon.json says (V8), and every subscriber is
    // told with the list, then on every change.
    let voice = |u: &Update| match u {
        Update::Voice { enabled } => Some(*enabled),
        _ => None,
    };
    subscribe(&live);
    subscribe(&desk);
    assert_eq!(live.wait_for(voice), Some(false), "Voice with the phone's list");
    assert_eq!(desk.wait_for(voice), Some(false), "Voice with the window's list");

    daemon_json(
        daemon.dirs.config.parent().unwrap(),
        &loopback_json(
            r#", "voice": { "enabled": true }, "mobile": { "extra_keys": [["F1", { "key": "a", "popup": "b" }]] }"#,
        ),
    );
    let rows = live.wait_for(|u| match u {
        Update::MobileSettings { extra_keys } if extra_keys.len() == 1 => Some(extra_keys.clone()),
        _ => None,
    });
    assert_eq!(
        rows.expect("MobileSettings after the reread"),
        vec![vec![ExtraKey { key: "F1".into(), popup: None }, ExtraKey { key: "a".into(), popup: Some("b".into()) }]]
    );
    assert_eq!(live.wait_for(voice), Some(true), "Voice on, to the phone");
    assert_eq!(desk.wait_for(voice), Some(true), "Voice on, to the window");

    subscribe(&desk);
    let _ = problems(&desk);
    assert!(
        desk.wait_for(|u| matches!(u, Update::MobileSettings { .. }).then_some(())).is_none(),
        "the window got MobileSettings"
    );
}

#[test]
fn a_phone_may_not_stop_the_daemon_take_the_seat_or_paint_the_palette() {
    let daemon = start_remote();
    listening(&daemon);
    let desk = connect(&daemon);
    let (live, result) = pair(&open_pairing(&desk), &phone(), "Pixel");
    assert!(matches!(result, CallResult::Ok));
    for call in [
        Call::Shutdown,
        Call::RegisterGui,
        Call::SetColors { session: SessionId(1), fg: 0, bg: 0, palette: None, accents: Default::default() },
        Call::OpenPairing,
        Call::ListDevices,
        Call::RevokeDevice { fingerprint: "0".repeat(64) },
        Call::Pair { secret: "0".repeat(32), name: "again".into() },
    ] {
        let error = live.error(call.clone());
        assert!(
            matches!(error.reason(), Some(RefusedReason::Remote | RefusedReason::PairingClosed)),
            "{call:?}: {error:?}"
        );
    }
    assert!(!daemon.hub.has_left());
    // And what it may do, it does.
    let session = live.spawn(daemon.dirs.state.parent().unwrap());
    assert!(daemon.hub.has_session(session.id));
    let read = Call::ReadSelection {
        session: session.id,
        incarnation: session.incarnation,
        history_revision: 0,
        start: (0, 0),
        end: (0, 0),
    };
    if let CallResult::Error(error) = live.call(read) {
        assert!(!matches!(error.reason(), Some(RefusedReason::Remote)), "copying is the phone's too: {error:?}");
    }
    live.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

#[test]
fn a_picture_from_the_phone_is_kept_beside_the_daemon_and_named_back() {
    let daemon = start_remote();
    listening(&daemon);
    let desk = connect(&daemon);
    let (live, result) = pair(&open_pairing(&desk), &phone(), "Pixel");
    assert!(matches!(result, CallResult::Ok));
    let picture: Vec<u8> = (0..3u32 << 20).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
    let CallResult::Text { text } = live.call(Call::Upload { data: picture.clone(), extension: "JPG".into() }) else {
        panic!("no path came back")
    };
    let path = std::path::PathBuf::from(text);
    assert_eq!(path.parent(), Some(daemon.dirs.uploads_dir().as_path()));
    assert_eq!(path.extension().unwrap(), "jpg");
    assert_eq!(std::fs::read(&path).unwrap(), picture);
    let error = live.error(Call::Upload { data: vec![0; 20 << 20 | 1], extension: "png".into() });
    assert_eq!(error.code, ErrorCode::TooLarge);
}

#[test]
fn transcribe_from_the_phone_reaches_the_daemons_service() {
    if std::env::var_os(molf_voice::gemini::API_KEY_VARIABLE).is_some() {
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
        r#"{ "remote": { "enabled": true, "iroh": false, "listen": ["lo:0"] }, "voice": { "enabled": true } }"#,
    );
    assert_eq!(live.wait_for(|u| matches!(u, Update::Voice { enabled: true }).then_some(())), Some(()));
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
    // A plain shell, not the login one: a prompt the needle below can find,
    // whatever the owner's interactive config draws.
    let session = desk.spawn_program(daemon.dirs.state.parent().unwrap(), Some("/bin/sh"), &[]);
    let mut window = desk.attach(session.id);
    assert!(desk.wait_for_text(session.id, &mut window, "$") || desk.wait_for_text(session.id, &mut window, "%"));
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
        colors: None,
        palette: None,
        accents: Default::default(),
    }));
    let CallResult::Spawned { session } = spawned else { panic!("{spawned:?}") };
    let home = std::fs::canonicalize(std::env::var("HOME").unwrap()).unwrap();
    assert_eq!(session.cwd.as_path(), home.as_path());
    // It is told the home instead, to show folders from `~`.
    assert_eq!(live.client.hello.home.as_ref().map(|h| h.as_path()), Some(home.as_path()));
    live.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}
