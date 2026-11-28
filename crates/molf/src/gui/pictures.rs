//! The pictures of the terminals this process shows (T16, D363): asked of
//! the daemons, made into what GPUI draws, kept, and let go.
//!
//! The rules — what to ask for, in which order, how much at a time, what
//! to keep — are `molf_client::images::ImageStore`'s, the same as a
//! phone's. Here is what makes them happen in a window: the terminal views
//! say which pictures their screens name, the calls go down each host's
//! link, and a picture that came whole is turned into a `RenderImage` off
//! the thread that draws. One store for the whole process: a session
//! shown in two windows asks for its picture once, and the budget is the
//! person's, not a window's.
//!
//! A texture is let go here and nowhere else: GPUI keeps an image in a
//! window's atlas until it is told to drop it, whoever still holds the
//! `RenderImage`.

use std::{collections::HashMap, sync::Arc};

use gpui_kit::{Context, RenderImage};
use molf_client::images::{Fetched, ImageStore, Look, Wanted};
use molf_proto::{ImageFormat, Stream};

use super::{
    shell::Shell,
    table::{HostId, wire},
    terminal::picture_edge as EDGE,
};

/// The longest side of a picture this window draws. An atlas texture is no
/// larger than the graphics device allows, and 8192 is what every one of
/// them allows (WebGPU's floor; Metal and Direct3D give twice that) — the
/// picture with its edge around it. A picture past it is not scaled down
/// behind the program's back: its frame stands empty.
const MOST_SIDE: u32 = 8192 - 2 * EDGE;

pub struct Pictures {
    store: ImageStore<HostId, Arc<RenderImage>>,
    /// The start of its daemon each host's pictures are of
    /// (`ServerHello::run`): a key means the same picture only within one.
    runs: HashMap<HostId, String>,
}

impl Pictures {
    /// `cache_mb` is `terminal.images_cache_mb`.
    pub fn new(cache_mb: u32) -> Self {
        Self { store: ImageStore::new(budget(cache_mb)), runs: HashMap::new() }
    }
}

fn budget(cache_mb: u32) -> usize {
    cache_mb as usize * 1024 * 1024
}

/// Why a picture that came cannot be drawn.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Unshowable {
    /// Larger than a texture may be.
    TooLarge { width: u32, height: u32 },
    /// The bytes are not the picture they were said to be.
    NotAPicture,
}

/// The pixels as GPUI wants them — blue, green, red, alpha, the alpha
/// straight — from any of the ways a picture comes: the engine's own four
/// layouts from a daemon on this machine, PNG from one further off.
pub(crate) fn bgra(fetched: &Fetched) -> Result<(u32, u32, Vec<u8>), Unshowable> {
    let (width, height) = (fetched.width, fetched.height);
    if width > MOST_SIDE || height > MOST_SIDE {
        return Err(Unshowable::TooLarge { width, height });
    }
    let pixels = width as usize * height as usize;
    let decoded;
    let (format, bytes) = match fetched.format {
        ImageFormat::Png => {
            let mut decoder = png::Decoder::new(std::io::Cursor::new(&fetched.bytes));
            // Eight bits a channel and always an alpha, as the daemon's own
            // decoder asks: RGBA or grey with alpha is what is left.
            decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
            let mut reader = decoder.read_info().map_err(|_| Unshowable::NotAPicture)?;
            let format = match reader.output_color_type() {
                (png::ColorType::Rgba, png::BitDepth::Eight) => ImageFormat::Rgba,
                (png::ColorType::GrayscaleAlpha, png::BitDepth::Eight) => ImageFormat::GrayAlpha,
                _ => return Err(Unshowable::NotAPicture),
            };
            // The file's own word on its size is what is allocated by, so
            // it has to be the size the daemon said.
            if reader.info().size() != (width, height) {
                return Err(Unshowable::NotAPicture);
            }
            let mut out = vec![0; reader.output_buffer_size().ok_or(Unshowable::NotAPicture)?];
            reader.next_frame(&mut out).map_err(|_| Unshowable::NotAPicture)?;
            decoded = out;
            (format, decoded.as_slice())
        }
        raw => (raw, fetched.bytes.as_slice()),
    };
    let each = format.bytes_per_pixel().ok_or(Unshowable::NotAPicture)?;
    if bytes.len() != pixels * each {
        return Err(Unshowable::NotAPicture);
    }
    let mut out = Vec::with_capacity(pixels * 4);
    for pixel in bytes.chunks_exact(each) {
        out.extend_from_slice(&match *pixel {
            [red, green, blue] => [blue, green, red, 255],
            [red, green, blue, alpha] => [blue, green, red, alpha],
            [grey] => [grey, grey, grey, 255],
            [grey, alpha] => [grey, grey, grey, alpha],
            _ => unreachable!("a pixel is one to four bytes"),
        });
    }
    Ok((width, height, out))
}

