//! A picture for the agent (D361): what the person pasted, dropped or
//! picked in the chat's composer, from the moment it is attached until the
//! daemon has it on the agent's host (D364).
//!
//! Made ready once, off the main thread: its kind read, a kind the agent
//! cannot take — a TIFF, which a Mac's clipboard often holds for a copied
//! picture, a BMP — made a PNG, and a small copy drawn for its tile. Then it
//! goes to the daemon at once, while the person is still writing, in
//! pieces with a few in flight: the link may be 330 ms long, and one
//! twenty-megabyte message would hold every keystroke of the connection
//! behind it. What the agent is handed is the path the daemon answers
//! with, pasted where the picture stands in the message (D365).

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use gpui_kit::{Context, EventEmitter, Image, ImageFormat, SharedString};
use molf_proto::{Call, CallResult, SessionId, UPLOAD_MAX, UPLOAD_PIECE, Upload, WirePath};

use crate::{
    gui::{shell, table::HostId},
    t,
};

/// Pictures in one message at most: a handful of screenshots, not a folder
/// dropped by mistake.
pub const MOST: usize = 20;
/// Pieces on their way at once: a few keep a link far away busy, and the
/// connection's other messages wait behind one piece, not behind the file.
const IN_FLIGHT: usize = 4;
/// The tile's copy, in pixels on its longer side: sharp at twice the
/// tile's size, a few kilobytes whatever the picture.
const THUMB_PX: u32 = 192;

/// Names a picture across this window: its token in the text, its upload.
static SERIAL: AtomicU64 = AtomicU64::new(1);

/// Where a picture is on its way to the agent's host.
#[derive(Debug, Clone, PartialEq)]
pub enum Stage {
    /// Read, made small, perhaps made a PNG.
    Preparing,
    /// `sent` bytes of `size` answered by the daemon.
    Sending { sent: u64, size: u64 },
    /// On the session's host, at this path.
    Ready(WirePath),
    /// It will not get there: why, in the person's words.
    Failed(SharedString),
}

pub enum PictureEvent {
    /// Its stage or its tile changed.
    Moved,
}

/// The kinds a picture may be attached as: what the window can decode for
/// its tile. The agent takes four of them as they are; the rest go as PNG.
pub fn is_picture(bytes: &[u8]) -> bool {
    image::guess_format(bytes).is_ok_and(|format| format.reading_enabled())
}

/// Whether a file's name says it is a picture: what a paste of copied
/// files is taken for.
pub fn named_as_picture(path: &std::path::Path) -> bool {
    path.extension().and_then(|extension| extension.to_str()).is_some_and(|extension| {
        ["png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "heic", "heif", "avif"]
            .iter()
            .any(|kind| extension.eq_ignore_ascii_case(kind))
    })
}

pub struct Picture {
    host: HostId,
    session: SessionId,
    /// What the composer calls it: `Image #number`.
    pub number: u32,
    serial: u64,
    name: String,
    thumb: Option<Arc<Image>>,
    stage: Stage,
    /// What goes to the daemon, once made ready.
    bytes: Option<Arc<Vec<u8>>>,
    sending: Option<Sending>,
}

/// One try at sending the picture.
struct Sending {
    /// The daemon's name for this try: a try begun again is another file.
    upload: u64,
    /// Where the next piece starts.
    next: usize,
    in_flight: usize,
    /// How far the daemon has answered.
    answered: u64,
}

impl EventEmitter<PictureEvent> for Picture {}

impl Picture {
    /// A picture of `bytes`, made ready and sent to `host` for `session`'s
    /// agent from here on.
    pub fn new(
        host: HostId,
        session: SessionId,
        number: u32,
        name: String,
        bytes: Vec<u8>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.spawn(async move |this, cx| {
            let prepared = cx.background_executor().spawn(async move { prepare(bytes) }).await;
            let _ = this.update(cx, |this, cx| this.prepared(prepared, cx));
        })
        .detach();
        Self {
            host,
            session,
            number,
            serial: SERIAL.fetch_add(1, Ordering::Relaxed),
            name,
            thumb: None,
            stage: Stage::Preparing,
            bytes: None,
            sending: None,
        }
    }

    /// The id of its token in the composer's text.
    pub fn token(&self) -> SharedString {
        format!("picture-{}", self.serial).into()
    }

    pub fn thumb(&self) -> Option<Arc<Image>> {
        self.thumb.clone()
    }

    pub fn stage(&self) -> &Stage {
        &self.stage
    }

    /// A picture that failed on the way, sent again.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        if matches!(self.stage, Stage::Failed(_)) && self.bytes.is_some() {
            self.send(cx);
        }
    }

    fn prepared(&mut self, prepared: Result<Prepared, SharedString>, cx: &mut Context<Self>) {
        match prepared {
            Ok(Prepared { bytes, thumb }) => {
                self.thumb = thumb.map(Arc::new);
                self.bytes = Some(Arc::new(bytes));
                self.send(cx);
            }
            Err(why) => {
                self.stage = Stage::Failed(why);
                cx.emit(PictureEvent::Moved);
                cx.notify();
            }
        }
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let size = self.bytes.as_ref().map_or(0, |bytes| bytes.len() as u64);
        self.sending =
            Some(Sending { upload: SERIAL.fetch_add(1, Ordering::Relaxed), next: 0, in_flight: 0, answered: 0 });
        self.stage = Stage::Sending { sent: 0, size };
        self.pump(cx);
        cx.emit(PictureEvent::Moved);
        cx.notify();
    }

    /// Pieces out until `IN_FLIGHT` are on their way or none is left.
    fn pump(&mut self, cx: &mut Context<Self>) {
        let (Some(bytes), Some(sending)) = (self.bytes.clone(), self.sending.as_mut()) else { return };
        while sending.in_flight < IN_FLIGHT && sending.next < bytes.len() {
            let offset = sending.next;
            let end = (offset + UPLOAD_PIECE).min(bytes.len());
            sending.next = end;
            sending.in_flight += 1;
            let piece = Upload {
                session: self.session,
                upload: sending.upload,
                name: self.name.clone(),
                size: bytes.len() as u64,
                offset: offset as u64,
                bytes: bytes[offset..end].to_vec(),
            };
            let (host, upload, picture) = (self.host, sending.upload, cx.entity().downgrade());
            shell::later(cx, move |shell, _| {
                shell.request(host, Call::Upload(piece), move |_, result, cx| {
                    if let Some(picture) = picture.upgrade() {
                        picture.update(cx, |picture, cx| picture.answered(upload, end as u64, result, cx));
                    }
                });
            });
        }
    }

    fn answered(&mut self, upload: u64, end: u64, result: CallResult, cx: &mut Context<Self>) {
        // The answer to a try given up on: an error already ended it.
        let Some(sending) = self.sending.as_mut().filter(|sending| sending.upload == upload) else { return };
        sending.in_flight = sending.in_flight.saturating_sub(1);
        match result {
            CallResult::Ok => {
                sending.answered = sending.answered.max(end);
                let sent = sending.answered;
                let size = self.bytes.as_ref().map_or(0, |bytes| bytes.len() as u64);
                self.stage = Stage::Sending { sent, size };
                self.pump(cx);
            }
            CallResult::Uploaded { path } => {
                self.sending = None;
                self.stage = Stage::Ready(path);
            }
            CallResult::Error(error) => {
                tracing::warn!(picture = self.serial, "not uploaded: {error}");
                self.sending = None;
                self.stage = Stage::Failed(crate::errors::describe(&error).into());
            }
            other => {
                tracing::warn!(picture = self.serial, "an upload answered with {other:?}");
                self.sending = None;
                self.stage = Stage::Failed(t!("error-failed").into());
            }
        }
        cx.emit(PictureEvent::Moved);
        cx.notify();
    }
}

