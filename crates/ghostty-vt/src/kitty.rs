//! Pictures: what the engine keeps for the kitty graphics protocol, read for
//! whoever draws them.
//!
//! The engine parses the protocol, stores the pixels and pins every
//! placement to its row, and its render state tells which of them the rows
//! of a frame show. What it leaves to its host is here: decoding PNG — a
//! callback, for the whole process — and reading the placements and the
//! pixels back out. Nothing is drawn in this process, so a placement leaves
//! as numbers: which picture, on which absolute row and column, over how
//! many cells, in which pixels of the cell it was computed for.

use std::{
    ffi::c_void,
    os::raw::c_int,
    sync::{
        Once,
        atomic::{AtomicU64, Ordering},
    },
};

use crate::{
    BorrowedString, CellPixels, RenderState, Result_, SUCCESS, Term, Terminal, bytes, ghostty_free,
    ghostty_render_state_get, ghostty_terminal_get,
};

/// The character a program prints where a picture placed by Unicode
/// placeholders (`U=1`) is to stand: diacritics on it say which cell of the
/// picture it is, its colour which picture.
pub(crate) const PLACEHOLDER: char = '\u{10EEEE}';

type Graphics = *mut c_void;
type Image = *const c_void;
type PlacementIterator = *mut c_void;
type ImageIterator = *mut c_void;

// GhosttyTerminalData
const DATA_KITTY_IMAGE_STORAGE_LIMIT: c_int = 26;
const DATA_KITTY_GRAPHICS: c_int = 30;

// GhosttyKittyGraphicsData
const GRAPHICS_PLACEMENT_ITERATOR: c_int = 1;

// GhosttyKittyGraphicsPlacementData
const PLACEMENT_IMAGE_ID: c_int = 1;

// GhosttyRenderStateData
const RS_DATA_IMAGE_ITERATOR: c_int = 22;

// GhosttyRenderStateImageData
const SHOWN_IMAGE_ID: c_int = 2;
const SHOWN_GENERATION: c_int = 3;
const SHOWN_Z: c_int = 5;
const SHOWN_COL: c_int = 6;
const SHOWN_ROW: c_int = 7;
const SHOWN_COLS: c_int = 8;
const SHOWN_ROWS: c_int = 9;
const SHOWN_OFFSET_X: c_int = 10;
const SHOWN_OFFSET_Y: c_int = 11;
const SHOWN_WIDTH: c_int = 12;
const SHOWN_HEIGHT: c_int = 13;
const SHOWN_SOURCE_X: c_int = 14;
const SHOWN_SOURCE_Y: c_int = 15;
const SHOWN_SOURCE_WIDTH: c_int = 16;
const SHOWN_SOURCE_HEIGHT: c_int = 17;
const SHOWN_PLACEMENT_ID: c_int = 18;
const SHOWN_KIND: c_int = 19;

// GhosttyRenderStateKittyPlacementKind
const KIND_VIRTUAL: c_int = 0;

// GhosttyKittyGraphicsImageData
const IMAGE_WIDTH: c_int = 3;
const IMAGE_HEIGHT: c_int = 4;
const IMAGE_FORMAT: c_int = 5;
const IMAGE_PIXELS: c_int = 7;
const IMAGE_GENERATION: c_int = 9;

// GhosttyKittyImageFormat. PNG, 2, is never what a kept picture is: the
// engine decodes it on the way in.
const FORMAT_RGB: c_int = 0;
const FORMAT_RGBA: c_int = 1;
const FORMAT_GRAY_ALPHA: c_int = 3;
const FORMAT_GRAY: c_int = 4;

// GhosttySysOption
const SYS_DECODE_PNG: c_int = 2;

/// `GhosttySysImage`: what the PNG decoder hands back.
#[repr(C)]
struct SysImage {
    width: u32,
    height: u32,
    data: *mut u8,
    data_len: usize,
}

