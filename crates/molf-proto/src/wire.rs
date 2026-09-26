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

use std::{io, os::fd::RawFd, time::Duration};

use serde::{Serialize, de::DeserializeOwned};

/// What a connection runs over: a unix socket for the window, TCP under TLS
/// for the phone (MB5). The loop on either side needs three things of it
/// besides bytes — a descriptor to `poll` on, a switch to non-blocking for
/// draining what is there, and a read timeout for the handshake — and
/// nothing else, so the same loop serves both.
pub trait Transport: io::Read + io::Write + Send + 'static {
    fn raw_fd(&self) -> RawFd;
    fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()>;
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()>;
}

impl Transport for std::os::unix::net::UnixStream {
    fn raw_fd(&self) -> RawFd {
        std::os::fd::AsRawFd::as_raw_fd(self)
    }
    fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
        std::os::unix::net::UnixStream::set_nonblocking(self, nonblocking)
    }
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        std::os::unix::net::UnixStream::set_read_timeout(self, timeout)
    }
}

impl Transport for std::net::TcpStream {
    fn raw_fd(&self) -> RawFd {
        std::os::fd::AsRawFd::as_raw_fd(self)
    }
    fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
        std::net::TcpStream::set_nonblocking(self, nonblocking)
    }
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        std::net::TcpStream::set_read_timeout(self, timeout)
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
            // adding a field a breaking change and turns an old daemon into a
            // liar rather than an error. Field names cost bytes; the hot path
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
    Closed,
    /// The socket itself failed. Kept whole: its kind says what happened,
    /// which a string would only describe.
    Io(std::io::Error),
    /// The WebSocket broke its own rules: a malformed frame, a message over
    /// the limit.
    WebSocket(tungstenite::Error),
}

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProtocolError::Encode(m) => write!(f, "encode: {m}"),
            ProtocolError::Decode(m) => write!(f, "decode: {m}"),
            ProtocolError::Handshake(m) => write!(f, "handshake: {m}"),
            ProtocolError::Closed => write!(f, "connection closed"),
            ProtocolError::Io(error) => write!(f, "io: {error}"),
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

/// What a read found.
#[derive(Debug)]
pub enum Recv<T> {
    Message(T),
    /// Nothing complete is there yet (`try_recv`), or nothing arrived before
    /// the read timed out. Not an error: it is how a single-threaded
    /// connection loop hands the waiting back to `poll` without a second
    /// thread and without a lock over the socket.
    Idle,
}

/// A WebSocket carrying one of the two encodings.
///
/// Blocking, one thread per connection. A daemon holds a handful of clients,
/// not thousands, and an async runtime here would buy contention with the
/// pty reader threads rather than throughput.
pub struct Framed<S: std::io::Read + std::io::Write> {
    socket: tungstenite::WebSocket<S>,
    encoding: Encoding,
}

impl<S: std::io::Read + std::io::Write> Framed<S> {
    pub fn new(socket: tungstenite::WebSocket<S>, encoding: Encoding) -> Self {
        Self { socket, encoding }
    }

    pub fn encoding(&self) -> Encoding {
        self.encoding
    }

    pub fn send<T: Serialize>(&mut self, value: &T) -> Result<(), ProtocolError> {
        let bytes = self.encoding.encode(value)?;
        let message = if self.encoding.is_text() {
            tungstenite::Message::Text(
                String::from_utf8(bytes).map_err(|e| ProtocolError::Encode(e.to_string()))?.into(),
            )
        } else {
            tungstenite::Message::Binary(bytes.into())
        };
        self.socket.send(message).map_err(map_ws_error)
    }

    /// The next message, or `Idle` once the read times out. Pings and pongs
    /// are answered and skipped; a close is `Err(Closed)`.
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
            return match message {
                tungstenite::Message::Text(text) => self.encoding.decode(text.as_bytes()).map(Recv::Message),
                tungstenite::Message::Binary(bytes) => self.encoding.decode(&bytes).map(Recv::Message),
                tungstenite::Message::Close(_) => Err(ProtocolError::Closed),
                _ => continue,
            };
        }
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

impl<S: Transport> Framed<S> {
    /// The next message the socket already holds, or `Idle` at once.
    ///
    /// What a connection loop drains with after `poll` said "readable". Not
    /// a short read timeout: the kernel counts `SO_RCVTIMEO` in jiffies, so
    /// a timeout of 1 ms — or of 1 µs — blocks for one to three, and a
    /// screen or a keystroke that is ready meanwhile waits for it (measured
    /// in research/perf: a third of every echo went there). The socket is
    /// non-blocking only for the read; writes block as before.
    pub fn try_recv<T: DeserializeOwned>(&mut self) -> Result<Recv<T>, ProtocolError> {
        self.socket.get_ref().set_nonblocking(true)?;
        let received = self.recv();
        self.socket.get_ref().set_nonblocking(false)?;
        received
    }

    pub fn raw_fd(&self) -> RawFd {
        self.socket.get_ref().raw_fd()
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.socket.get_ref().set_read_timeout(timeout)
    }
}

fn map_ws_error(error: tungstenite::Error) -> ProtocolError {
    match error {
        tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed => ProtocolError::Closed,
        tungstenite::Error::Io(error) => ProtocolError::Io(error),
        other => ProtocolError::WebSocket(other),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{
        ServerMessage, SessionId, Update,
        screen::{ScreenTracker, Span, testing::screen},
    };

    /// Timing, not a check: what the window's connection thread pays per
    /// screen it reads. `cargo test -p molf-proto --release -- --ignored
    /// --nocapture bench_decode`.
    #[test]
    #[ignore]
    fn bench_decode_of_a_whole_screen() {
        let mut picture = screen(&[""; 40]);
        picture.cols = 120;
        picture.rows = (0..40)
            .map(|n| {
                (0..12)
                    .map(|w| Span { text: format!("w{n:05}x{w:03} "), fg: Some(w as u32), ..Span::default() })
                    .collect()
            })
            .collect();
        let delta = ScreenTracker::new().delta(SessionId(1), 1, &Arc::new(picture)).unwrap();
        let message = ServerMessage::Update(Update::Screen { delta });
        for encoding in [Encoding::MessagePack, Encoding::Json] {
            let bytes = encoding.encode(&message).unwrap();
            let runs = 5000;
            let started = std::time::Instant::now();
            for _ in 0..runs {
                std::hint::black_box(encoding.decode::<ServerMessage>(&bytes).unwrap());
            }
            eprintln!(
                "{} decode of a 120x40 screen ({} bytes): {:?} each",
                encoding.name(),
                bytes.len(),
                started.elapsed() / runs
            );
        }
    }
}
