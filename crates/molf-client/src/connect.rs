//! Finding the daemon, and starting one when nothing answers (DM1).
//!
//! The client never takes the daemon's lock (DM2) and never believes a file:
//! a socket can outlive its owner, and only an answer on it means a daemon.

use std::{
    os::unix::net::UnixStream,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use molf_proto::{ClientHello, ClientMessage, Encoding, Framed, ProtocolError, ServerHello, ServerMessage};
use molf_settings::paths::Dirs;

pub enum Started {
    /// One was already running.
    Existing,
    /// This call started it.
    Spawned,
}

/// How long between looks at the socket while a daemon is starting. Measured
/// in the spike: 21 ms from "no daemon" to "connected".
const POLL: Duration = Duration::from_millis(10);

/// After this long without an answer the daemon is started once more: the one
/// before may have lost the race for the lock to a daemon that was just then
/// leaving, and left with it.
const RESPAWN_AFTER: Duration = Duration::from_secs(2);

/// Connects without starting anything. What `status`, `list` and tests use:
/// looking at a daemon must not create one (DM22).
pub fn connect(
    socket: &Path,
    encoding: Encoding,
    client: &str,
    capabilities: &[&str],
) -> Result<(Framed<crate::metered::Metered<UnixStream>>, ServerHello), ProtocolError> {
    let stream = UnixStream::connect(socket).map_err(|e| ProtocolError::Io(e.to_string()))?;
    let mut framed = handshake(stream, encoding)?;
    framed.send(&ClientMessage::Hello(ClientHello {
        protocol: molf_proto::PROTOCOL,
        client: client.to_string(),
        capabilities: capabilities.iter().map(|s| s.to_string()).collect(),
    }))?;
    match framed.recv::<ServerMessage>()?.ok_or(ProtocolError::Closed)? {
        ServerMessage::Hello(hello) => Ok((framed, hello)),
        _ => Err(ProtocolError::Handshake("first message was not a hello".into())),
    }
}

/// Connects, starting a daemon out of this executable if nothing answers.
///
/// Blocks, so it is called from a background thread; `cancel` ends the wait.
/// There is no deadline of its own (D66): a machine under load takes what it
/// takes, and the person can give up. A daemon that cannot start at all says
/// why in its log, and the error names that log.
pub fn connect_or_start(
    dirs: &Dirs,
    encoding: Encoding,
    client: &str,
    capabilities: &[&str],
    cancel: &AtomicBool,
) -> Result<(Framed<crate::metered::Metered<UnixStream>>, ServerHello, Started), ProtocolError> {
    let socket = dirs.socket();
    if let Ok((framed, hello)) = connect(&socket, encoding, client, capabilities) {
        return Ok((framed, hello, Started::Existing));
    }
    let mut spawned_at = spawn_daemon(dirs)?;
    loop {
        if let Ok((framed, hello)) = connect(&socket, encoding, client, capabilities) {
            return Ok((framed, hello, Started::Spawned));
        }
        if cancel.load(Ordering::Acquire) {
            return Err(ProtocolError::Io(format!(
                "cancelled; no daemon on {} yet, see {}",
                socket.display(),
                dirs.daemon_log().display()
            )));
        }
        if spawned_at.elapsed() > RESPAWN_AFTER {
            spawned_at = spawn_daemon(dirs)?;
        }
        std::thread::sleep(POLL);
    }
}

/// Spawned unconditionally; the lock sorts out on the daemon's side which of
/// several started at once gets to serve (DM2).
fn spawn_daemon(dirs: &Dirs) -> Result<Instant, ProtocolError> {
    let exe = std::env::current_exe().map_err(|e| ProtocolError::Io(e.to_string()))?;
    std::process::Command::new(exe)
        .arg("--daemon")
        .args(dirs.as_args())
        .stdin(std::process::Stdio::null())
        .spawn()
        // The child forks and its parent half exits at once; waiting for it
        // leaves no zombie behind.
        .and_then(|mut child| child.wait())
        .map_err(|e| ProtocolError::Io(format!("cannot start the daemon: {e}")))?;
    Ok(Instant::now())
}

/// The WebSocket handshake, carrying our version and encoding in the
/// subprotocol. A daemon that cannot read this refuses here, before either
/// side has sent a message it might half-understand (PR2).
fn handshake(stream: UnixStream, encoding: Encoding) -> Result<Framed<crate::metered::Metered<UnixStream>>, ProtocolError> {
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
        tungstenite::client(request, crate::metered::Metered::new(stream)).map_err(|e| ProtocolError::Handshake(e.to_string()))?;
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