unsafe extern "C" {
    fn ghostty_kitty_graphics_get(graphics: Graphics, data: c_int, out: *mut c_void) -> Result_;
    fn ghostty_kitty_graphics_image(graphics: Graphics, image_id: u32) -> Image;
    fn ghostty_kitty_graphics_image_get(image: Image, data: c_int, out: *mut c_void) -> Result_;
    fn ghostty_kitty_graphics_placement_iterator_new(allocator: *const c_void, out: *mut PlacementIterator) -> Result_;
    fn ghostty_kitty_graphics_placement_iterator_free(iterator: PlacementIterator);
    fn ghostty_kitty_graphics_placement_next(iterator: PlacementIterator) -> bool;
    fn ghostty_kitty_graphics_placement_get(iterator: PlacementIterator, data: c_int, out: *mut c_void) -> Result_;
    fn ghostty_render_state_image_iterator_new(allocator: *const c_void, out: *mut ImageIterator) -> Result_;
    fn ghostty_render_state_image_iterator_free(iterator: ImageIterator);
    fn ghostty_render_state_image_iterator_next(iterator: ImageIterator) -> bool;
    fn ghostty_render_state_image_get(iterator: ImageIterator, data: c_int, out: *mut c_void) -> Result_;
    fn ghostty_sys_set(option: c_int, value: *const c_void) -> Result_;
    fn ghostty_alloc(allocator: *const c_void, len: usize) -> *mut u8;
}

/// How the pixels of a kept picture lie, a row after a row, top first.
/// Never compressed and never PNG: the engine inflates and decodes before
/// it keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PixelFormat {
    /// Three bytes a pixel.
    Rgb,
    /// Four, the alpha straight — not multiplied into the colours.
    Rgba,
    /// One byte a pixel.
    Gray,
    /// Two: grey and alpha.
    GrayAlpha,
}

impl PixelFormat {
    pub fn bytes_per_pixel(self) -> usize {
        match self {
            PixelFormat::Rgb => 3,
            PixelFormat::Rgba => 4,
            PixelFormat::Gray => 1,
            PixelFormat::GrayAlpha => 2,
        }
    }
}

/// A kept picture: its size in its own pixels and how they lie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageInfo {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
}

/// The part of a picture a placement shows, in the picture's own pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SourceRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// One picture standing on the grid.
///
/// Pixels here are the terminal's — of the cell it was last sized with
/// ([`Term::resize`]) — not the picture's: `width` by `height` of them are
/// drawn, starting `x_offset`, `y_offset` from the corner of the cell at
/// `col` of `row` — past that cell for a picture centred in more cells than
/// it fills.
/// `cols` by `rows` is how many cells that covers, by the same cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImagePlacement {
    /// Which pixels: the engine's stamp of this picture, new on every
    /// transmission. Unique in the process — across terminals, across the
    /// two screens of one, across resets — and never zero.
    pub image: u64,
    /// The row of its top left cell, absolute — the row space of
    /// [`Scrollbar`](crate::Scrollbar) — so it stays on its text while the
    /// viewport moves. Signed: a placement hung on another one may begin
    /// above the first row there is.
    pub row: i64,
    /// Likewise the column, which such a placement may put left of the
    /// grid.
    pub col: i32,
    pub cols: u32,
    pub rows: u32,
    pub x_offset: u32,
    pub y_offset: u32,
    pub width: u32,
    pub height: u32,
    pub source: SourceRect,
    /// Its layer among the others and the text: below `i32::MIN / 2` under
    /// the cells' backgrounds, below zero under the text, otherwise over
    /// it.
    pub z: i32,
}

/// The most bytes of pictures any terminal of this process was told to
/// keep per screen. The PNG decoder is one for the process and hears of no
/// terminal, so this is what it will not decode past: a picture no screen
/// here could keep. Only ever raised — a limit lowered in one terminal says
/// nothing of the others.
static MOST_KEPT: AtomicU64 = AtomicU64::new(0);

/// The longest side the engine keeps (`max_dimension` in its
/// `graphics_image.zig`): past it the decoded picture would be thrown away.
const MOST_SIDE: u32 = 10_000;

