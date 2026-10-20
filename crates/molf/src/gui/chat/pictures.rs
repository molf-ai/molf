//! A picture for the agent (D361): what the person pasted, dropped or
//! picked in the chat's composer, from the moment it is attached until the
//! daemon has it on the agent's host (D364).
//!
//! Made ready once, off the main thread: its kind read, a kind the agent
//! cannot take — a TIFF, which a Mac's clipboard often holds for a copied
//! picture, a BMP — made a PNG, and a small copy drawn for its tile. Then it
//! goes to the daemon at once, while the person is still writing
//! (`gui::upload`). What the agent is handed is the path the daemon answers
//! with, pasted where the picture stands in the message (D365).

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use gpui_kit::{Context, EventEmitter, Image, ImageFormat, SharedString, Task};
use molf_proto::{SessionId, UPLOAD_MAX, WirePath};

use crate::{
    gui::{table::HostId, upload},
    t,
};

/// Pictures in one message at most: a handful of screenshots, not a folder
/// dropped by mistake.
pub const MOST: usize = 20;
/// The tile's copy, in pixels on its longer side: sharp at twice the
/// tile's size, a few kilobytes whatever the picture.
const THUMB_PX: u32 = 192;

/// Names a picture across this window: its token in the text.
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
    /// The last try at sending it; a try begun again drops the one before,
    /// and the daemon makes another file of it.
    sending: Option<Task<()>>,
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
            Err(why) => self.moved(Stage::Failed(why), cx),
        }
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let Some(bytes) = self.bytes.clone() else { return };
        let size = bytes.len() as u64;
        let (host, session, name, serial) = (self.host, self.session, self.name.clone(), self.serial);
        self.sending = Some(cx.spawn(async move |this, cx| {
            let picture = this.clone();
            let sent = upload::send(host, session, name, bytes, cx, move |sent, cx| {
                let _ = picture.update(cx, |picture, cx| picture.moved(Stage::Sending { sent, size }, cx));
            })
            .await;
            let stage = match sent {
                Ok(path) => Stage::Ready(path),
                Err(error) => {
                    tracing::warn!(picture = serial, "not uploaded: {error}");
                    Stage::Failed(crate::errors::describe(&error).into())
                }
            };
            let _ = this.update(cx, |picture, cx| picture.moved(stage, cx));
        }));
        self.moved(Stage::Sending { sent: 0, size }, cx);
    }

    fn moved(&mut self, stage: Stage, cx: &mut Context<Self>) {
        self.stage = stage;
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
    let bytes = if agent_takes(format) { bytes } else { png(&decoded).ok_or_else(not_a_picture)? };
    if bytes.len() as u64 > UPLOAD_MAX {
        return Err(t!("chat-picture-too-large", megabytes = (UPLOAD_MAX >> 20).to_string()).into());
    }
    let thumb = png(&decoded.thumbnail(THUMB_PX, THUMB_PX)).map(|thumb| Image::from_bytes(ImageFormat::Png, thumb));
    Ok(Prepared { bytes, thumb })
}

/// What Claude Code takes from a pasted path by its extension (D365).
fn agent_takes(format: image::ImageFormat) -> bool {
    matches!(
        format,
        image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::Gif | image::ImageFormat::WebP
    )
}

/// A picture's bytes as the agent is handed them, with no tile to draw: as
/// they are for a kind it takes, made a PNG for another (D451). `None` for
/// bytes that are no picture the window can read. Slow for a big one made
/// a PNG: off the main thread.
pub fn for_agent(bytes: Vec<u8>) -> Option<Vec<u8>> {
    let format = image::guess_format(&bytes).ok()?;
    if agent_takes(format) {
        return Some(bytes);
    }
    png(&image::load_from_memory_with_format(&bytes, format).ok()?)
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
        assert_eq!(for_agent(png_bytes.clone()), Some(png_bytes), "with no tile, a PNG as it is");
        let made = for_agent(tiny(image::ImageFormat::Bmp)).unwrap();
        assert_eq!(image::guess_format(&made).unwrap(), image::ImageFormat::Png);
        assert_eq!(for_agent(b"%PDF-1.7".to_vec()), None);
        assert!(is_picture(&tiny(image::ImageFormat::Bmp)) && !is_picture(b"%PDF-1.7"));
        assert!(named_as_picture(std::path::Path::new("/a/Screenshot 1.PNG")));
        assert!(!named_as_picture(std::path::Path::new("/a/main.rs")));
    }
}
