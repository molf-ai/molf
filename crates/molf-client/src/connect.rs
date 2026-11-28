//! The handshake and the hello, over whatever reaches a daemon: its unix
//! socket, a stream through `ssh`, TLS over TCP. Finding the daemon and
//! starting one is `daemon.rs`.

use std::path::Path;
#[cfg(feature = "tls")]
use std::{
    net::{SocketAddr, TcpStream},
    sync::Arc,
    time::Duration,
};

use molf_platform::socket::UnixStream;

#[cfg(feature = "tls")]
use molf_proto::Role;
use molf_proto::{ClientHello, ClientMessage, Encoding, Framed, ProtocolError, ServerHello, ServerMessage, Transport};
#[cfg(feature = "tls")]
use molf_tls::ClientStream;

/// Connects to the socket without starting anything, saying `hello`: the
/// tray as a watcher, tests and the live layer as this machine's window
/// (`Role::Window` without a desktop). A daemon of this build is found and
/// started by [`crate::daemon::ensure`], whose stream goes to [`over`].
pub fn connect(
    socket: &Path,
    encoding: Encoding,
    hello_: ClientHello,
) -> Result<(Framed<UnixStream>, ServerHello), ProtocolError> {
    over(UnixStream::connect(socket)?, encoding, hello_)
}

/// The phone's way in (MB5): TCP to one of the daemon's addresses, TLS with
/// the phone's own certificate and the daemon's fingerprint pinned in
/// `config`, and the same WebSocket handshake as over the unix socket. A
/// daemon whose certificate is not the pinned one fails inside the TLS
/// handshake, before a byte of the protocol is exchanged. `timeout` bounds
/// the connect and the handshakes together: a phone must not hang on an
/// address that is silently gone.
#[cfg(feature = "tls")]
pub fn connect_tls(
    addr: SocketAddr,
    config: Arc<rustls::ClientConfig>,
    encoding: Encoding,
    client: &str,
    timeout: Duration,
) -> Result<(Framed<ClientStream>, ServerHello), ProtocolError> {
    let socket = TcpStream::connect_timeout(&addr, timeout)?;
    socket.set_read_timeout(Some(timeout))?;
    socket.set_write_timeout(Some(timeout))?;
    socket.set_nodelay(true)?;
    // A link that dies under this connection is the kernel's to notice
    // (D362). Refused by a system that has no such option, the connection
    // is made all the same.
    if let Err(error) = molf_platform::socket::notice_a_dead_link(&socket) {
        tracing::debug!("no bound on a silent link: {error}");
    }
    // Any name: the verifier looks at the fingerprint and nothing else.
    let name = rustls::pki_types::ServerName::try_from("molf").expect("a valid DNS name");
    let connection =
        rustls::ClientConnection::new(config, name).map_err(|e| ProtocolError::Handshake(e.to_string()))?;
    let mut stream = ClientStream::new(connection, socket);
    // An alert here is no refusal of the phone: the daemon has not seen
    // its certificate yet, and whatever answers at a stale address — some
    // other TLS service — may send one. Taken for "not paired", it would
    // stop the tries for good.
    stream.complete_handshake().map_err(|e| ProtocolError::Handshake(format!("tls: {e}")))?;
    // With TLS 1.3 the daemon judges the phone's certificate after the
    // phone's side of the handshake is done — and after this side's
    // verifier took the daemon for the pinned one: its refusal arrives as
    // an alert on the first read, the WebSocket's.
    let framed = handshake(stream, encoding)?;
    let (mut framed, hello) = hello(framed, ClientHello::new(client, Role::Phone))?;
    framed.set_read_timeout(None)?;
    framed.get_mut().socket().set_write_timeout(None)?;
    Ok((framed, hello))
}

fn hello<S: Transport>(mut framed: Framed<S>, hello: ClientHello) -> Result<(Framed<S>, ServerHello), ProtocolError> {
    framed.send(&ClientMessage::Hello(hello))?;
    match framed.recv_message::<ServerMessage>()? {
        ServerMessage::Hello(hello) => Ok((framed, hello)),
        _ => Err(ProtocolError::Handshake("first message was not a hello".into())),
    }
}

/// The handshake and `hello` over a stream already connected: the one
/// [`crate::daemon::ensure`] hands back, or a window's through `ssh` to
/// `molf-server proxy` on another machine (D201, D206), which says
/// `Role::WindowAfar`.
pub fn over<S: Transport>(
    stream: S,
    encoding: Encoding,
    hello_: ClientHello,
) -> Result<(Framed<S>, ServerHello), ProtocolError> {
    // The reads are bounded by whoever made the stream, who knows what it
    // waits for — a daemon starting, an `ssh` signing in. A write that
    // finds no room is the same anywhere: nobody is reading.
    stream.set_write_timeout(Some(HELLO_WRITE))?;
    hello(handshake(stream, encoding)?, hello_)
}

/// How long the handshake and the hello may wait for the socket to take
/// them — a few hundred bytes. After them the connection's thread never
/// waits in a write at all (`Client::start`); a caller that goes on using
/// the stream itself, as the command line does, keeps this bound (A7).
const HELLO_WRITE: std::time::Duration = std::time::Duration::from_secs(10);

/// The WebSocket handshake, carrying our version and encoding in the
/// subprotocol. A daemon that cannot read this refuses here, before either
/// side has sent a message it might half-understand (PR2).
fn handshake<S: Transport>(stream: S, encoding: Encoding) -> Result<Framed<S>, ProtocolError> {
    let request = tungstenite::http::Request::builder()
        // A unix socket has no host; the header is required all the same.
        .uri("ws://molf/")
        .header("Host", "molf")
        .header("Connection", "Upgrade")
        .header("Upgrade", "websocket")
        .header("Sec-WebSocket-Version", "13")
        .header("Sec-WebSocket-Key", tungstenite::handshake::client::generate_key())
        .header("Sec-WebSocket-Protocol", molf_proto::subprotocol(encoding))
        .body(())
        .map_err(|e| ProtocolError::Handshake(e.to_string()))?;
    let config = Some(molf_proto::wire::websocket());
    let (socket, response) = tungstenite::client::client_with_config(request, stream, config).map_err(|e| {
        let io = match &e {
            tungstenite::HandshakeError::Failure(tungstenite::Error::Io(io)) => refused(io),
            _ => None,
        };
        io.unwrap_or_else(|| ProtocolError::Handshake(e.to_string()))
    })?;
    let agreed = response
        .headers()
        .get("sec-websocket-protocol")
        .and_then(|v| v.to_str().ok())
        .and_then(molf_proto::parse_subprotocol);
    let Some((_, agreed)) = agreed else {
        return Err(ProtocolError::Handshake("the daemon did not agree a protocol version we can speak".into()));
    };
    Ok(Framed::new(socket, agreed))
}

/// The daemon's own refusal of this client, as opposed to a link that
/// broke or a daemon this client does not trust: an alert the daemon sent
/// (D250). A daemon that is not the pinned one is refused by this side's
/// verifier, which is no alert received.
#[cfg(feature = "tls")]
fn refused(error: &std::io::Error) -> Option<ProtocolError> {
    match error.get_ref()?.downcast_ref::<rustls::Error>()? {
        rustls::Error::AlertReceived(alert) => Some(ProtocolError::NotLetIn(format!("{alert:?}"))),
        _ => None,
    }
}

/// Without TLS no alert can arrive: every failure of the handshake is the
/// link's.
#[cfg(not(feature = "tls"))]
fn refused(_: &std::io::Error) -> Option<ProtocolError> {
    None
}