/// A terminal keeps up to `bytes` of pictures per screen from now on.
pub(crate) fn storage_limit_is(bytes: u64) {
    MOST_KEPT.fetch_max(bytes, Ordering::Relaxed);
}

/// Called for every terminal there comes to be: the decoder is installed
/// once for the process, and the terminal's own limit — the engine's
/// default, until [`Term::set_image_storage_limit`] — is counted.
pub(crate) fn prepare(raw: Terminal) {
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        let decode: unsafe extern "C" fn(*mut c_void, *const c_void, *const u8, usize, *mut SysImage) -> bool =
            decode_png;
        let rc = unsafe { ghostty_sys_set(SYS_DECODE_PNG, decode as *const () as *const c_void) };
        assert_eq!(rc, SUCCESS, "install the PNG decoder");
    });
    let mut limit = 0u64;
    if unsafe { ghostty_terminal_get(raw, DATA_KITTY_IMAGE_STORAGE_LIMIT, &mut limit as *mut u64 as *mut c_void) }
        == SUCCESS
    {
        storage_limit_is(limit);
    }
}

/// PNG into RGBA for the engine, which has no decoder of its own. Called
/// inside `feed`, with bytes a program sent: nothing in them is trusted,
/// and no panic may leave here — unwinding through C takes the process.
/// `contained` and not a bare `catch_unwind`, so that the daemon, which
/// ends on any other panic, lives through one in the decoder: `decode`
/// holds no lock and shares nothing, and a picture not decoded is all that
/// is lost.
unsafe extern "C" fn decode_png(
    _: *mut c_void,
    allocator: *const c_void,
    data: *const u8,
    len: usize,
    out: *mut SysImage,
) -> bool {
    let Some(out) = (unsafe { out.as_mut() }) else { return false };
    let png = unsafe { bytes(data, len) };
    crate::contained(|| decode(allocator, png, out)).flatten().is_some()
}

fn decode(allocator: *const c_void, png: &[u8], out: &mut SysImage) -> Option<()> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
    // Eight bits a channel and always an alpha: what is left is RGBA, or
    // grey with alpha, which is widened below.
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    // Read off the header, before a byte is allocated for the pixels: a
    // few hundred bytes of PNG can claim any size.
    let (width, height) = reader.info().size();
    if width == 0 || height == 0 || width > MOST_SIDE || height > MOST_SIDE {
        return None;
    }
    let rgba = width as usize * height as usize * 4;
    if rgba as u64 > MOST_KEPT.load(Ordering::Relaxed) {
        return None;
    }
    let decoded = reader.output_buffer_size()?;
    let grey = match reader.output_color_type() {
        (png::ColorType::Rgba, png::BitDepth::Eight) => false,
        (png::ColorType::GrayscaleAlpha, png::BitDepth::Eight) => true,
        _ => return None,
    };
    if decoded != if grey { rgba / 2 } else { rgba } {
        return None;
    }
    // The engine frees the buffer with the allocator it passed, so the
    // buffer is that allocator's. Zeroed before it is a slice: what an
    // allocator hands out is not yet bytes.
    let buffer = unsafe { ghostty_alloc(allocator, rgba) };
    if buffer.is_null() {
        return None;
    }
    let pixels = unsafe {
        std::ptr::write_bytes(buffer, 0, rgba);
        std::slice::from_raw_parts_mut(buffer, rgba)
    };
    // Grey with alpha is decoded into the back half and widened from the
    // front: a pixel is read whole before the four bytes it becomes are
    // written, and those lie at or before where it was read.
    let start = rgba - decoded;
    if reader.next_frame(&mut pixels[start..]).is_err() {
        unsafe { ghostty_free(allocator, buffer, rgba) };
        return None;
    }
    if grey {
        for pixel in 0..rgba / 4 {
            let (value, alpha) = (pixels[start + 2 * pixel], pixels[start + 2 * pixel + 1]);
            pixels[4 * pixel..4 * pixel + 4].copy_from_slice(&[value, value, value, alpha]);
        }
    }
    *out = SysImage { width, height, data: buffer, data_len: rgba };
    Some(())
}

