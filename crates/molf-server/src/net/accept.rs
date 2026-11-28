//! A phone's connection up to the protocol (MB5): TLS within one bound for
//! both handshakes, the certificate checked, and who is on the other end
//! decided. From there it is served like the window (`server::serve`).
//!
//! Nothing here trusts the peer to hurry. A read timeout bounds one read,
//! not a handshake: a peer that sends a byte every nine seconds would keep
//! a thread for ever under `set_read_timeout(10 s)`. So the bound is a
//! deadline that shuts the socket, and the handshakes under way at once are
//! counted — an address on the network is reachable by more than phones.

use std::{
    net::{Shutdown, SocketAddr, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc::{RecvTimeoutError, Sender, channel},
    },
    time::Duration,
};

use molf_proto::ProtocolError;
use molf_tls::ServerStream;

use super::Peer;
use crate::{hub::Hub, server};

/// Handshakes under way at once. A phone makes one per address it knows
/// and there are few phones; what is beyond this is somebody else.
pub const HANDSHAKES: usize = 16;

/// Serves a connection a listener accepted, on a thread of its own.
pub fn accept(stream: TcpStream, peer: SocketAddr, hub: Arc<Hub>) {
    let Some(slot) = Slot::take(&hub.net().handshakes) else {
        tracing::warn!(%peer, "too many handshakes at once; closed");
        return;
    };
    let spawned = std::thread::Builder::new().name("phone connection".into()).spawn(move || {
        if let Err(error) = run(stream, hub, slot)
            && !matches!(error, ProtocolError::Closed)
        {
            tracing::warn!(%peer, "phone connection ended: {error}");
        }
    });
    if let Err(error) = spawned {
        tracing::error!(%peer, "no thread for the connection: {error}");
    }
}

fn run(stream: TcpStream, hub: Arc<Hub>, slot: Slot) -> Result<(), ProtocolError> {
    // Both handshakes together, TLS and WebSocket (`Timing::net_handshake`).
    let bound = hub.timing.net_handshake;
    let deadline = Deadline::arm(&stream, bound)?;
    stream.set_nodelay(true)?;
    // A phone that left the network without a word is the kernel's to
    // notice (D362): its attachments go with the connection.
    if let Err(error) = molf_platform::socket::notice_a_dead_link(&stream) {
        tracing::debug!("no bound on a silent link: {error}");
    }
    // The socket's own bound stays for writes: a phone that stops reading
    // holds up only its own thread, and not for ever (A7).
    stream.set_write_timeout(Some(bound))?;
    let Some(config) = hub.net().server_config() else {
        return Err(ProtocolError::Handshake("the daemon has no network identity".into()));
    };
    let connection = rustls::ServerConnection::new(config).map_err(|e| ProtocolError::Handshake(e.to_string()))?;
    let mut tls = ServerStream::new(connection, stream);
    if let Err(error) = tls.complete_handshake() {
        linger(tls.socket());
        return Err(ProtocolError::Handshake(format!("tls: {error}")));
    }
    let Some(fingerprint) = tls.peer_fingerprint() else {
        return Err(ProtocolError::Handshake("no client certificate".into()));
    };
    let Some(peer) = hub.net().arrived(fingerprint) else {
        linger(tls.socket());
        return Err(ProtocolError::Handshake(format!("{} is not admitted", fingerprint.short())));
    };
    tracing::info!(fingerprint = %fingerprint.short(), guest = matches!(peer, Peer::Guest(_)), "phone connected");
    let result = server::serve(tls, hub.clone(), Some(peer), move || {
        deadline.disarm();
        drop(slot);
    });
    // `serve` said who it ended as: a guest that paired left as a device.
    hub.net().left(result.peer.unwrap_or(peer));
    tracing::info!(fingerprint = %fingerprint.short(), "phone disconnected");
    // The TLS session is over with the socket; no goodbye of its own.
    result.ended
}

/// A refusal's alert is in the socket; the peer must read it before the
/// close. Closed with what the peer sent still unread, the socket goes with
/// a reset, and Windows drops on a reset what the receiver had not read yet
/// — the alert with it, and the phone takes a refusal for a broken line
/// (measured on the Windows stand). So: our side shut, the rest of theirs
/// read and thrown away, briefly, and only then the close.
fn linger(socket: &TcpStream) {
    use std::io::Read as _;
    let _ = socket.shutdown(Shutdown::Write);
    let _ = socket.set_read_timeout(Some(Duration::from_millis(100)));
    let until = std::time::Instant::now() + Duration::from_secs(1);
    let mut sink = [0u8; 4096];
    let mut reading = socket;
    while std::time::Instant::now() < until {
        match reading.read(&mut sink) {
            Ok(0) => return,
            Ok(_) => {}
            Err(error) if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => return,
        }
    }
}

/// One of the `HANDSHAKES`, given back when dropped.
struct Slot(Arc<AtomicUsize>);

impl Slot {
    fn take(count: &Arc<AtomicUsize>) -> Option<Self> {
        count.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < HANDSHAKES).then_some(n + 1)).ok()?;
        Some(Self(count.clone()))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Shuts the socket at `wait` unless disarmed first: every read and write
/// under way then fails, whatever it was waiting for.
struct Deadline(Sender<()>);

impl Deadline {
    fn arm(stream: &TcpStream, wait: Duration) -> std::io::Result<Self> {
        let socket = stream.try_clone()?;
        let (disarm, disarmed) = channel::<()>();
        std::thread::Builder::new().name("handshake deadline".into()).spawn(move || {
            if let Err(RecvTimeoutError::Timeout) = disarmed.recv_timeout(wait) {
                let _ = socket.shutdown(Shutdown::Both);
            }
        })?;
        Ok(Self(disarm))
    }

    fn disarm(self) {
        let _ = self.0.send(());
    }
}
