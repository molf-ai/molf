//! Finding the daemon, and starting one when nothing answers (DM1).
//!
//! The client never takes the daemon's lock (DM2) and never believes a file:
//! a socket can outlive its owner, and only an answer on it means a daemon.

use std::{
    io,
    net::{SocketAddr, TcpStream},
    os::unix::net::UnixStream,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use molf_proto::{ClientHello, ClientMessage, Encoding, Framed, ProtocolError, ServerHello, ServerMessage, Transport};
use molf_tls::ClientStream;

/// How long between looks at the socket while a daemon is starting. Measured
/// in the spike: 21 ms from "no daemon" to "connected".
const POLL: Duration = Duration::from_millis(10);

/// After this long without an answer the daemon is started once more: the one
/// before may have lost the race for the lock to a daemon that was just then
/// leaving, and left with it.
const RESPAWN_AFTER: Duration = Duration::from_secs(2);

/// Connects without starting anything. What tests use, and a window that
/// must not bring back a daemon the person stopped (PR16).
pub fn connect(
    socket: &Path,
    encoding: Encoding,
    client: &str,
) -> Result<(Framed<UnixStream>, ServerHello), ProtocolError> {
    connect_with(socket, encoding, client, false)
}

/// Connects as a watcher: never starts a daemon and never keeps one alive
/// (TR3). For the tray and for `molf --status` / `--stop`.
pub fn connect_watcher(
    socket: &Path,
    encoding: Encoding,
    client: &str,
) -> Result<(Framed<UnixStream>, ServerHello), ProtocolError> {
    connect_with(socket, encoding, client, true)
}

fn connect_with(
    socket: &Path,
    encoding: Encoding,
    client: &str,
    watcher: bool,
) -> Result<(Framed<UnixStream>, ServerHello), ProtocolError> {
    let stream = UnixStream::connect(socket)?;
    hello(handshake(stream, encoding)?, ClientHello { watcher, ..ClientHello::named(client) })
}

/// As [`connect`], saying `hello`.
pub fn connect_as(
    socket: &Path,
    encoding: Encoding,
    hello_: &ClientHello,
) -> Result<(Framed<UnixStream>, ServerHello), ProtocolError> {
    let stream = UnixStream::connect(socket)?;
    hello(handshake(stream, encoding)?, hello_.clone())
}

/// A window's connection to a daemon on another machine (D201, D206): the
/// stream is whatever carries the bytes there — the end of a socket pair
/// whose other end is `ssh host molf-server proxy`. The hello says so, and
/// the daemon serves it like a phone rather than as this machine's window.
pub fn connect_remote<S: Transport>(
    stream: S,
    encoding: Encoding,
    client: &str,
) -> Result<(Framed<S>, ServerHello), ProtocolError> {
    hello(handshake(stream, encoding)?, ClientHello { remote: true, ..ClientHello::named(client) })
}

/// The phone's way in (MB5): TCP to one of the daemon's addresses, TLS with
/// the phone's own certificate and the daemon's fingerprint pinned in
/// `config`, and the same WebSocket handshake as over the unix socket. A
/// daemon whose certificate is not the pinned one fails inside the TLS
/// handshake, before a byte of the protocol is exchanged. `timeout` bounds
/// the connect and the handshakes together: a phone must not hang on an
/// address that is silently gone.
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
    // Any name: the verifier looks at the fingerprint and nothing else.
    let name = rustls::pki_types::ServerName::try_from("molf").expect("a valid DNS name");
    let connection =
        rustls::ClientConnection::new(config, name).map_err(|e| ProtocolError::Handshake(e.to_string()))?;
    let mut stream = ClientStream::new(connection, socket);
    stream.complete_handshake().map_err(|e| ProtocolError::Handshake(format!("tls: {e}")))?;
    let framed = handshake(stream, encoding)?;
    let (mut framed, hello) = hello(framed, ClientHello::named(client))?;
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

/// Connects to `socket`, calling `start` when nothing answers.
///
/// How a daemon is started is the caller's business — which executable, with
/// which arguments — so the client knows a socket and nothing of the binary.
/// `start` is called again when the daemon it started does not answer in
/// time; it must return once the daemon is on its way, not once it serves.
///
/// Blocks, so it is called from a background thread; `cancel` ends the wait.
/// There is no deadline of its own (D66): a machine under load takes what it
/// takes, and the person can give up.
pub fn connect_or_start(
    socket: &Path,
    encoding: Encoding,
    client: &str,
    start: impl FnMut() -> io::Result<()>,
    cancel: &AtomicBool,
) -> Result<(Framed<UnixStream>, ServerHello), ProtocolError> {
    connect_or_start_as(socket, encoding, &ClientHello::named(client), start, cancel)
}

/// As [`connect_or_start`], saying `hello`: the window's, with its desktop.
pub fn connect_or_start_as(
    socket: &Path,
    encoding: Encoding,
    hello: &ClientHello,
    mut start: impl FnMut() -> io::Result<()>,
    cancel: &AtomicBool,
) -> Result<(Framed<UnixStream>, ServerHello), ProtocolError> {
    if let Ok(connected) = connect_as(socket, encoding, hello) {
        return Ok(connected);
    }
    let mut start = || {
        start().map_err(|e| io::Error::new(e.kind(), format!("cannot start the daemon: {e}")))?;
        Ok::<_, ProtocolError>(Instant::now())
    };
    let mut started_at = start()?;
    loop {
        if let Ok(connected) = connect_as(socket, encoding, hello) {
            return Ok(connected);
        }
        if cancel.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                format!("cancelled; no daemon on {} yet", socket.display()),
            )
            .into());
        }
        if started_at.elapsed() > RESPAWN_AFTER {
            started_at = start()?;
        }
        std::thread::sleep(POLL);
    }
}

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
    let (socket, response) =
        tungstenite::client(request, stream).map_err(|e| ProtocolError::Handshake(e.to_string()))?;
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
