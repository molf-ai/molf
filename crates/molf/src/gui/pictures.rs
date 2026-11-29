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
//!
//! A picture opened to be looked at alone (D365) is held here too, by the
//! window whose viewer shows it: the store may let it go meanwhile — its
//! program drew another, the budget ran out — and the viewer goes on
//! painting it, so its texture is let go only when the viewer closes.

use std::{collections::HashMap, sync::Arc};

use gpui_kit::{Context, RenderImage};
use molf_client::images::{Fetched, ImageStore, Look, Wanted};
use molf_layout::WindowId;
use molf_proto::ImageFormat;

use super::{
    shell::Shell,
    table::{HostId, Key, wire},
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
    /// The picture each window's viewer shows (D365), one a window, and
    /// the session it was opened from: the viewer is of that session's
    /// pane, and goes when the pane shows something else.
    viewed: HashMap<WindowId, (Key, Arc<RenderImage>)>,
    /// Pictures the store let go of while a viewer showed them: their
    /// textures wait for the viewer to close.
    orphans: Vec<Arc<RenderImage>>,
}

impl Pictures {
    /// `cache_mb` is `terminal.images_cache_mb`.
    pub fn new(cache_mb: u32) -> Self {
        Self {
            store: ImageStore::new(budget(cache_mb)),
            runs: HashMap::new(),
            viewed: HashMap::new(),
            orphans: Vec::new(),
        }
    }

    fn is_viewed(&self, picture: &Arc<RenderImage>) -> bool {
        self.viewed.values().any(|(_, viewed)| Arc::ptr_eq(viewed, picture))
    }

    /// What the store let go of, as what may leave the atlases now: a
    /// picture a viewer still paints stays behind until that closes.
    fn let_go(&mut self, dropped: Vec<Arc<RenderImage>>) -> Vec<Arc<RenderImage>> {
        let (viewed, free) = dropped.into_iter().partition(|picture| self.is_viewed(picture));
        self.orphans.extend::<Vec<_>>(viewed);
        free
    }

    /// `window`'s viewer shows `picture` from now on, or nothing. What it
    /// showed before is handed back when nothing else keeps it: the store
    /// let it go meanwhile, and no other window's viewer shows it.
    fn view(&mut self, window: WindowId, picture: Option<(Key, Arc<RenderImage>)>) -> Option<Arc<RenderImage>> {
        let (_, before) = match picture {
            Some(picture) => self.viewed.insert(window, picture),
            None => self.viewed.remove(&window),
        }?;
        if self.is_viewed(&before) {
            return None;
        }
        let orphan = self.orphans.iter().position(|orphan| Arc::ptr_eq(orphan, &before))?;
        Some(self.orphans.swap_remove(orphan))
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

/// The picture's pixels as they came, in one of the four plain layouts: a
/// PNG decoded, anything else as it is. What comes out is as many bytes as
/// the picture has pixels of that layout, or it is no picture.
fn plain(fetched: &Fetched) -> Result<(ImageFormat, std::borrow::Cow<'_, [u8]>), Unshowable> {
    let (width, height) = (fetched.width, fetched.height);
    if width > MOST_SIDE || height > MOST_SIDE {
        return Err(Unshowable::TooLarge { width, height });
    }
    if width == 0 || height == 0 {
        return Err(Unshowable::NotAPicture);
    }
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
            (format, std::borrow::Cow::Owned(out))
        }
        raw => (raw, std::borrow::Cow::Borrowed(fetched.bytes.as_slice())),
    };
    let each = format.bytes_per_pixel().ok_or(Unshowable::NotAPicture)?;
    if bytes.len() != width as usize * height as usize * each {
        return Err(Unshowable::NotAPicture);
    }
    Ok((format, bytes))
}

