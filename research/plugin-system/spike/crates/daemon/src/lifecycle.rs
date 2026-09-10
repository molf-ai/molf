//! Starting the daemon, and finding out whether one is already there.
//!
//! Two mechanisms in the design, one of them here. This is the "app was
//! launched, there had better be a daemon" path: the client connects, and if
//! nothing answers it starts one out of its own executable. The other path is
//! a systemd socket unit, which is what a phone needs — it must reach a
//! machine where nobody opened the app at all — and it is not in this spike.
//! They do not collide: with the unit installed the socket always answers, so
//! this code never fires.
//!
//! Liveness is a lock the daemon holds for its whole life, never a pid file. A
//! pid is reused; a pid file left by `kill -9` claims a daemon that is not
//! there, and the fix people reach for is to carry process start ticks and a
//! boot id beside the pid. A lock makes the question stop existing.

use std::{
    io::ErrorKind,
    os::{
        fd::AsRawFd,
        unix::net::{UnixListener, UnixStream},
    },
    time::{Duration, Instant},
};

use molf_proto::{Encoding, Framed, ProtocolError, ServerMessage};

use crate::paths;

pub struct DaemonLock {
    _file: std::fs::File,
}

/// `Ok(None)` means somebody else holds it, which is the same as "a daemon is
/// running", because nothing else ever takes this lock.
pub fn try_lock() -> std::io::Result<Option<DaemonLock>> {
    paths::ensure_runtime_dir()?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(paths::lock_path())?;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc == 0 {
        Ok(Some(DaemonLock { _file: file }))
    } else {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::EWOULDBLOCK) {
            Ok(None)
        } else {
            Err(error)
        }
    }
}

/// Detaches from whoever started us: a new session so the daemon does not die
/// with the terminal that launched the app, and no inherited standard streams
/// so that terminal gets its prompt back.
pub fn daemonise() -> std::io::Result<()> {
    // The log is opened before the lock, including on a first-ever launch.
    paths::ensure_runtime_dir()?;
    // Safe here and nowhere later: this runs before any thread exists.
    match unsafe { libc::fork() } {
        -1 => return Err(std::io::Error::last_os_error()),
        0 => {}
        _ => std::process::exit(0),
    }
    if unsafe { libc::setsid() } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    let log = std::fs::OpenOptions::new().create(true).append(true).open(paths::log_path())?;
    let null = std::fs::File::open("/dev/null")?;
    unsafe {
        libc::dup2(null.as_raw_fd(), 0);
        libc::dup2(log.as_raw_fd(), 1);
        libc::dup2(log.as_raw_fd(), 2);
    }
    Ok(())
}

/// Binds the socket, replacing one left behind by a daemon that was killed.
///
/// Unlinking is safe only because we hold the lock: a socket file whose owner
/// is alive is never reached here.
pub fn bind(_lock: &DaemonLock) -> std::io::Result<UnixListener> {
    let path = paths::socket_path();
    match UnixStream::connect(&path) {
        Ok(_) => {
            return Err(std::io::Error::new(
                ErrorKind::AddrInUse,
                "another daemon answers on this socket",
            ));
        }
        Err(_) => {
            let _ = std::fs::remove_file(&path);
        }
    }
    let listener = UnixListener::bind(&path)?;
    // The socket is the whole authority on this machine: whoever can connect
    // can start processes as this user. Same reasoning paneflow writes down,
    // and the same limit — it holds only while there is no network surface.
    let mode = std::fs::Permissions::from(std::os::unix::fs::PermissionsExt::from_mode(0o600));
    std::fs::set_permissions(&path, mode)?;
    Ok(listener)
}

pub enum Started {
    /// One was already running.
    Existing,
    /// This call started it.
    Spawned,
}

