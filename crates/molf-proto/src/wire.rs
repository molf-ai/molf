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

use serde::{Serialize, de::DeserializeOwned};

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
            Encoding::Json => {
                serde_json::from_slice(bytes).map_err(|e| ProtocolError::Decode(e.to_string()))
            }
            Encoding::MessagePack => {
                rmp_serde::from_slice(bytes).map_err(|e| ProtocolError::Decode(e.to_string()))
            }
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
    /// The read timed out with no frame ready. Not an error: it is how a
    /// single-threaded connection loop gets its tick without a second thread
    /// and without a lock over the socket.
    WouldBlock,
    Io(String),
}

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProtocolError::Encode(m) => write!(f, "encode: {m}"),
            ProtocolError::Decode(m) => write!(f, "decode: {m}"),
            ProtocolError::Handshake(m) => write!(f, "handshake: {m}"),
            ProtocolError::Closed => write!(f, "connection closed"),
            ProtocolError::WouldBlock => write!(f, "no frame ready"),
            ProtocolError::Io(m) => write!(f, "io: {m}"),
        }
    }
}

impl std::error::Error for ProtocolError {}

/// A WebSocket carrying one of the two encodings.
///
/// Blocking, one thread per connection. A daemon holds a handful of clients,
/// not thousands, and an async runtime here would buy contention with the
/// pty reader threads rather than throughput.
pub struct Framed<S: std::io::Read + std::io::Write> {
    socket: tungstenite::WebSocket<S>,
    encoding: Encoding,
    /// Payload bytes in and out, before WebSocket framing and before any
    /// compression. Here rather than in a wrapper because the question the
    /// measurements ask is "how big is the protocol", not "how big is the
    /// socket traffic".
    pub sent: u64,
    pub received: u64,
}

impl<S: std::io::Read + std::io::Write> Framed<S> {
    pub fn new(socket: tungstenite::WebSocket<S>, encoding: Encoding) -> Self {
        Self { socket, encoding, sent: 0, received: 0 }
    }

    pub fn encoding(&self) -> Encoding {
        self.encoding
    }

    pub fn send<T: Serialize>(&mut self, value: &T) -> Result<(), ProtocolError> {
        let bytes = self.encoding.encode(value)?;
        self.sent += bytes.len() as u64;
        let message = if self.encoding.is_text() {
            tungstenite::Message::Text(
                String::from_utf8(bytes).map_err(|e| ProtocolError::Encode(e.to_string()))?.into(),
            )
        } else {
            tungstenite::Message::Binary(bytes.into())
        };
        self.socket.send(message).map_err(map_ws_error)
    }

    /// `Ok(None)` for a frame that carries no message — a ping, a pong, or a
    /// close the caller has already been told about by `Err(Closed)`.
    pub fn recv<T: DeserializeOwned>(&mut self) -> Result<Option<T>, ProtocolError> {
        loop {
            let message = self.socket.read().map_err(map_ws_error)?;
            return match message {
                tungstenite::Message::Text(text) => {
                    self.received += text.len() as u64;
                    self.encoding.decode(text.as_bytes()).map(Some)
                }
                tungstenite::Message::Binary(bytes) => {
                    self.received += bytes.len() as u64;
                    self.encoding.decode(&bytes).map(Some)
                }
                tungstenite::Message::Close(_) => Err(ProtocolError::Closed),
                _ => continue,
            };
        }
    }

    pub fn get_mut(&mut self) -> &mut S {
        self.socket.get_mut()
    }
}

fn map_ws_error(error: tungstenite::Error) -> ProtocolError {
    match error {
        tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed => {
            ProtocolError::Closed
        }
        tungstenite::Error::Io(e)
            if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) =>
        {
            ProtocolError::WouldBlock
        }
        tungstenite::Error::Io(e) => ProtocolError::Io(e.to_string()),
        other => ProtocolError::Io(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::*;

    fn sample() -> ServerMessage {
        ServerMessage::Reply(Reply {
            id: 7,
            result: CallResult::Sessions {
                sessions: vec![SessionInfo {
                    id: SessionId(3),
                    name: "build".into(),
                    cwd: "/home/user/project".into(),
                    title: "zsh".into(),
                    cols: 120,
                    rows: 40,
                    alive: true,
                    foreground: Some("claude".into()),
                    foreground_cwd: None,
                    scrollback: Default::default(),
                    bytes: 4096,
                }],
            },
        })
    }

    #[test]
    fn both_encodings_carry_the_same_values() {
        for encoding in [Encoding::Json, Encoding::MessagePack] {
            let bytes = encoding.encode(&sample()).unwrap();
            let back: ServerMessage = encoding.decode(&bytes).unwrap();
            let ServerMessage::Reply(reply) = back else { panic!("shape changed") };
            let CallResult::Sessions { sessions } = reply.result else { panic!("shape changed") };
            assert_eq!(sessions[0].name, "build");
            assert_eq!(sessions[0].foreground.as_deref(), Some("claude"));
        }
    }

    /// The property the whole versioning scheme rests on. If this test ever
    /// fails, a running daemon stops being usable by a newer client, and the
    /// user is asked to kill an agent to install an update.
    #[test]
    fn a_message_from_a_newer_peer_is_ignored_rather_than_fatal() {
        for encoding in [Encoding::Json, Encoding::MessagePack] {
            // A call this build has never heard of.
            let future = serde_json::json!({ "t": "request", "id": 1, "call": { "call": "teleport", "where": "mars" } });
            let bytes = encoding.encode(&future).unwrap();
            let decoded: ClientMessage = encoding.decode(&bytes).unwrap();
            let ClientMessage::Request(request) = decoded else {
                panic!("the envelope must still parse: {encoding:?}")
            };
            assert!(matches!(request.call, Call::Unknown));

            // A message kind this build has never heard of.
            let alien = serde_json::json!({ "t": "telemetry", "payload": [1, 2, 3] });
            let bytes = encoding.encode(&alien).unwrap();
            let decoded: ClientMessage = encoding.decode(&bytes).unwrap();
            assert!(matches!(decoded, ClientMessage::Unknown));
        }
    }

    /// The other half: a field added by a newer peer must not break an older
    /// one, and a field an older peer omits must not break a newer one.
    #[test]
    fn added_and_missing_fields_both_survive() {
        for encoding in [Encoding::Json, Encoding::MessagePack] {
            let with_extra = serde_json::json!({
                "protocol": 1, "daemon": "molfd/0.1", "capabilities": ["session.spawn"],
                "uptime_secs": 12, "tailnet_name": "something-we-add-later"
            });
            let bytes = encoding.encode(&with_extra).unwrap();
            let hello: ServerHello = encoding.decode(&bytes).unwrap();
            assert_eq!(hello.daemon, "molfd/0.1");

            let without = serde_json::json!({ "protocol": 1, "daemon": "old" });
            let bytes = encoding.encode(&without).unwrap();
            let hello: ServerHello = encoding.decode(&bytes).unwrap();
            assert_eq!(hello.uptime_secs, 0);
            assert!(hello.capabilities.is_empty());
        }
    }

    #[test]
    fn keystrokes_stay_a_byte_string_and_do_not_become_an_array_of_numbers() {
        let input = ClientMessage::Input(Input { session: SessionId(1), data: vec![0x1b; 64] });
        let packed = Encoding::MessagePack.encode(&input).unwrap();
        assert!(packed.len() < 64 * 2, "64 bytes of input took {} bytes", packed.len());
    }
}
