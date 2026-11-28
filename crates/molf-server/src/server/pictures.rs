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

use molf_proto::{CallError, CallResult, ImageFormat, SessionId};
use molf_session::PixelFormat;

use super::Connection;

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

impl Connection {
    /// Whether this client is on another machine than the daemon: over
    /// the network, or a window that said its connection is carried here.
    fn afar(&self) -> bool {
        self.peer.is_some() || self.afar
    }

    /// `None` when the PNG is still to be made: the answer is its maker's.
    pub(super) fn image_begin(&mut self, id: u32, session: SessionId, image: u64) -> Option<CallResult> {
        let entry = match self.entry(session) {
            Ok(entry) => entry,
            Err(error) => return Some(CallResult::Error(error)),
        };
        if !self.afar() {
            return Some(match entry.picture(image) {
                Some(info) => {
                    let size = u64::from(info.width) * u64::from(info.height) * info.format.bytes_per_pixel() as u64;
                    CallResult::ImageBegun { width: info.width, height: info.height, format: raw(info.format), size }
                }
                None => CallResult::ImageGone,
            });
        }
        let outbox = self.outbox.clone();
        entry.picture_png(image, move |png| {
            let result = match png {
                Some(png) => CallResult::ImageBegun {
                    width: png.info.width,
                    height: png.info.height,
                    format: ImageFormat::Png,
                    size: png.bytes.len() as u64,
                },
                None => CallResult::ImageGone,
            };
            outbox.reply(id, result);
        });
        None
    }

    pub(super) fn image_chunk(&mut self, session: SessionId, image: u64, offset: u64, len: u32) -> CallResult {
        if len == 0 || len > MOST_PIECE {
            return CallResult::Error(CallError::failed("not a piece of a picture"));
        }
        let entry = match self.entry(session) {
            Ok(entry) => entry,
            Err(error) => return CallResult::Error(error),
        };
        let piece = if self.afar() {
            entry.picture_png_piece(image, offset, len)
        } else {
            entry.picture_piece(image, offset, len)
        };
        match piece {
            Some(data) => CallResult::ImageChunk { data },
            // Gone, or never such bytes in it: either way nothing to send,
            // and the next screen says what there is.
            None => CallResult::ImageGone,
        }
    }
}
