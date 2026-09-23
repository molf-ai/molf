//! The wire protocol between a molf client and the daemon that owns the
//! sessions.
//!
//! Three constraints shaped everything here, and they pull against each other:
//! the types must be checked by a compiler on both ends, the bytes must be
//! cheap enough to send to a phone over a cellular link, and a daemon that
//! outlives an app update must still talk to the new client.
//!
//! ## Why not protobuf
//!
//! Zed pays for a schema language and a code generator because its protocol is
//! seventeen files and five thousand lines against a server it does not ship
//! with the client. Ours is one crate of Rust types. Putting protoc-shaped
//! tooling into the build to describe forty messages buys field numbers we can
//! get from discipline, and costs a second source of truth in a second
//! language. The measurement that would overturn this is in
//! `measurements.md`: on our own traffic the gap between formats is smaller
//! than the gap between sending rows and sending bytes.
//!
//! ## Two encodings, one set of types
//!
//! The same `serde` types go out as JSON or as MessagePack; the client picks
//! at the handshake and the choice never changes for the life of the
//! connection. JSON is what a person reads in a capture and what a browser
//! parses with no library at all. MessagePack is what a desktop client asks
//! for. Nothing about the messages differs between them, which is the point:
//! one type system, two spellings.
//!
//! ## Where field names go and where they do not
//!
//! Control messages are encoded with their field names, in both encodings.
//! That is what makes an added field harmless and a daemon older than its
//! client still useful. Screen updates are the hot path and their shape does
//! not evolve casually, so they are positional tuples: no field names on the
//! wire, and a change to them is a change of protocol version.

pub mod error;
pub mod input;
pub mod messages;
pub mod path;
pub mod screen;
pub mod session;
pub mod wire;

pub use error::*;
pub use input::*;
pub use messages::*;
pub use path::WirePath;
pub use screen::*;
pub use session::*;
pub use wire::{Encoding, Framed, ProtocolError};

/// Bumped only when an old peer can no longer make sense of the stream at all.
/// Everything smaller than that is a capability, see [`CAPABILITIES`].
pub const PROTOCOL: u32 = 1;

/// What this build can do, by name.
///
/// The version number answers "can we talk"; this list answers "what can we
/// talk about". orca learned the difference the expensive way: their daemon
/// protocol reached version 36 and grew a named constant per feature anyway,
/// because a daemon survives the app that spawned it and a single number
/// cannot say "this old one still handles everything except one new call".
/// A peer uses a capability only if the other side named it.
pub const CAPABILITIES: &[&str] = &[
    "connection.stats",
    "session.spawn",
    "session.attach",
    "session.input",
    "session.resize",
    "session.kill",
    "session.restart",
    "session.reorder",
    // Moving the viewport through history. The history itself never crosses
    // the wire: what comes back is the screen the viewport now shows.
    "session.scroll",
    "session.search",
    "session.selection",
    "session.colors",
    "screen.delta",
    // A delta that says "the viewport moved up by n" instead of resending
    // every row. Optional because a client that ignores the field would draw
    // a wrong screen rather than a slow one.
    "screen.scroll",
    // OSC 8 addresses inside spans (T8). Sent only to a client that named it.
    "screen.links",
    // How a span's text lies on the grid, as the engine measured it (the
    // sixth element of a span). Without it a window can only count one
    // column per character, and draws every emoji sequence and every run of
    // CJK misplaced — but an older window refuses a sixth element outright,
    // which is worse, so it is sent only to a client that named it.
    "screen.cells",
    "sessions.list",
    "agent.events",
    "window.open",
    "daemon.shutdown",
];

/// The WebSocket subprotocol string carrying version and encoding together.
///
/// The handshake already exists and already negotiates this; inventing an
/// in-band hello just to pick an encoding would be a second handshake behind
/// the first one.
pub fn subprotocol(encoding: Encoding) -> String {
    format!("molf.{PROTOCOL}.{}", encoding.name())
}

/// Parses a subprotocol offered by a peer. `None` means "not ours, or a
/// version we cannot speak" — the caller refuses the connection and says so,
/// rather than guessing.
pub fn parse_subprotocol(s: &str) -> Option<(u32, Encoding)> {
    let rest = s.strip_prefix("molf.")?;
    let (version, encoding) = rest.split_once('.')?;
    let version: u32 = version.parse().ok()?;
    if version != PROTOCOL {
        return None;
    }
    Some((version, Encoding::from_name(encoding)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subprotocol_round_trips() {
        for encoding in [Encoding::Json, Encoding::MessagePack] {
            let s = subprotocol(encoding);
            assert_eq!(parse_subprotocol(&s), Some((PROTOCOL, encoding)));
        }
    }

    #[test]
    fn a_foreign_or_future_subprotocol_is_refused_not_guessed() {
        assert_eq!(parse_subprotocol("chat.1.json"), None);
        assert_eq!(parse_subprotocol(&format!("molf.{}.json", PROTOCOL + 1)), None);
        assert_eq!(parse_subprotocol("molf.1.cbor"), None);
    }
}