/// The pixels with their own edge repeated `EDGE` pixels around them
/// (`picture::EDGE` says why): `width + 2 * EDGE` by `height + 2 * EDGE`.
fn with_edge(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
    let (width, height, edge) = (width as usize, height as usize, EDGE as usize);
    let mut out = Vec::with_capacity((width + 2 * edge) * (height + 2 * edge) * 4);
    let rows = (0..edge).map(|_| 0).chain(0..height).chain((0..edge).map(|_| height - 1));
    for row in rows {
        let line = &pixels[row * width * 4..(row + 1) * width * 4];
        for _ in 0..edge {
            out.extend_from_slice(&line[..4]);
        }
        out.extend_from_slice(line);
        for _ in 0..edge {
            out.extend_from_slice(&line[line.len() - 4..]);
        }
    }
    out
}

/// What GPUI draws, and what it costs to keep: its pixels, which the
/// atlas holds a copy of.
fn render_image(fetched: &Fetched) -> Result<(Arc<RenderImage>, usize), Unshowable> {
    let (width, height, pixels) = bgra(fetched)?;
    if width == 0 || height == 0 {
        return Err(Unshowable::NotAPicture);
    }
    let pixels = with_edge(width, height, &pixels);
    let cost = pixels.len();
    let buffer =
        image::RgbaImage::from_raw(width + 2 * EDGE, height + 2 * EDGE, pixels).ok_or(Unshowable::NotAPicture)?;
    Ok((Arc::new(RenderImage::new([image::Frame::new(buffer)])), cost))
}

