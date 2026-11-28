//! Encoding and framing.
//!
//! Framing is WebSocket's, not ours. The reason is that the phone needs it
//! anyway — a browser cannot open a raw socket — and a second framing for the
//! local case would be a second thing to get wrong for no gain. A WebSocket
//! runs over anything that reads and writes bytes, including the unix socket
//! the local daemon listens on, and it brings a version handshake with it.
//!
//! Encoding is negotiated once, in that handshake, and is fixed for the
//! connection. Both encodings carry the same `serde` types.

#[cfg(feature = "framing")]
use std::{io, time::Duration};

use serde::{Serialize, de::DeserializeOwned};

/// What `poll` waits on: a descriptor on Unix, a `SOCKET` on Windows —
/// the same type `molf_platform::socket::RawSocket` names.
#[cfg(all(feature = "framing", unix))]
pub type RawSocket = std::os::fd::RawFd;
#[cfg(all(feature = "framing", windows))]
pub type RawSocket = std::os::windows::io::RawSocket;

#[cfg(feature = "framing")]
/// What a connection runs over: a unix socket for the window, TCP under TLS
/// for the phone (MB5). The loop on either side needs three things of it
/// besides bytes — a socket to `poll` on, a switch to non-blocking, which
/// is how it runs once the hellos are said (`send`), and timeouts for the
/// handshake before that, in both directions: nothing waits without a
/// bound (A7) — and nothing else, so the same loop serves both.
pub trait Transport: io::Read + io::Write + Send + 'static {
    fn raw_socket(&self) -> RawSocket;
    fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()>;
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()>;
    fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()>;
}

#[cfg(all(feature = "framing", unix))]
impl Transport for std::os::unix::net::UnixStream {
    fn raw_socket(&self) -> RawSocket {
        std::os::fd::AsRawFd::as_raw_fd(self)
    }
    fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
        std::os::unix::net::UnixStream::set_nonblocking(self, nonblocking)
    }
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        std::os::unix::net::UnixStream::set_read_timeout(self, timeout)
    }
    fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        std::os::unix::net::UnixStream::set_write_timeout(self, timeout)
    }
}

#[cfg(all(feature = "framing", windows))]
impl Transport for uds_windows::UnixStream {
    fn raw_socket(&self) -> RawSocket {
        std::os::windows::io::AsRawSocket::as_raw_socket(self)
    }
    fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
        uds_windows::UnixStream::set_nonblocking(self, nonblocking)
    }
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        uds_windows::UnixStream::set_read_timeout(self, timeout)
    }
    fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        uds_windows::UnixStream::set_write_timeout(self, timeout)
    }
}

#[cfg(feature = "framing")]
impl Transport for std::net::TcpStream {
    fn raw_socket(&self) -> RawSocket {
        #[cfg(unix)]
        return std::os::fd::AsRawFd::as_raw_fd(self);
        #[cfg(windows)]
        std::os::windows::io::AsRawSocket::as_raw_socket(self)
    }
    fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
        std::net::TcpStream::set_nonblocking(self, nonblocking)
    }
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        std::net::TcpStream::set_read_timeout(self, timeout)
    }
    fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        std::net::TcpStream::set_write_timeout(self, timeout)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    /// Readable in a capture, parsed by a browser with no library. What a
    /// person debugging with reaches for, and a fine default for a phone
    /// showing a list of agent events rather than a live screen.
    Json,
    /// Same types, fewer bytes. What a desktop client asks for.
    MessagePack,
}

impl Encoding {
    pub fn name(self) -> &'static str {
        match self {
            Encoding::Json => "json",
            Encoding::MessagePack => "msgpack",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "json" => Some(Encoding::Json),
            "msgpack" => Some(Encoding::MessagePack),
            _ => None,
        }
    }

    pub fn encode<T: Serialize>(self, value: &T) -> Result<Vec<u8>, ProtocolError> {
        match self {
            Encoding::Json => serde_json::to_vec(value).map_err(|e| ProtocolError::Encode(e.to_string())),
            // `with_struct_map` is the whole versioning story in this encoding:
            // the compact form writes struct fields positionally, which makes
            // adding a field a breaking change and turns a peer of another build
            // into a liar rather than an error. Field names cost bytes; the hot path
            // avoids them by being tuples, not by dropping the names here.
            Encoding::MessagePack => {
                let mut out = Vec::new();
                let mut ser = rmp_serde::Serializer::new(&mut out).with_struct_map();
                value.serialize(&mut ser).map_err(|e| ProtocolError::Encode(e.to_string()))?;
                Ok(out)
            }
        }
    }

    pub fn decode<T: DeserializeOwned>(self, bytes: &[u8]) -> Result<T, ProtocolError> {
        match self {
            Encoding::Json => serde_json::from_slice(bytes).map_err(|e| ProtocolError::Decode(e.to_string())),
            Encoding::MessagePack => rmp_serde::from_slice(bytes).map_err(|e| ProtocolError::Decode(e.to_string())),
        }
    }

    /// JSON goes in text frames so a browser's devtools show it as text;
    /// MessagePack goes in binary frames. Nothing else depends on this.
    pub fn is_text(self) -> bool {
        matches!(self, Encoding::Json)
    }
}