/// The iterator a terminal walks its placements with: allocated once, and
/// filled anew for every walk.
pub(crate) struct Placements(PlacementIterator);

impl Placements {
    pub(crate) fn new() -> Self {
        let mut iterator: PlacementIterator = std::ptr::null_mut();
        let rc = unsafe { ghostty_kitty_graphics_placement_iterator_new(std::ptr::null(), &mut iterator) };
        assert_eq!(rc, SUCCESS, "ghostty_kitty_graphics_placement_iterator_new");
        Self(iterator)
    }

    pub(crate) fn free(&mut self) {
        unsafe { ghostty_kitty_graphics_placement_iterator_free(self.0) };
        self.0 = std::ptr::null_mut();
    }
}

/// The pictures the captured rows of a render state show: one iterator,
/// filled anew for every frame.
pub(crate) struct Images(ImageIterator);

/// A placement with what orders it among the others.
struct Shown {
    image_id: u32,
    placement_id: u32,
    is_virtual: bool,
    at: ImagePlacement,
}

impl Images {
    pub(crate) fn new() -> Self {
        let mut iterator: ImageIterator = std::ptr::null_mut();
        let rc = unsafe { ghostty_render_state_image_iterator_new(std::ptr::null(), &mut iterator) };
        assert_eq!(rc, SUCCESS, "ghostty_render_state_image_iterator_new");
        Self(iterator)
    }

    pub(crate) fn free(&mut self) {
        unsafe { ghostty_render_state_image_iterator_free(self.0) };
        self.0 = std::ptr::null_mut();
    }

    /// Every placement on the captured rows, lower layers first and in one
    /// order from one call to the next: the engine keeps them in a hash
    /// map, and whoever compares two sets to learn whether anything moved
    /// must not be told so by the map. `offset` is the absolute row the
    /// viewport begins at.
    pub(crate) fn read(&mut self, state: RenderState, offset: u64, cell: Option<CellPixels>) -> Vec<ImagePlacement> {
        // Without a cell the engine places no picture.
        let Some(cell) = cell else { return Vec::new() };
        // The handle is passed by address: the call fills the iterator it
        // was given, it does not make one.
        let out = &mut self.0 as *mut ImageIterator as *mut c_void;
        if unsafe { ghostty_render_state_get(state, RS_DATA_IMAGE_ITERATOR, out) } != SUCCESS {
            return Vec::new();
        }
        let mut shown = Vec::new();
        while unsafe { ghostty_render_state_image_iterator_next(self.0) } {
            shown.extend(self.current(offset));
        }
        shown.sort_unstable_by_key(|s| (s.at.z, s.image_id, s.placement_id, s.at.col, s.at.row));
        let mut joined: Vec<Shown> = Vec::with_capacity(shown.len());
        for next in shown {
            match joined.last_mut() {
                Some(last) if last.continues_in(&next, cell) => last.join(&next, cell),
                _ => joined.push(next),
            }
        }
        joined.into_iter().map(|shown| shown.at).collect()
    }