/// A picture made ready: what is sent, and its tile.
struct Prepared {
    bytes: Vec<u8>,
    thumb: Option<Image>,
}

/// Off the main thread: read, made small for its tile, and — a kind the
/// agent cannot take — made a PNG.
fn prepare(bytes: Vec<u8>) -> Result<Prepared, SharedString> {
    let not_a_picture = || SharedString::from(t!("chat-picture-unreadable"));
    let format = image::guess_format(&bytes).map_err(|_| not_a_picture())?;
    let decoded = image::load_from_memory_with_format(&bytes, format).map_err(|_| not_a_picture())?;
    // What Claude Code takes from a pasted path by its extension (D365).
    let bytes = match format {
        image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::Gif | image::ImageFormat::WebP => {
            bytes
        }
        _ => png(&decoded).ok_or_else(not_a_picture)?,
    };
    if bytes.len() as u64 > UPLOAD_MAX {
        return Err(t!("chat-picture-too-large", megabytes = (UPLOAD_MAX >> 20).to_string()).into());
    }
    let thumb = png(&decoded.thumbnail(THUMB_PX, THUMB_PX)).map(|thumb| Image::from_bytes(ImageFormat::Png, thumb));
    Ok(Prepared { bytes, thumb })
}

fn png(picture: &image::DynamicImage) -> Option<Vec<u8>> {
    let mut out = std::io::Cursor::new(Vec::new());
    // RGBA: a PNG of a 16-bit or a CMYK source is still one every reader
    // takes.
    picture.to_rgba8().write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture as small as one can be, in `format`.
    pub(crate) fn tiny(format: image::ImageFormat) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(3, 2).write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    #[test]
    fn a_kind_the_agent_takes_goes_as_it_is_and_another_as_a_png() {
        let png_bytes = tiny(image::ImageFormat::Png);
        let prepared = prepare(png_bytes.clone()).unwrap();
        assert_eq!(prepared.bytes, png_bytes);
        assert!(prepared.thumb.is_some());
        let tiff = tiny(image::ImageFormat::Tiff);
        let prepared = prepare(tiff).unwrap();
        assert_eq!(image::guess_format(&prepared.bytes).unwrap(), image::ImageFormat::Png);
        assert!(prepare(b"just some text".to_vec()).is_err());
        assert!(is_picture(&tiny(image::ImageFormat::Bmp)) && !is_picture(b"%PDF-1.7"));
        assert!(named_as_picture(std::path::Path::new("/a/Screenshot 1.PNG")));
        assert!(!named_as_picture(std::path::Path::new("/a/main.rs")));
    }
}
