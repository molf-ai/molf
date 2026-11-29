//! The pixels of a session's pictures (D363), asked for by whoever shows
//! its screen and does not hold them. Nothing is kept here of what a
//! client has: it asks, it is answered, and a client that asks again — on
//! a new connection, or having dropped the picture to make room — is
//! answered the same.
//!
//! On the daemon's own machine the answer is the engine's bytes as they
//! are. Further off — a window through `ssh`, a phone — it is PNG, whose
//! making is another thread's work (`crate::pictures`): the answer to
//! `ImageBegin` then comes through the outbox when it is made.
//!
//! "Gone" is said of a picture only when the engine has none such on the
//! screen on view. A client that hears it stops waiting for the picture,
//! and what it knows of the screen may be a frame behind what was just
//! asked of — a full-screen program that came and went between two of its
//! frames — so the connection that says "gone" then tells its showing of
//! that session its pictures anew (`Connection::run`): if the picture is
//! there after all, the set names it, and the client asks again. For that
//! to end, a set must name a picture only while an engine has it: a
//! session without one names none (`Entry::start_failed`).

use molf_proto::{CallError, CallResult, ImageFormat, SessionId};
use molf_session::PixelFormat;

use super::Connection;
use crate::pictures::Missing;

/// The most bytes one piece is answered with, whatever was asked: a piece
/// is what a keystroke cannot overtake (`pace::PIECE`), and a client of
/// this build asks for no more. Sixteen times that is still far from a
/// message's limit, and bounds what a made-up length costs.
const MOST_PIECE: u32 = 16 * molf_proto::pace::PIECE as u32;

fn raw(format: PixelFormat) -> ImageFormat {
    match format {
        PixelFormat::Rgb => ImageFormat::Rgb,
        PixelFormat::Rgba => ImageFormat::Rgba,
        PixelFormat::Gray => ImageFormat::Gray,
        PixelFormat::GrayAlpha => ImageFormat::GrayAlpha,
    }
}

fn missing(why: Missing) -> CallResult {
    match why {
        Missing::Gone => CallResult::ImageGone,
        Missing::Failed(why) => CallResult::Error(CallError::failed(why)),
    }
}

impl Connection {
    /// Whether this client is on another machine than the daemon: over
    /// the network, or a window that said its connection is carried here.
    fn afar(&self) -> bool {
        self.peer.is_some() || self.afar
    }

    /// `None` when the PNG is still to be made: the answer is its maker's.
    pub(super) fn image_begin(&mut self, id: u32, session: SessionId, image: u64) -> Option<CallResult> {
        self.picture_calls.insert(id, session);
        let entry = match self.entry(session) {
            Ok(entry) => entry,
            Err(error) => return Some(CallResult::Error(error)),
        };
        if !self.afar() {
            return Some(match entry.picture(image) {
                Ok(info) => {
                    let size = u64::from(info.width) * u64::from(info.height) * info.format.bytes_per_pixel() as u64;
                    CallResult::ImageBegun { width: info.width, height: info.height, format: raw(info.format), size }
                }
                Err(why) => missing(why),
            });
        }
        let outbox = self.outbox.clone();
        entry.picture_png((image, self.client), self.hub.encoders(), move |png| {
            let result = match png {
                Ok(png) => CallResult::ImageBegun {
                    width: png.info.width,
                    height: png.info.height,
                    format: ImageFormat::Png,
                    size: png.bytes.len() as u64,
                },
                Err(why) => missing(why),
            };
            outbox.reply(id, result);
        });
        None
    }

    /// `None` when the answer is another thread's: a PNG that is not kept
    /// any more is made again for the piece.
    pub(super) fn image_chunk(
        &mut self,
        id: u32,
        session: SessionId,
        image: u64,
        (offset, len): (u64, u32),
    ) -> Option<CallResult> {
        self.picture_calls.insert(id, session);
        if len == 0 || len > MOST_PIECE {
            return Some(CallResult::Error(CallError::failed("not a piece of a picture")));
        }
        let entry = match self.entry(session) {
            Ok(entry) => entry,
            Err(error) => return Some(CallResult::Error(error)),
        };
        let piece = |piece: Result<Vec<u8>, Missing>| match piece {
            Ok(data) => CallResult::ImageChunk { data },
            Err(why) => missing(why),
        };
        if !self.afar() {
            return Some(piece(entry.picture_piece(image, offset, len)));
        }
        let outbox = self.outbox.clone();
        let picture = (image, self.client);
        entry.picture_png_piece(picture, (offset, len), self.hub.encoders(), move |bytes| {
            outbox.reply(id, piece(bytes))
        });
        None
    }

    /// The client gave the picture up: what the daemon was to make of it
    /// for this client alone is not made (`Encoded::abandon`). Nothing to
    /// do for a client that takes the engine's own bytes — every piece of
    /// those is answered as it is asked.
    pub(super) fn image_cancel(&mut self, session: SessionId, image: u64) -> Result<(), CallError> {
        self.entry(session)?.picture_abandoned(Some(image), self.client);
        Ok(())
    }

    /// The connection is over: whatever it still waited for is nobody's.
    pub(super) fn pictures_abandoned(&mut self) {
        let sessions: std::collections::HashSet<SessionId> =
            self.picture_calls.drain().map(|(_, session)| session).collect();
        for session in sessions {
            if let Ok(entry) = self.hub.find(session) {
                entry.picture_abandoned(None, self.client);
            }
        }
    }
}
