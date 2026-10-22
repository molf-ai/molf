//! Files a client hands to a session's program (D364): a picture pasted
//! into the chat on a Mac for an agent that runs on a server a network
//! away, which can only open what is on its own disk.
//!
//! A file goes in pieces, each a call of its own: one message of twenty
//! megabytes would hold every keystroke and screen of the connection
//! behind it for as long as the link takes to carry it, and a WebSocket
//! frame that big is past what either side reads. The daemon writes the
//! pieces where they say they go and answers the last with the file's path
//! on its host; `Submit` then pastes that path where the message names it
//! (`Attachment`).

use serde::{Deserialize, Serialize};

use crate::{SessionId, WirePath};

/// The most a file may hold: what Claude Code takes of a picture is far
/// less, and anything bigger is a mistake, not a screenshot.
pub const UPLOAD_MAX: u64 = 20 * 1024 * 1024;

/// The biggest piece a client sends: on a fast link, four of them keep a
/// link 330 ms away busy. On a slow uplink a client sends smaller ones,
/// about a second of its pace on their way (D458), so that the
/// connection's other messages do not wait behind them.
pub const UPLOAD_PIECE: usize = 256 * 1024;

/// The largest piece the daemon takes: a client may send fewer, bigger
/// ones on a link that is close.
pub const UPLOAD_PIECE_MAX: usize = 1024 * 1024;

/// One piece of a file for `session`'s program.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Upload {
    pub session: SessionId,
    /// Names the file among this connection's uploads: the client's own
    /// number, the same in each of its pieces.
    pub upload: u64,
    /// What the file was called where it came from (`Screenshot.png`): the
    /// daemon keeps the kind, never the name.
    pub name: String,
    /// The whole file's size, said in every piece.
    pub size: u64,
    /// Where `bytes` go in the file. Pieces come in order, each where the
    /// one before it ended: the connection keeps them in order, so a gap is
    /// a client's mistake.
    pub offset: u64,
    #[serde(with = "serde_bytes")]
    pub bytes: Vec<u8>,
}

/// A file pasted into a submitted message (D365): its path on the
/// session's host — an `Upload`'s answer — pasted on its own just before
/// the byte `at` of the message's text, where the person put it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub at: u32,
    pub path: WirePath,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Call, CallResult, Encoding};

    #[test]
    fn a_piece_carries_its_bytes_as_bytes() {
        let call = Call::Upload(Upload {
            session: SessionId(3),
            upload: 1,
            name: "Screenshot.png".into(),
            size: 4,
            offset: 0,
            bytes: vec![0x89, b'P', b'N', b'G'],
        });
        let packed = Encoding::MessagePack.encode(&call).unwrap();
        // Bytes, not an array of numbers: four of them cost five bytes.
        assert!(packed.windows(5).any(|w| w == [0xc4, 4, 0x89, b'P', b'N']), "{packed:?}");
        for encoding in [Encoding::Json, Encoding::MessagePack] {
            let Call::Upload(back) = encoding.decode::<Call>(&encoding.encode(&call).unwrap()).unwrap() else {
                panic!("another call")
            };
            assert_eq!(back.bytes, [0x89, b'P', b'N', b'G']);
        }
    }

    #[test]
    fn a_submit_without_attachments_is_as_it_was() {
        let call = Call::Submit { session: SessionId(1), incarnation: 2, text: "hi".into(), attachments: Vec::new() };
        assert_eq!(
            serde_json::to_string(&call).unwrap(),
            r#"{"call":"submit","session":1,"incarnation":2,"text":"hi"}"#
        );
        let with: Call = serde_json::from_str(
            r#"{"call":"submit","session":1,"incarnation":2,"text":"see  now","attachments":[{"at":4,"path":"/r/1.png"}]}"#,
        )
        .unwrap();
        let Call::Submit { attachments, .. } = with else { panic!("another call") };
        assert_eq!(attachments, [Attachment { at: 4, path: WirePath::from("/r/1.png") }]);
        let answer = CallResult::Uploaded { path: WirePath::from("/r/1.png") };
        let back: CallResult = serde_json::from_str(&serde_json::to_string(&answer).unwrap()).unwrap();
        assert!(matches!(back, CallResult::Uploaded { path } if path == WirePath::from("/r/1.png")));
    }
}
