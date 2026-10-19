//! The wire protocol between a molf client and the daemon that owns the
//! sessions — the messages, their encodings and the types they carry, and
//! nothing a client or the daemon does with them: the list, the order and
//! the replica of a screen are `molf-client`'s, the diff of a screen for one
//! client is the daemon's (D232).
//!
//! Two constraints shaped everything here, and they pull against each other:
//! the types must be checked by a compiler on both ends, and the bytes must be
//! cheap enough to send to a phone over a cellular link. A third — a daemon
//! that outlives a change of this crate still talking to the new client — is
//! not taken on in the first version: a peer of another protocol is refused,
//! not translated (see [`WIRE`]).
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
//! Control messages are encoded with their field names, in both encodings:
//! a capture reads as what it is, and an optional field costs nothing when
//! absent. Screen updates are the hot path, so they are positional tuples: no
//! field names on the wire.

pub mod accounts;
pub mod chat;
pub mod conversation;
pub mod error;
pub mod file;
pub mod git;
pub mod input;
pub mod integrations;
pub mod messages;
pub mod net;
pub mod path;
pub mod proxy;
pub mod screen;
pub mod session;
pub mod settings;
pub mod upload;

pub mod tray;
pub mod wire;
pub mod worktree;

pub use accounts::*;
pub use chat::*;
pub use conversation::*;
pub use error::*;
pub use file::*;
pub use git::*;
pub use input::*;
pub use integrations::*;
pub use messages::*;
pub use net::*;
pub use path::WirePath;
pub use proxy::ProxyStatus;
pub use screen::*;
pub use session::*;
pub use settings::*;
pub use upload::*;

pub use tray::*;
pub use wire::{Encoding, ProtocolError};
#[cfg(feature = "framing")]
pub use wire::{Framed, RawSocket, Recv, Transport};
pub use worktree::{
    MadeWorktree, NewWorktree, RemoveWorktree, RemovedWorktree, RepoFacts, RepoWorktrees, Upstream, Worktree,
    WorktreeBases, WorktreeFacts, WorktreeFailure, WorktreeState,
};

/// The first version has no protocol versioning: nothing is kept so that a
/// peer of another protocol can still read the stream. The number stays in
/// the subprotocol only because the handshake names one; it is not bumped
/// (D209). What tells two protocols apart is [`WIRE`].
pub const PROTOCOL: u32 = 1;

/// The protocol's fingerprint: a hash of this crate's sources, comments
/// aside (`build.rs`, D286). Two builds with the same one read each other's
/// stream; a window of last week's build keeps working with today's daemon
/// as long as nothing here changed.
pub const WIRE: &str = env!("MOLF_WIRE");

/// The WebSocket subprotocol string carrying version, fingerprint and
/// encoding together: `molf.1.<wire>.json`.
///
/// The handshake already exists and already negotiates this; inventing an
/// in-band hello just to pick an encoding would be a second handshake behind
/// the first one. A peer of another fingerprint is refused here, before a
/// message it could not read (D286).
pub fn subprotocol(encoding: Encoding) -> String {
    format!("molf.{PROTOCOL}.{WIRE}.{}", encoding.name())
}

/// Parses a subprotocol offered by a peer. `None` means "not ours, or a
/// protocol we cannot speak" — the caller refuses the connection and says so,
/// rather than guessing.
pub fn parse_subprotocol(s: &str) -> Option<(u32, Encoding)> {
    let rest = s.strip_prefix("molf.")?;
    let (version, rest) = rest.split_once('.')?;
    let (wire, encoding) = rest.split_once('.')?;
    let version: u32 = version.parse().ok()?;
    if version != PROTOCOL || wire != WIRE {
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
        assert_eq!(parse_subprotocol(&format!("molf.{}.{WIRE}.json", PROTOCOL + 1)), None);
        assert_eq!(parse_subprotocol(&format!("molf.1.{WIRE}.cbor")), None);
        // The form before D286, and a peer whose sources differ.
        assert_eq!(parse_subprotocol("molf.1.json"), None);
        assert_eq!(parse_subprotocol("molf.1.0000000000000000.json"), None);
    }
}