/// The texture of a picture: its pixels as GPUI wants them — blue, green,
/// red, alpha, the alpha straight — with its own edge repeated `EDGE`
/// pixels around them (`picture::EDGE` says why), `width + 2 * EDGE` by
/// `height + 2 * EDGE`. Written in one pass from the bytes that came: a
/// screenshot is tens of megabytes, and a copy for each step of the way
/// was three of them at once.
pub(crate) fn texture(fetched: &Fetched) -> Result<(u32, u32, Vec<u8>), Unshowable> {
    let (format, bytes) = plain(fetched)?;
    let (width, height, edge) = (fetched.width as usize, fetched.height as usize, EDGE as usize);
    let each = bytes.len() / (width * height);
    let pixel = |bytes: &[u8]| match *bytes {
        [red, green, blue] => [blue, green, red, 255],
        [red, green, blue, alpha] => [blue, green, red, alpha],
        [grey] => [grey, grey, grey, 255],
        [grey, alpha] => [grey, grey, grey, alpha],
        _ => unreachable!("a pixel of {format:?} is one to four bytes"),
    };
    let mut out = Vec::with_capacity((width + 2 * edge) * (height + 2 * edge) * 4);
    // The first row `edge` times more above, the last below; in each, the
    // first pixel `edge` times more before it and the last after.
    let rows = std::iter::repeat_n(0, edge).chain(0..height).chain(std::iter::repeat_n(height - 1, edge));
    for row in rows {
        let line = &bytes[row * width * each..(row + 1) * width * each];
        let (first, last) = (pixel(&line[..each]), pixel(&line[line.len() - each..]));
        (0..edge).for_each(|_| out.extend_from_slice(&first));
        line.chunks_exact(each).for_each(|bytes| out.extend_from_slice(&pixel(bytes)));
        (0..edge).for_each(|_| out.extend_from_slice(&last));
    }
    Ok((fetched.width + 2 * EDGE, fetched.height + 2 * EDGE, out))
}