    /// The placement the iterator stands on.
    fn current(&self, offset: u64) -> Option<Shown> {
        let get = |data: c_int, out: *mut c_void| {
            (unsafe { ghostty_render_state_image_get(self.0, data, out) } == SUCCESS).then_some(())
        };
        let unsigned = |data: c_int| {
            let mut value = 0u32;
            get(data, &mut value as *mut u32 as *mut c_void).map(|()| value)
        };
        let signed = |data: c_int| {
            let mut value = 0i32;
            get(data, &mut value as *mut i32 as *mut c_void).map(|()| value)
        };
        let mut image = 0u64;
        get(SHOWN_GENERATION, &mut image as *mut u64 as *mut c_void)?;
        Some(Shown {
            image_id: unsigned(SHOWN_IMAGE_ID)?,
            placement_id: unsigned(SHOWN_PLACEMENT_ID)?,
            is_virtual: signed(SHOWN_KIND)? == KIND_VIRTUAL,
            at: ImagePlacement {
                image,
                row: offset as i64 + i64::from(signed(SHOWN_ROW)?),
                col: signed(SHOWN_COL)?,
                cols: unsigned(SHOWN_COLS)?,
                rows: unsigned(SHOWN_ROWS)?,
                x_offset: unsigned(SHOWN_OFFSET_X)?,
                y_offset: unsigned(SHOWN_OFFSET_Y)?,
                width: unsigned(SHOWN_WIDTH)?,
                height: unsigned(SHOWN_HEIGHT)?,
                source: SourceRect {
                    x: unsigned(SHOWN_SOURCE_X)?,
                    y: unsigned(SHOWN_SOURCE_Y)?,
                    width: unsigned(SHOWN_SOURCE_WIDTH)?,
                    height: unsigned(SHOWN_SOURCE_HEIGHT)?,
                },
                z: signed(SHOWN_Z)?,
            },
        })
    }
}

/// The engine cuts a picture placed by placeholders into a strip per row of
/// them. Strips that lie one under the other and show one part of the
/// picture under the other are put back together: drawn apart, each scaled
/// on its own, they leave seams.
impl Shown {
    fn continues_in(&self, next: &Shown, cell: CellPixels) -> bool {
        // Each strip is rounded to whole pixels on its own.
        let meet = |end: u32, start: u32| end.abs_diff(start) <= 1;
        let (a, b) = (&self.at, &next.at);
        self.is_virtual
            && next.is_virtual
            && (a.image, self.placement_id) == (b.image, next.placement_id)
            && (a.col, a.cols, a.x_offset, a.width) == (b.col, b.cols, b.x_offset, b.width)
            && (a.source.x, a.source.width) == (b.source.x, b.source.width)
            && a.row + i64::from(a.rows) == b.row
            && b.y_offset == 0
            && meet(a.y_offset + a.height, a.rows * u32::from(cell.height))
            && b.source.y > a.source.y
            && meet(a.source.y + a.source.height, b.source.y)
    }

    fn join(&mut self, next: &Shown, cell: CellPixels) {
        let (a, b) = (&mut self.at, &next.at);
        a.height = a.rows * u32::from(cell.height) + b.height - a.y_offset;
        a.rows += b.rows;
        a.source.height = b.source.y + b.source.height - a.source.y;
    }
}

/// One step of a walk: the picture of the placement the iterator stands on.
struct Standing {
    image: Image,
    /// The picture's stamp.
    key: u64,
}

impl Term {
    /// The storage of the active screen — each of the two has its own —
    /// with the iterator at its first placement. `None` when the engine
    /// was built without pictures.
    fn walk(&self) -> Option<Graphics> {
        let mut graphics: Graphics = std::ptr::null_mut();
        let rc = unsafe {
            ghostty_terminal_get(self.raw, DATA_KITTY_GRAPHICS, &mut graphics as *mut Graphics as *mut c_void)
        };
        if rc != SUCCESS || graphics.is_null() {
            return None;
        }
        // The handle is passed by address: the call fills the iterator it
        // was given, it does not make one.
        let mut iterator = self.placements.0;
        let rc = unsafe {
            ghostty_kitty_graphics_get(
                graphics,
                GRAPHICS_PLACEMENT_ITERATOR,
                &mut iterator as *mut PlacementIterator as *mut c_void,
            )
        };
        (rc == SUCCESS).then_some(graphics)
    }