impl Shell {
    /// What there is to draw of picture `image` of `host`.
    pub fn picture(&self, host: HostId, image: u64) -> Look<'_, Arc<RenderImage>> {
        self.pictures.store.get(host, image)
    }

    /// The screens on view name other pictures than they did: a view said
    /// so, or one went. Everything every view names now is told to the
    /// store anew — it is what the store's "named no more" means.
    pub(in crate::gui) fn pictures_named(&mut self, cx: &mut Context<Self>) {
        let wanted: Vec<Wanted<HostId>> = self
            .views
            .iter()
            .flat_map(|(key, (view, _))| {
                let (origin, session) = (key.host, wire(*key));
                view.read(cx).pictures().iter().map(move |&(image, rank)| Wanted { origin, session, image, rank })
            })
            .collect();
        // The executor's clock: the test's own in a test, where a wait is
        // a number the test moves.
        let given_up = self.pictures.store.show(wanted, cx.background_executor().now());
        for (host, image) in given_up {
            // Megabytes of requests not yet sent, for a picture nobody
            // looks at any more: over a slow link they would hold it for
            // seconds.
            if let Some(client) = self.links.get(&host).and_then(|link| link.driver.client().get()) {
                client.void(Stream::Image(image));
            }
        }
        self.pictures_go_on(cx);
    }

    /// Makes the calls the store wants made, hands what came whole to be
    /// made into pictures, and lets go of what the store let go of. Called
    /// after anything the store was told.
    fn pictures_go_on(&mut self, cx: &mut Context<Self>) {
        while let Some(ask) = self.pictures.store.ask() {
            let (host, tag) = (ask.origin, ask.tag);
            self.request(host, ask.call, move |shell, result, cx| {
                shell.pictures.store.answered(host, tag, result);
                shell.pictures_go_on(cx);
                shell.pictures_redraw(host, cx);
            });
        }
        for (host, image, fetched) in self.pictures.store.take_fetched() {
            cx.spawn(async move |shell, cx| {
                // A megabyte of pixels takes its time to reorder, and a
                // PNG more: not on the thread that draws.
                let made = cx.background_executor().spawn(async move { render_image(&fetched) }).await;
                let _ = shell.update(cx, |shell, cx| {
                    match made {
                        Ok((picture, cost)) => shell.pictures.store.hold(host, image, picture, cost),
                        Err(why) => {
                            tracing::warn!(host, image, "a picture cannot be shown: {why:?}");
                            shell.pictures.store.unusable(host, image);
                        }
                    }
                    shell.pictures_go_on(cx);
                    shell.pictures_redraw(host, cx);
                });
            })
            .detach();
        }
        for picture in self.pictures.store.take_dropped() {
            // From every window's atlas: nothing else frees the texture.
            // No window is being updated here — the shell is only ever
            // reached outside one (`shell::later`, a link's news).
            cx.drop_image(picture, None);
        }
    }

    /// Something of `host`'s pictures changed: its terminals on view draw
    /// again.
    fn pictures_redraw(&self, host: HostId, cx: &mut Context<Self>) {
        for (_, (view, _)) in self.views.iter().filter(|(key, _)| key.host == host) {
            if !view.read(cx).pictures().is_empty() {
                view.update(cx, |_, cx| cx.notify());
            }
        }
    }

    /// `host` is connected, to the start of its daemon that calls itself
    /// `run` — `None` from a daemon that says none. Another start than the
    /// pictures held are of means other pictures under the same keys.
    pub(in crate::gui) fn pictures_connected(&mut self, host: HostId, run: Option<String>, cx: &mut Context<Self>) {
        let same = run.is_some() && self.pictures.runs.get(&host) == run.as_ref();
        if !same {
            self.pictures.store.forget(host);
        }
        match run {
            Some(run) => self.pictures.runs.insert(host, run),
            None => self.pictures.runs.remove(&host),
        };
        self.pictures_go_on(cx);
    }

    /// The connection to `host` is gone: what was on its way is asked for
    /// again over the next one; what is held is drawn meanwhile.
    pub(in crate::gui) fn pictures_interrupted(&mut self, host: HostId) {
        self.pictures.store.interrupted(host);
    }

    /// `host` is out of the window, and its pictures with it.
    pub(in crate::gui) fn pictures_forget(&mut self, host: HostId, cx: &mut Context<Self>) {
        self.pictures.runs.remove(&host);
        self.pictures.store.forget(host);
        self.pictures_named(cx);
    }

    /// `terminal.images_cache_mb` as the file says it now.
    pub(in crate::gui) fn pictures_budget(&mut self, cx: &mut Context<Self>) {
        self.pictures.store.set_budget(budget(self.settings().terminal.images_cache_mb));
        self.pictures_go_on(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fetched(width: u32, height: u32, format: ImageFormat, bytes: &[u8]) -> Fetched {
        Fetched { width, height, format, bytes: bytes.to_vec() }
    }

    fn png(width: u32, height: u32, color: png::ColorType, pixels: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(color);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().unwrap().write_image_data(pixels).unwrap();
        out
    }

    /// Every layout the engine keeps, as GPUI wants it: blue first, and an
    /// alpha where the picture has none.
    #[test]
    fn every_layout_becomes_bgra() {
        let pixels = |format, bytes: &[u8]| bgra(&fetched(2, 1, format, bytes)).map(|(_, _, pixels)| pixels);
        assert_eq!(pixels(ImageFormat::Rgb, &[1, 2, 3, 4, 5, 6]), Ok(vec![3, 2, 1, 255, 6, 5, 4, 255]));
        assert_eq!(pixels(ImageFormat::Rgba, &[1, 2, 3, 9, 4, 5, 6, 0]), Ok(vec![3, 2, 1, 9, 6, 5, 4, 0]));
        assert_eq!(pixels(ImageFormat::Gray, &[7, 8]), Ok(vec![7, 7, 7, 255, 8, 8, 8, 255]));
        assert_eq!(pixels(ImageFormat::GrayAlpha, &[7, 1, 8, 2]), Ok(vec![7, 7, 7, 1, 8, 8, 8, 2]));
    }

    /// PNG, as a daemon further off sends it, in whichever layout the
    /// picture was kept: the same pixels as the raw bytes would have been.
    #[test]
    fn png_becomes_the_same_pixels() {
        let rgb = png(2, 1, png::ColorType::Rgb, &[1, 2, 3, 4, 5, 6]);
        assert_eq!(bgra(&fetched(2, 1, ImageFormat::Png, &rgb)), Ok((2, 1, vec![3, 2, 1, 255, 6, 5, 4, 255])));
        let rgba = png(1, 2, png::ColorType::Rgba, &[1, 2, 3, 9, 4, 5, 6, 0]);
        assert_eq!(bgra(&fetched(1, 2, ImageFormat::Png, &rgba)), Ok((1, 2, vec![3, 2, 1, 9, 6, 5, 4, 0])));
        let grey = png(2, 1, png::ColorType::Grayscale, &[7, 8]);
        assert_eq!(bgra(&fetched(2, 1, ImageFormat::Png, &grey)), Ok((2, 1, vec![7, 7, 7, 255, 8, 8, 8, 255])));
    }

    /// What cannot be a picture is said so, not drawn as noise: bytes that
    /// are not its pixels, a PNG that is none or is of another size than
    /// was said, and a side no texture has.
    #[test]
    fn what_is_no_picture_is_refused() {
        assert_eq!(bgra(&fetched(2, 2, ImageFormat::Rgba, &[0; 15])), Err(Unshowable::NotAPicture));
        assert_eq!(bgra(&fetched(2, 1, ImageFormat::Png, b"not a png")), Err(Unshowable::NotAPicture));
        let other = png(3, 1, png::ColorType::Grayscale, &[1, 2, 3]);
        assert_eq!(bgra(&fetched(2, 1, ImageFormat::Png, &other)), Err(Unshowable::NotAPicture));
        assert_eq!(
            bgra(&fetched(MOST_SIDE + 1, 1, ImageFormat::Gray, &[])),
            Err(Unshowable::TooLarge { width: MOST_SIDE + 1, height: 1 })
        );
    }

    /// The texture is the picture with its edge repeated once around it:
    /// what a smooth sample strays into at the rim is the picture's own.
    #[test]
    fn the_texture_carries_the_pictures_edge_around_it() {
        // Two pixels side by side, A and B.
        let (a, b) = ([1, 1, 1, 1], [2, 2, 2, 2]);
        let pixels = [a, b].concat();
        let row = [a, a, b, b].concat();
        assert_eq!(with_edge(2, 1, &pixels), [row.clone(), row.clone(), row].concat(), "four by three");
        // Two rows: the first repeated above, the last below.
        let (top, bottom) = ([a, a, a].concat(), [b, b, b].concat());
        assert_eq!(with_edge(1, 2, &[a, b].concat()), [top.clone(), top, bottom.clone(), bottom].concat());

        let (made, cost) = render_image(&fetched(2, 1, ImageFormat::Gray, &[7, 8])).expect("a picture");
        let size = made.size(0);
        assert_eq!((size.width.0, size.height.0), (4, 3));
        assert_eq!(cost, 4 * 3 * 4, "what it costs to keep: four bytes a pixel of the texture");
        assert_eq!(render_image(&fetched(0, 0, ImageFormat::Gray, &[])).err(), Some(Unshowable::NotAPicture));
    }
}