#[derive(Debug)]
pub enum ProtocolError {
    Encode(String),
    Decode(String),
    /// The peer speaks a version or an encoding this build does not.
    Handshake(String),
    /// The peer answered and would not let this client in: it refused the
    /// client's certificate (D250). Not the same as not getting through.
    NotLetIn(String),
    Closed,
    /// The peer stopped taking what is sent to it: nothing got through for
    /// as long as a connection waits, or more queued up for it than a
    /// connection keeps (`send`). The connection ends; a thread waiting on
    /// it for ever would be worse (A7).
    Stalled(&'static str),
    /// The socket itself failed. Kept whole: its kind says what happened,
    /// which a string would only describe.
    Io(std::io::Error),
    /// The WebSocket broke its own rules: a malformed frame, a message over
    /// the limit.
    #[cfg(feature = "framing")]
    WebSocket(tungstenite::Error),
}

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProtocolError::Encode(m) => write!(f, "encode: {m}"),
            ProtocolError::Decode(m) => write!(f, "decode: {m}"),
            ProtocolError::Handshake(m) => write!(f, "handshake: {m}"),
            ProtocolError::NotLetIn(m) => write!(f, "not let in: {m}"),
            ProtocolError::Closed => write!(f, "connection closed"),
            ProtocolError::Stalled(how) => write!(f, "the peer stopped reading: {how}"),
            ProtocolError::Io(error) => write!(f, "io: {error}"),
            #[cfg(feature = "framing")]
            ProtocolError::WebSocket(error) => write!(f, "websocket: {error}"),
        }
    }
}

impl std::error::Error for ProtocolError {}

impl From<std::io::Error> for ProtocolError {
    fn from(error: std::io::Error) -> Self {
        ProtocolError::Io(error)
    }
}

#[cfg(feature = "framing")]
/// What a read found.
#[derive(Debug)]
pub enum Recv<T> {
    Message(T),
    /// Nothing complete is there yet (a socket that does not block), or nothing arrived before
    /// the read timed out. Not an error: it is how a single-threaded
    /// connection loop hands the waiting back to `poll` without a second
    /// thread and without a lock over the socket.
    Idle,
}

/// The most one message may be on the wire, in bytes: what both ends tell
/// their WebSocket to read, and what neither sends more than (`send`). A
/// session takes 32 MiB of input at once (`molf-session`), and a paste
/// that size has to get there to be refused in the session's own words;
/// what does not fit here is refused before it is sent, to whoever said
/// it — a frame the other end will not read ends the connection, and sent
/// again by a client that keeps its input (D361) it would end the next
/// one too.
pub const MAX_MESSAGE: usize = 40 * 1024 * 1024;

#[cfg(feature = "framing")]
/// What both ends tell tungstenite: one frame a message, up to
/// [`MAX_MESSAGE`]. Its own defaults disagree with each other — 16 MiB a
/// frame, 64 MiB a message — and with what a session takes.
pub fn websocket() -> tungstenite::protocol::WebSocketConfig {
    tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE))
}

#[cfg(feature = "framing")]
/// One message, encoded: what `Framed::frame` makes and `Framed::begin`
/// takes.
pub struct Frame(tungstenite::Message);

#[cfg(feature = "framing")]
impl Frame {
    /// A WebSocket ping: the other end's WebSocket answers it by itself,
    /// with the next thing it writes.
    pub fn ping() -> Self {
        Self(tungstenite::Message::Ping(Default::default()))
    }

    /// Its bytes, without the WebSocket's few around them.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(feature = "framing")]
/// A WebSocket carrying one of the two encodings.
///
/// One thread per connection, no runtime: a daemon holds a handful of clients,
/// not thousands, and an async runtime here would buy contention with the
/// pty reader threads rather than throughput.
pub struct Framed<S: std::io::Read + std::io::Write> {
    socket: tungstenite::WebSocket<S>,
    encoding: Encoding,
    /// A frame of any kind came since `take_heard`: a message, a ping, a
    /// pong.
    heard: bool,
}

#[cfg(feature = "framing")]
impl<S: std::io::Read + std::io::Write> Framed<S> {
    pub fn new(socket: tungstenite::WebSocket<S>, encoding: Encoding) -> Self {
        Self { socket, encoding, heard: false }
    }

    pub fn encoding(&self) -> Encoding {
        self.encoding
    }