    /// The picture of the next placement that has one. Passed over: a
    /// placement whose picture is gone, and one whose pixels have not all
    /// come yet — the storage changes when they do, and the next walk
    /// finds it.
    fn next_standing(&self, graphics: Graphics) -> Option<Standing> {
        let iterator = self.placements.0;
        while unsafe { ghostty_kitty_graphics_placement_next(iterator) } {
            let mut image_id = 0u32;
            let out = &mut image_id as *mut u32 as *mut c_void;
            if unsafe { ghostty_kitty_graphics_placement_get(iterator, PLACEMENT_IMAGE_ID, out) } != SUCCESS {
                continue;
            }
            let image = unsafe { ghostty_kitty_graphics_image(graphics, image_id) };
            if image.is_null() {
                continue;
            }
            let mut key = 0u64;
            let mut pixels = BorrowedString { ptr: std::ptr::null(), len: 0 };
            let whole = unsafe {
                ghostty_kitty_graphics_image_get(image, IMAGE_GENERATION, &mut key as *mut u64 as *mut c_void)
                    == SUCCESS
                    && ghostty_kitty_graphics_image_get(
                        image,
                        IMAGE_PIXELS,
                        &mut pixels as *mut BorrowedString as *mut c_void,
                    ) == SUCCESS
            };
            if whole && key != 0 {
                return Some(Standing { image, key });
            }
        }
        None
    }

    /// The key of every picture placed anywhere on the active screen, each
    /// once and in order: what [`image`](Self::image) can be asked for.
    pub fn pictures(&self) -> Vec<u64> {
        let Some(graphics) = self.walk() else { return Vec::new() };
        let mut keys: Vec<u64> = std::iter::from_fn(|| self.next_standing(graphics)).map(|s| s.key).collect();
        keys.sort_unstable();
        keys.dedup();
        keys
    }

    /// The picture a placement named, lent for one look: what it is and
    /// its pixels. `None` once the active screen has no such picture —
    /// deleted, pushed out by newer ones, sent again under the same number
    /// (which is another stamp), or left behind on the other screen.
    pub fn image<R>(&self, key: u64, read: impl FnOnce(ImageInfo, &[u8]) -> R) -> Option<R> {
        let graphics = self.walk()?;
        // By its placements: the engine finds a picture by the number the
        // program gave it, and that number is not what a client holds.
        let standing = std::iter::from_fn(|| self.next_standing(graphics)).find(|standing| standing.key == key)?;
        let (mut width, mut height, mut format) = (0u32, 0u32, 0 as c_int);
        let mut pixels = BorrowedString { ptr: std::ptr::null(), len: 0 };
        let read_all = unsafe {
            let get = |data: c_int, out: *mut c_void| ghostty_kitty_graphics_image_get(standing.image, data, out);
            get(IMAGE_WIDTH, &mut width as *mut u32 as *mut c_void) == SUCCESS
                && get(IMAGE_HEIGHT, &mut height as *mut u32 as *mut c_void) == SUCCESS
                && get(IMAGE_FORMAT, &mut format as *mut c_int as *mut c_void) == SUCCESS
                && get(IMAGE_PIXELS, &mut pixels as *mut BorrowedString as *mut c_void) == SUCCESS
        };
        let format = match format {
            FORMAT_RGB => PixelFormat::Rgb,
            FORMAT_RGBA => PixelFormat::Rgba,
            FORMAT_GRAY => PixelFormat::Gray,
            FORMAT_GRAY_ALPHA => PixelFormat::GrayAlpha,
            _ => return None,
        };
        // What the engine promises of a kept picture, checked all the
        // same: whoever takes these bytes cuts them by this size.
        if !read_all || pixels.len != width as usize * height as usize * format.bytes_per_pixel() {
            return None;
        }
        Some(read(ImageInfo { width, height, format }, unsafe { bytes(pixels.ptr, pixels.len) }))
    }
}

#[cfg(test)]
pub(crate) mod layout {
    use super::*;

    pub(crate) fn sizes() -> Vec<(&'static str, usize)> {
        vec![("GhosttySysImage", std::mem::size_of::<SysImage>())]
    }

