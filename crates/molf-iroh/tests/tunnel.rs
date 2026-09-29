//! Both halves of the tunnel over the real iroh network: the phone's
//! loopback address reaches the daemon's `accept` by the id alone. Needs
//! the internet (discovery by n0's DNS), so it runs on request:
//! `cargo test -p molf-iroh -- --ignored`.

use std::{
    io::{Read, Write},
    net::TcpStream,
    time::Duration,
};

use molf_iroh::Tunnel;

#[test]
#[ignore = "needs the internet"]
fn a_connection_to_the_phones_address_arrives_at_the_daemon_by_its_id() {
    let daemon = Tunnel::serve(Tunnel::new_secret(), |mut stream, _| {
        std::thread::spawn(move || {
            let mut buffer = [0u8; 5];
            stream.read_exact(&mut buffer).unwrap();
            stream.write_all(&buffer).unwrap();
        });
    })
    .unwrap();
    let (_phone, address) = Tunnel::dial(&daemon.id()).unwrap();
    let mut socket = TcpStream::connect(address).unwrap();
    socket.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    socket.write_all(b"hello").unwrap();
    let mut echoed = [0u8; 5];
    socket.read_exact(&mut echoed).unwrap();
    assert_eq!(&echoed, b"hello");
}