/// What GPUI draws, and what it costs to keep — which is its pixels
/// twice: the `RenderImage` holds them, and so does the atlas of the
/// window that paints it, for as long as the picture is held here. (A
/// second window painting the same picture is a third copy and is not
/// counted: a session is shown in one.) The bytes that came are let go
/// here, with `fetched`.
fn render_image(fetched: Fetched) -> Result<(Arc<RenderImage>, usize), Unshowable> {
    let (width, height, pixels) = texture(&fetched)?;
    drop(fetched);
    let cost = 2 * pixels.len();
    let buffer = image::RgbaImage::from_raw(width, height, pixels).ok_or(Unshowable::NotAPicture)?;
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
                let view = view.read(cx);
                let set = view.picture_set();
                view.pictures().iter().map(move |&(image, rank)| Wanted { origin, session, image, rank, set })
            })
            .collect();
        // The executor's clock: the test's own in a test, where a wait is
        // a number the test moves.
        let given_up = self.pictures.store.show(wanted, cx.background_executor().now());
        for (host, cancel) in given_up {
            // Megabytes of requests not yet sent, for a picture nobody
            // looks at any more — over a slow link they would hold it for
            // seconds — and, further off, a PNG the daemon would make for
            // nobody. Whatever it answers, there is nothing to do about it.
            self.request(host, cancel, |_, _, _| {});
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
                let made = cx.background_executor().spawn(async move { render_image(fetched) }).await;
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
        let dropped = self.pictures.store.take_dropped();
        let dropped = self.pictures.let_go(dropped);
        self.drop_textures(dropped, cx);
    }

    fn drop_textures(&self, dropped: Vec<Arc<RenderImage>>, cx: &mut Context<Self>) {
        if !dropped.is_empty() {
            // From every window's atlas: nothing else frees the texture.
            // Deferred to the end of whatever is going on: a window in the
            // middle of its own update — a host removed from the settings
            // window, a setting changed there — is out of GPUI's table
            // until that update ends, and would keep its copy.
            cx.defer(move |cx| dropped.into_iter().for_each(|picture| cx.drop_image(picture, None)));
        }
    }

    /// The picture `window`'s viewer shows (D365), while it is open.
    pub fn viewed_picture(&self, window: WindowId) -> Option<&Arc<RenderImage>> {
        self.pictures.viewed.get(&window).map(|(_, picture)| picture)
    }

    /// Picture `image` of `session`, opened to be looked at alone in the
    /// window that shows the session. Only one that is here to draw: a
    /// frame still waiting for its pixels opens nothing.
    pub(in crate::gui) fn view_picture(&mut self, session: Key, image: u64, cx: &mut Context<Self>) {
        let Some(window) = self.window_of_session(session) else { return };
        let Look::Held(picture) = self.pictures.store.get(session.host, image) else { return };
        let before = self.pictures.view(window, Some((session, picture.clone())));
        self.drop_textures(before.into_iter().collect(), cx);
        cx.notify();
    }

    /// `window`'s viewer closed, or the window did.
    pub(in crate::gui) fn close_picture(&mut self, window: WindowId, cx: &mut Context<Self>) {
        if !self.pictures.viewed.contains_key(&window) {
            return;
        }
        let before = self.pictures.view(window, None);
        self.drop_textures(before.into_iter().collect(), cx);
        cx.notify();
    }

    /// The layout is other than it was. A viewer belongs to the pane it
    /// was opened from: it stays only while its session is what the active
    /// group of its window shows — the terminal the keyboard goes back to
    /// when it closes. Another tab in front there, the tab or the window
    /// gone, another pane taking the keyboard: the viewer closes, or it
    /// would lie over a window that is no longer about its picture.
    pub(in crate::gui) fn pictures_after_layout(&mut self, cx: &mut Context<Self>) {
        let model = self.model();
        let stays = |window: WindowId, session: Key| {
            let shown = model.window(window).and_then(|window| window.active().selected()?.session());
            shown == Some(session)
        };
        let gone: Vec<WindowId> = (self.pictures.viewed.iter())
            .filter(|(window, (session, _))| !stays(**window, *session))
            .map(|(window, _)| *window)
            .collect();
        gone.into_iter().for_each(|window| self.close_picture(window, cx));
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

    /// The picture's own pixels out of its texture: without the edge.
    fn inner(fetched: &Fetched) -> Result<Vec<u8>, Unshowable> {
        let (width, height, pixels) = texture(fetched)?;
        let (width, edge) = (width as usize, EDGE as usize);
        Ok((edge..height as usize - edge)
            .flat_map(|row| pixels[(row * width + edge) * 4..(row * width + width - edge) * 4].to_vec())
            .collect())
    }

    /// Every layout the engine keeps, as GPUI wants it: blue first, and an
    /// alpha where the picture has none.
    #[test]
    fn every_layout_becomes_bgra() {
        let pixels = |format, bytes: &[u8]| inner(&fetched(2, 1, format, bytes));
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
        assert_eq!(inner(&fetched(2, 1, ImageFormat::Png, &rgb)), Ok(vec![3, 2, 1, 255, 6, 5, 4, 255]));
        let rgba = png(1, 2, png::ColorType::Rgba, &[1, 2, 3, 9, 4, 5, 6, 0]);
        assert_eq!(inner(&fetched(1, 2, ImageFormat::Png, &rgba)), Ok(vec![3, 2, 1, 9, 6, 5, 4, 0]));
        let grey = png(2, 1, png::ColorType::Grayscale, &[7, 8]);
        assert_eq!(inner(&fetched(2, 1, ImageFormat::Png, &grey)), Ok(vec![7, 7, 7, 255, 8, 8, 8, 255]));
    }

    /// What cannot be a picture is said so, not drawn as noise: bytes that
    /// are not its pixels, a PNG that is none or is of another size than
    /// was said, no pixels at all, and a side no texture has.
    #[test]
    fn what_is_no_picture_is_refused() {
        let refused = |fetched: Fetched| texture(&fetched).err();
        assert_eq!(refused(fetched(2, 2, ImageFormat::Rgba, &[0; 15])), Some(Unshowable::NotAPicture));
        assert_eq!(refused(fetched(2, 1, ImageFormat::Png, b"not a png")), Some(Unshowable::NotAPicture));
        let other = png(3, 1, png::ColorType::Grayscale, &[1, 2, 3]);
        assert_eq!(refused(fetched(2, 1, ImageFormat::Png, &other)), Some(Unshowable::NotAPicture));
        assert_eq!(refused(fetched(0, 0, ImageFormat::Gray, &[])), Some(Unshowable::NotAPicture));
        assert_eq!(
            refused(fetched(MOST_SIDE + 1, 1, ImageFormat::Gray, &[])),
            Some(Unshowable::TooLarge { width: MOST_SIDE + 1, height: 1 })
        );
    }

    /// The texture is the picture with its edge repeated once around it:
    /// what a smooth sample strays into at the rim is the picture's own.
    /// And what it is counted as against `images_cache_mb` is what it
    /// holds of memory: its pixels in the `RenderImage` and in the atlas.
    #[test]
    fn the_texture_carries_the_pictures_edge_around_it() {
        // Two grey pixels side by side, A and B.
        let (a, b) = ([7, 7, 7, 255], [8, 8, 8, 255]);
        let row = [a, a, b, b].concat();
        let (width, height, pixels) = texture(&fetched(2, 1, ImageFormat::Gray, &[7, 8])).unwrap();
        assert_eq!((width, height), (4, 3));
        assert_eq!(pixels, [row.clone(), row.clone(), row].concat());
        // One above the other: the first repeated above, the last below.
        let (top, bottom) = ([a, a, a].concat(), [b, b, b].concat());
        let (.., pixels) = texture(&fetched(1, 2, ImageFormat::Gray, &[7, 8])).unwrap();
        assert_eq!(pixels, [top.clone(), top, bottom.clone(), bottom].concat());

        let (made, cost) = render_image(fetched(2, 1, ImageFormat::Gray, &[7, 8])).expect("a picture");
        let size = made.size(0);
        assert_eq!((size.width.0, size.height.0), (4, 3));
        assert_eq!(cost, 2 * 4 * 3 * 4, "four bytes a pixel of the texture, held twice");
    }
}