    pub(crate) fn offsets() -> Vec<(&'static str, &'static str, usize)> {
        vec![
            ("GhosttySysImage", "height", std::mem::offset_of!(SysImage, height)),
            ("GhosttySysImage", "data", std::mem::offset_of!(SysImage, data)),
            ("GhosttySysImage", "data_len", std::mem::offset_of!(SysImage, data_len)),
        ]
    }

    pub(crate) fn enum_values() -> Vec<(&'static str, &'static str, c_int)> {
        vec![
            ("GhosttyTerminalData", "KITTY_IMAGE_STORAGE_LIMIT", DATA_KITTY_IMAGE_STORAGE_LIMIT),
            ("GhosttyTerminalData", "KITTY_GRAPHICS", DATA_KITTY_GRAPHICS),
            ("GhosttyKittyGraphicsData", "PLACEMENT_ITERATOR", GRAPHICS_PLACEMENT_ITERATOR),
            ("GhosttyKittyGraphicsPlacementData", "IMAGE_ID", PLACEMENT_IMAGE_ID),
            ("GhosttyRenderStateData", "IMAGE_ITERATOR", RS_DATA_IMAGE_ITERATOR),
            ("GhosttyRenderStateImageData", "IMAGE_ID", SHOWN_IMAGE_ID),
            ("GhosttyRenderStateImageData", "IMAGE_GENERATION", SHOWN_GENERATION),
            ("GhosttyRenderStateImageData", "Z", SHOWN_Z),
            ("GhosttyRenderStateImageData", "VIEWPORT_COL", SHOWN_COL),
            ("GhosttyRenderStateImageData", "VIEWPORT_ROW", SHOWN_ROW),
            ("GhosttyRenderStateImageData", "GRID_COLS", SHOWN_COLS),
            ("GhosttyRenderStateImageData", "GRID_ROWS", SHOWN_ROWS),
            ("GhosttyRenderStateImageData", "CELL_OFFSET_X", SHOWN_OFFSET_X),
            ("GhosttyRenderStateImageData", "CELL_OFFSET_Y", SHOWN_OFFSET_Y),
            ("GhosttyRenderStateImageData", "PIXEL_WIDTH", SHOWN_WIDTH),
            ("GhosttyRenderStateImageData", "PIXEL_HEIGHT", SHOWN_HEIGHT),
            ("GhosttyRenderStateImageData", "SOURCE_X", SHOWN_SOURCE_X),
            ("GhosttyRenderStateImageData", "SOURCE_Y", SHOWN_SOURCE_Y),
            ("GhosttyRenderStateImageData", "SOURCE_WIDTH", SHOWN_SOURCE_WIDTH),
            ("GhosttyRenderStateImageData", "SOURCE_HEIGHT", SHOWN_SOURCE_HEIGHT),
            ("GhosttyRenderStateImageData", "KITTY_PLACEMENT_ID", SHOWN_PLACEMENT_ID),
            ("GhosttyRenderStateImageData", "KITTY_KIND", SHOWN_KIND),
            ("GhosttyRenderStateKittyPlacementKind", "VIRTUAL", KIND_VIRTUAL),
            ("GhosttyKittyGraphicsImageData", "WIDTH", IMAGE_WIDTH),
            ("GhosttyKittyGraphicsImageData", "HEIGHT", IMAGE_HEIGHT),
            ("GhosttyKittyGraphicsImageData", "FORMAT", IMAGE_FORMAT),
            ("GhosttyKittyGraphicsImageData", "PIXELS", IMAGE_PIXELS),
            ("GhosttyKittyGraphicsImageData", "GENERATION", IMAGE_GENERATION),
            ("GhosttyKittyImageFormat", "RGB", FORMAT_RGB),
            ("GhosttyKittyImageFormat", "RGBA", FORMAT_RGBA),
            ("GhosttyKittyImageFormat", "GRAY_ALPHA", FORMAT_GRAY_ALPHA),
            ("GhosttyKittyImageFormat", "GRAY", FORMAT_GRAY),
            ("GhosttySysOption", "DECODE_PNG", SYS_DECODE_PNG),
        ]
    }
}
