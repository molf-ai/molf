use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
};

use super::*;

fn pair_up(
    server: &Identity,
    client: &Identity,
    trust: Trust,
    pinned: Fingerprint,
) -> (io::Result<()>, io::Result<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server_config = server_config(server, trust).unwrap();
    let client_config = client_config(client, pinned).unwrap();
    let accepted = std::thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        let connection = rustls::ServerConnection::new(server_config).unwrap();
        let mut stream = ServerStream::new(connection, socket);
        stream.complete_handshake()?;
        let mut byte = [0u8; 1];
        stream.read_exact(&mut byte)?;
        stream.write_all(&byte)?;
        Ok(())
    });
    let connected = (|| {
        let socket = TcpStream::connect(addr)?;
        let name = rustls::pki_types::ServerName::try_from("molf").unwrap();
        let connection = rustls::ClientConnection::new(client_config, name).unwrap();
        let mut stream = ClientStream::new(connection, socket);
        stream.complete_handshake()?;
        stream.write_all(b"x")?;
        let mut byte = [0u8; 1];
        stream.read_exact(&mut byte)?;
        Ok(())
    })();
    (accepted.join().unwrap(), connected)
}

use std::io;

#[test]
fn pinned_fingerprints_shake_hands_and_strangers_are_refused() {
    let daemon = Identity::generate("molf");
    let phone = Identity::generate("Pixel");
    let stranger = Identity::generate("Pixel");
    let trusted = phone.fingerprint;
    let trust: Trust = Arc::new(move |fp| *fp == trusted);

    let (server, client) = pair_up(&daemon, &phone, trust.clone(), daemon.fingerprint);
    assert!(server.is_ok() && client.is_ok(), "{server:?} {client:?}");

    let (server, client) = pair_up(&daemon, &stranger, trust.clone(), daemon.fingerprint);
    assert!(server.is_err(), "a certificate nobody pinned came through");
    assert!(client.is_err());

    // A daemon that is not the one the phone pinned: the phone ends it.
    let other = Identity::generate("molf");
    let (server, client) = pair_up(&other, &phone, trust, daemon.fingerprint);
    assert!(client.is_err(), "the phone accepted a daemon it did not pin");
    assert!(server.is_err());
}

#[test]
fn the_trust_decision_sees_the_presented_fingerprint() {
    let daemon = Identity::generate("molf");
    let phone = Identity::generate("Pixel");
    let seen = Arc::new(Mutex::new(None));
    let trust: Trust = {
        let seen = seen.clone();
        Arc::new(move |fp| {
            *seen.lock().unwrap() = Some(*fp);
            true
        })
    };
    let (server, client) = pair_up(&daemon, &phone, trust, daemon.fingerprint);
    assert!(server.is_ok() && client.is_ok());
    assert_eq!(*seen.lock().unwrap(), Some(phone.fingerprint));
}

#[test]
fn an_identity_survives_pem_and_the_disk_and_keeps_its_fingerprint() {
    let identity = Identity::generate("molf");
    let again = Identity::from_pem(identity.key_pem(), identity.certificate_pem()).unwrap();
    assert_eq!(again.fingerprint, identity.fingerprint);
    let dir = std::env::temp_dir().join(format!("molf-tls-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(Identity::load(&dir).unwrap().is_none());
    identity.save(&dir).unwrap();
    let loaded = Identity::load(&dir).unwrap().expect("saved");
    assert_eq!(loaded.fingerprint, identity.fingerprint);
    std::fs::write(dir.join("key.pem"), "not a key").unwrap();
    assert!(matches!(Identity::load(&dir), Err(IdentityError::Malformed(_))));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fingerprints_print_as_64_hex_digits_and_parse_back() {
    let identity = Identity::generate("molf");
    let text = identity.fingerprint.to_string();
    assert_eq!(text.len(), 64);
    assert!(text.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
    assert_eq!(Fingerprint::parse(&text), Some(identity.fingerprint));
    assert_eq!(Fingerprint::parse(&text.to_uppercase()), Some(identity.fingerprint));
    assert_eq!(Fingerprint::parse(&text[..63]), None);
    assert_eq!(identity.fingerprint.short(), &text[..8]);
}

#[test]
fn the_pairing_link_round_trips_and_refuses_what_it_cannot_read() {
    let fingerprint = Identity::generate("molf").fingerprint;
    let link = PairingLink {
        addrs: vec!["192.168.1.5:7337".parse().unwrap(), "[fd7a:115c::1]:7337".parse().unwrap()],
        node: None,
        fingerprint,
        secret: pairing_secret(),
        name: "my laptop ü".into(),
    };
    let text = link.to_string();
    assert!(text.starts_with("molf://pair?addr=192.168.1.5:7337&addr=[fd7a:115c::1]:7337&fp="), "{text}");
    assert_eq!(PairingLink::parse(&text), Ok(link.clone()));
    assert_eq!(PairingLink::parse("https://example.com"), Err(LinkError::NotAPairingLink));
    assert_eq!(
        PairingLink::parse(&format!("molf://pair?fp={fingerprint}&secret={}", link.secret)),
        Err(LinkError::Bad("addr"))
    );
    assert_eq!(PairingLink::parse("molf://pair?addr=1.2.3.4:1&fp=zz&secret=00"), Err(LinkError::Bad("fp")));
    let with_unknown = format!("{text}&iroh=abc");
    assert_eq!(PairingLink::parse(&with_unknown), Ok(link.clone()));

    let far = PairingLink { addrs: Vec::new(), node: Some("4ba1d0e5f2c3".into()), ..link };
    let text = far.to_string();
    assert!(text.starts_with("molf://pair?node=4ba1d0e5f2c3&fp="), "{text}");
    assert_eq!(PairingLink::parse(&text), Ok(far));
    assert_eq!(
        PairingLink::parse(&format!("molf://pair?node=a/b&fp={fingerprint}&secret={}", pairing_secret())),
        Err(LinkError::Bad("node"))
    );
}

#[test]
fn secrets_are_32_hex_digits_and_compare_whole() {
    let a = pairing_secret();
    assert_eq!(a.len(), 32);
    assert!(a.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_ne!(a, pairing_secret());
    assert!(secrets_match(&a, &a.clone()));
    assert!(!secrets_match(&a, &a[..31]));
}