/// Connects, starting a daemon if nothing answers.
///
/// The lock is what makes two clients launched at the same moment produce one
/// daemon: whoever takes it starts the process, and the other waits for the
/// socket to appear rather than starting a second one.
pub fn connect_or_start(
    encoding: Encoding,
) -> Result<(Framed<UnixStream>, ServerMessage, Started), ProtocolError> {
    if let Ok(framed) = connect(encoding) {
        let hello = handshake(framed)?;
        return Ok((hello.0, hello.1, Started::Existing));
    }

    // Spawn unconditionally and let the lock sort it out on the daemon's side.
    //
    // The first version tested the lock here, released it, and then spawned.
    // That gap was long enough for two clients to each start a daemon: one
    // bound the socket, the second found nothing at the path a moment earlier,
    // unlinked it and bound its own. Two daemons then served two sets of
    // sessions, and a window and a command line talking to different ones is a
    // very confusing thing to debug. Now only the daemon takes the lock, and
    // the loser exits before it can touch the socket file.
    let exe = std::env::current_exe().map_err(|e| ProtocolError::Io(e.to_string()))?;
    std::process::Command::new(exe)
        .arg("--daemon")
        .spawn()
        .and_then(|mut child| child.wait())
        .map_err(|e| ProtocolError::Io(e.to_string()))?;

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(framed) = connect(encoding) {
            let hello = handshake(framed)?;
            return Ok((hello.0, hello.1, Started::Spawned));
        }
        if Instant::now() > deadline {
            return Err(ProtocolError::Io(format!(
                "no daemon on {} after 5s; see {}",
                paths::socket_path().display(),
                paths::log_path().display()
            )));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn connect(encoding: Encoding) -> Result<Framed<UnixStream>, ProtocolError> {
    let stream =
        UnixStream::connect(paths::socket_path()).map_err(|e| ProtocolError::Io(e.to_string()))?;
    client_handshake(stream, encoding)
}

/// Connects to a daemon at a path of the caller's choosing, with the full
/// handshake. Tests use it to get a daemon of their own instead of sharing the
/// user's — two tests adopting each other's sessions is not a test.
pub fn connect_at(
    path: &std::path::Path,
    encoding: Encoding,
) -> Result<(Framed<UnixStream>, ServerMessage), ProtocolError> {
    let stream = UnixStream::connect(path).map_err(|e| ProtocolError::Io(e.to_string()))?;
    handshake(client_handshake(stream, encoding)?)
}

/// The WebSocket handshake, carrying our version and encoding in the
/// subprotocol. A daemon that cannot read this refuses here, before either
/// side has sent a message it might half-understand.
fn client_handshake(
    stream: UnixStream,
    encoding: Encoding,
) -> Result<Framed<UnixStream>, ProtocolError> {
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
    let (socket, response) = tungstenite::client(request, stream)
        .map_err(|e| ProtocolError::Handshake(e.to_string()))?;

    let agreed = response
        .headers()
        .get("sec-websocket-protocol")
        .and_then(|v| v.to_str().ok())
        .and_then(molf_proto::parse_subprotocol);
    let Some((_, agreed)) = agreed else {
        return Err(ProtocolError::Handshake(
            "daemon did not agree a protocol version we can speak".into(),
        ));
    };
    Ok(Framed::new(socket, agreed))
}

fn handshake(
    mut framed: Framed<UnixStream>,
) -> Result<(Framed<UnixStream>, ServerMessage), ProtocolError> {
    framed.send(&molf_proto::ClientMessage::Hello(molf_proto::ClientHello {
        protocol: molf_proto::PROTOCOL,
        client: format!("molf/{}", env!("CARGO_PKG_VERSION")),
        capabilities: molf_proto::CAPABILITIES.iter().map(|s| s.to_string()).collect(),
    }))?;
    let hello = framed.recv::<ServerMessage>()?.ok_or(ProtocolError::Closed)?;
    Ok((framed, hello))
}

/// Whether a daemon actually answers, not whether the file is there. A socket
/// left behind by one that was killed still exists; only connecting says
/// anything, and that difference cost an afternoon of a script hanging on a
/// file that outlived its owner.
pub fn socket_answers() -> bool {
    UnixStream::connect(paths::socket_path()).is_ok()
}
