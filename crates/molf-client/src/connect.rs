//! The handshake and the hello, over whatever reaches a daemon: its unix
//! socket, a stream through `ssh`, TLS over TCP. Finding the daemon and
//! starting one is `daemon.rs`.

use std::{
    net::{SocketAddr, TcpStream},
    os::unix::net::UnixStream,
    path::Path,
    sync::Arc,
    time::Duration,
};

use molf_proto::{
    ClientHello, ClientMessage, Encoding, Framed, ProtocolError, Role, ServerHello, ServerMessage, Transport,
};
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
    hello(handshake(stream, encoding)?, hello_)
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