    /// A message as it goes on the wire, not yet sent.
    pub fn frame<T: Serialize>(&self, value: &T) -> Result<Frame, ProtocolError> {
        let bytes = self.encoding.encode(value)?;
        Ok(Frame(if self.encoding.is_text() {
            tungstenite::Message::Text(
                String::from_utf8(bytes).map_err(|e| ProtocolError::Encode(e.to_string()))?.into(),
            )
        } else {
            tungstenite::Message::Binary(bytes.into())
        }))
    }

    /// Sends and waits until all of it is written: for the hellos, the
    /// command line and tests, on a socket that blocks. A connection's
    /// loop sends through `send::Sender`, which never waits in a write.
    pub fn send<T: Serialize>(&mut self, value: &T) -> Result<(), ProtocolError> {
        let frame = self.frame(value)?;
        self.socket.send(frame.0).map_err(map_ws_error)
    }

    /// Hands a frame to the socket, which writes as much of it as it takes
    /// now; `flush` says when the rest has gone. One frame at a time: the
    /// next is begun once the last is flushed, so that what is sent next
    /// can still be chosen.
    pub fn begin(&mut self, frame: Frame) -> Result<(), ProtocolError> {
        match self.socket.write(frame.0) {
            Ok(()) => Ok(()),
            // Kept by the socket and written on the next `flush`.
            Err(tungstenite::Error::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock => Ok(()),
            Err(error) => Err(map_ws_error(error)),
        }
    }

    /// Writes what the socket still holds — the frame begun, and whatever
    /// the WebSocket or what it runs over owes the other end by itself: a
    /// pong, a TLS record. `false`: the socket took no more, and some is
    /// left — on a socket that does not block.
    pub fn flush(&mut self) -> Result<bool, ProtocolError> {
        match self.socket.flush() {
            Ok(()) => Ok(true),
            Err(tungstenite::Error::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock => Ok(false),
            Err(error) => Err(map_ws_error(error)),
        }
    }

    /// The next message, or `Idle` once the read times out — at once, on a
    /// socket that does not block: what a connection's loop drains with
    /// after `poll` said "readable". Pings and pongs are answered and
    /// skipped; a close is `Err(Closed)`.
    pub fn recv<T: DeserializeOwned>(&mut self) -> Result<Recv<T>, ProtocolError> {
        loop {
            let message = match self.socket.read() {
                Ok(message) => message,
                Err(tungstenite::Error::Io(error))
                    if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) =>
                {
                    return Ok(Recv::Idle);
                }
                Err(error) => return Err(map_ws_error(error)),
            };
            self.heard = true;
            return match message {
                tungstenite::Message::Text(text) => self.encoding.decode(text.as_bytes()).map(Recv::Message),
                tungstenite::Message::Binary(bytes) => self.encoding.decode(&bytes).map(Recv::Message),
                tungstenite::Message::Close(_) => Err(ProtocolError::Closed),
                _ => continue,
            };
        }
    }

    /// Whether anything at all came from the other end since this was last
    /// asked — a message, or only its WebSocket's pong: the other end is
    /// there.
    pub fn take_heard(&mut self) -> bool {
        std::mem::take(&mut self.heard)
    }

    /// The next message, waiting through any number of read timeouts.
    pub fn recv_message<T: DeserializeOwned>(&mut self) -> Result<T, ProtocolError> {
        loop {
            if let Recv::Message(message) = self.recv()? {
                return Ok(message);
            }
        }
    }

    pub fn get_mut(&mut self) -> &mut S {
        self.socket.get_mut()
    }

    /// Says goodbye before the socket is dropped: the close frame is what
    /// keeps the other side from logging a reset. Whether it got there is
    /// of no interest to a side that is leaving anyway.
    pub fn close(&mut self) {
        let _ = self.socket.close(None);
        let _ = self.socket.flush();
    }
}

#[cfg(feature = "framing")]
impl<S: Transport> Framed<S> {
    /// From here on neither a read nor a write waits: a read with nothing
    /// there is `Idle`, a write the socket has no room for is finished by
    /// `flush` later. What a connection's loop runs on. Not a short read
    /// timeout instead: the kernel counts `SO_RCVTIMEO` in jiffies, so a
    /// timeout of 1 ms — or of 1 µs — blocks for one to three, and a screen
    /// or a keystroke that is ready meanwhile waits for it (measured in
    /// research/perf: a third of every echo went there).
    pub fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
        self.socket.get_ref().set_nonblocking(nonblocking)
    }

    pub fn raw_socket(&self) -> RawSocket {
        self.socket.get_ref().raw_socket()
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.socket.get_ref().set_read_timeout(timeout)
    }

    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.socket.get_ref().set_write_timeout(timeout)
    }
}

#[cfg(feature = "framing")]
fn map_ws_error(error: tungstenite::Error) -> ProtocolError {
    match error {
        tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed => ProtocolError::Closed,
        tungstenite::Error::Io(error) => ProtocolError::Io(error),
        other => ProtocolError::WebSocket(other),
    }
}
