//! Pictures: what the engine keeps for the kitty graphics protocol, read for
//! whoever draws them.
//!
//! The engine parses the protocol, stores the pixels and pins every
//! placement to its row. What it leaves to its host is here: decoding PNG —
//! a callback, for the whole process — and reading the placements and the
//! pixels back out. Nothing is drawn in this process, so a placement leaves
//! as numbers: which picture, on which absolute row and column, over how
//! many cells, in which pixels of the cell it was computed for.
//!
//! Only placements pinned to a row are read. A virtual one (Unicode
//! placeholders, `U=1`) stands wherever its placeholder cells are, which
//! the engine's C interface does not tell.

use std::{
    ffi::c_void,
    os::raw::c_int,
    sync::{
        Once,
        atomic::{AtomicU64, Ordering},
    },
};

use crate::{
    DATA_SCROLLBAR, RawScrollbar, Result_, SUCCESS, Term, Terminal, bytes, cell_pixels, ghostty_free,
    ghostty_terminal_get,
};

type Graphics = *mut c_void;
type Image = *const c_void;
pub(crate) type PlacementIterator = *mut c_void;

// GhosttyTerminalData
const DATA_KITTY_IMAGE_STORAGE_LIMIT: c_int = 26;
const DATA_KITTY_GRAPHICS: c_int = 30;

// GhosttyKittyGraphicsData
const GRAPHICS_PLACEMENT_ITERATOR: c_int = 1;

// GhosttyKittyGraphicsPlacementData
const PLACEMENT_IMAGE_ID: c_int = 1;
const PLACEMENT_ID: c_int = 2;
const PLACEMENT_IS_VIRTUAL: c_int = 3;
const PLACEMENT_X_OFFSET: c_int = 4;
const PLACEMENT_Y_OFFSET: c_int = 5;
const PLACEMENT_Z: c_int = 12;

// GhosttyKittyGraphicsImageData
const IMAGE_WIDTH: c_int = 3;
const IMAGE_HEIGHT: c_int = 4;
const IMAGE_FORMAT: c_int = 5;
const IMAGE_DATA_PTR: c_int = 7;
const IMAGE_DATA_LEN: c_int = 8;
const IMAGE_GENERATION: c_int = 9;

// GhosttyKittyImageFormat. PNG, 2, is never what a kept picture is: the
// engine decodes it on the way in.
const FORMAT_RGB: c_int = 0;
const FORMAT_RGBA: c_int = 1;
const FORMAT_GRAY_ALPHA: c_int = 3;
const FORMAT_GRAY: c_int = 4;

// GhosttySysOption
const SYS_DECODE_PNG: c_int = 1;

/// `GhosttyKittyGraphicsPlacementRenderInfo`, a sized struct: everything
/// about where one placement is drawn, in one call.
#[repr(C)]
#[derive(Default)]
struct RenderInfo {
    size: usize,
    pixel_width: u32,
    pixel_height: u32,
    grid_cols: u32,
    grid_rows: u32,
    viewport_col: i32,
    viewport_row: i32,
    viewport_visible: bool,
    source_x: u32,
    source_y: u32,
    source_width: u32,
    source_height: u32,
}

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
    fn ghostty_kitty_graphics_placement_render_info(
        iterator: PlacementIterator,
        image: Image,
        terminal: Terminal,
        out: *mut RenderInfo,
    ) -> Result_;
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
/// drawn, starting `x_offset`, `y_offset` into the cell at `col` of `row`.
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

/// One step of a walk: the placement the iterator stands on, and its
/// picture.
struct Standing {
    image_id: u32,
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

    /// The next placement that can be drawn from here, and its picture.
    /// Passed over: a virtual one, one whose picture is gone, and one whose
    /// pixels have not all come yet — the storage changes when they do,
    /// and the next walk finds it.
    fn next_standing(&self, graphics: Graphics) -> Option<Standing> {
        let iterator = self.placements.0;
        while unsafe { ghostty_kitty_graphics_placement_next(iterator) } {
            let mut image_id = 0u32;
            let mut is_virtual = false;
            let read = unsafe {
                ghostty_kitty_graphics_placement_get(
                    iterator,
                    PLACEMENT_IMAGE_ID,
                    &mut image_id as *mut u32 as *mut c_void,
                ) == SUCCESS
                    && ghostty_kitty_graphics_placement_get(
                        iterator,
                        PLACEMENT_IS_VIRTUAL,
                        &mut is_virtual as *mut bool as *mut c_void,
                    ) == SUCCESS
            };
            if !read || is_virtual {
                continue;
            }
            let image = unsafe { ghostty_kitty_graphics_image(graphics, image_id) };
            if image.is_null() {
                continue;
            }
            let mut key = 0u64;
            let mut pixels: *const u8 = std::ptr::null();
            let whole = unsafe {
                ghostty_kitty_graphics_image_get(image, IMAGE_GENERATION, &mut key as *mut u64 as *mut c_void)
                    == SUCCESS
                    && ghostty_kitty_graphics_image_get(
                        image,
                        IMAGE_DATA_PTR,
                        &mut pixels as *mut *const u8 as *mut c_void,
                    ) == SUCCESS
            };
            if whole && key != 0 {
                return Some(Standing { image_id, image, key });
            }
        }
        None
    }

    /// Every picture standing on the active screen, wherever the viewport
    /// is: below the others first, and in one order from one call to the
    /// next — the engine keeps them in a hash map, and whoever compares two
    /// sets to learn whether anything moved must not be told so by the map.
    pub fn image_placements(&self) -> Vec<ImagePlacement> {
        let Some(graphics) = self.walk() else { return Vec::new() };
        let Some(cell) = cell_pixels(self.raw) else { return Vec::new() };
        let mut bar = RawScrollbar::default();
        if unsafe { ghostty_terminal_get(self.raw, DATA_SCROLLBAR, &mut bar as *mut RawScrollbar as *mut c_void) }
            != SUCCESS
        {
            return Vec::new();
        }
        let iterator = self.placements.0;
        let mut found: Vec<((i32, u32, u32), ImagePlacement)> = Vec::new();
        while let Some(standing) = self.next_standing(graphics) {
            let mut info = RenderInfo { size: std::mem::size_of::<RenderInfo>(), ..RenderInfo::default() };
            let (mut placement_id, mut x_offset, mut y_offset, mut z) = (0u32, 0u32, 0u32, 0i32);
            let read = unsafe {
                let get = |data: c_int, out: *mut c_void| ghostty_kitty_graphics_placement_get(iterator, data, out);
                ghostty_kitty_graphics_placement_render_info(iterator, standing.image, self.raw, &mut info) == SUCCESS
                    && get(PLACEMENT_ID, &mut placement_id as *mut u32 as *mut c_void) == SUCCESS
                    && get(PLACEMENT_X_OFFSET, &mut x_offset as *mut u32 as *mut c_void) == SUCCESS
                    && get(PLACEMENT_Y_OFFSET, &mut y_offset as *mut u32 as *mut c_void) == SUCCESS
                    && get(PLACEMENT_Z, &mut z as *mut i32 as *mut c_void) == SUCCESS
            };
            if !read || info.grid_cols == 0 || info.grid_rows == 0 || info.pixel_width == 0 || info.pixel_height == 0 {
                continue;
            }
            // The engine tells where a placement is whether or not the
            // viewport shows it; "not visible" at the very origin is its
            // word for one it cannot place at all — its row was dropped
            // from the history, or it hangs on a virtual one. A placement
            // that really is at the origin and covers a cell is visible.
            // The header calls the position of an invisible placement
            // meaningless; the tests here hold the engine to what it does.
            if !info.viewport_visible && info.viewport_col == 0 && info.viewport_row == 0 {
                continue;
            }
            let placement = ImagePlacement {
                image: standing.key,
                row: bar.offset as i64 + i64::from(info.viewport_row),
                col: info.viewport_col,
                cols: info.grid_cols,
                rows: info.grid_rows,
                // As the engine counts them into the size: kept inside the
                // first cell.
                x_offset: x_offset.min(u32::from(cell.width) - 1),
                y_offset: y_offset.min(u32::from(cell.height) - 1),
                width: info.pixel_width,
                height: info.pixel_height,
                source: SourceRect {
                    x: info.source_x,
                    y: info.source_y,
                    width: info.source_width,
                    height: info.source_height,
                },
                z,
            };
            found.push(((z, standing.image_id, placement_id), placement));
        }
        // Ghostty's own order of drawing: by layer, then by picture.
        found.sort_unstable_by_key(|(order, _)| *order);
        found.into_iter().map(|(_, placement)| placement).collect()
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
        let (mut width, mut height, mut format, mut len) = (0u32, 0u32, 0 as c_int, 0usize);
        let mut pixels: *const u8 = std::ptr::null();
        let read_all = unsafe {
            let get = |data: c_int, out: *mut c_void| ghostty_kitty_graphics_image_get(standing.image, data, out);
            get(IMAGE_WIDTH, &mut width as *mut u32 as *mut c_void) == SUCCESS
                && get(IMAGE_HEIGHT, &mut height as *mut u32 as *mut c_void) == SUCCESS
                && get(IMAGE_FORMAT, &mut format as *mut c_int as *mut c_void) == SUCCESS
                && get(IMAGE_DATA_LEN, &mut len as *mut usize as *mut c_void) == SUCCESS
                && get(IMAGE_DATA_PTR, &mut pixels as *mut *const u8 as *mut c_void) == SUCCESS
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
        if !read_all || len != width as usize * height as usize * format.bytes_per_pixel() {
            return None;
        }
        Some(read(ImageInfo { width, height, format }, unsafe { bytes(pixels, len) }))
    }
}

#[cfg(test)]
pub(crate) mod layout {
    use super::*;

    pub(crate) fn sizes() -> Vec<(&'static str, usize)> {
        vec![
            ("GhosttyKittyGraphicsPlacementRenderInfo", std::mem::size_of::<RenderInfo>()),
            ("GhosttySysImage", std::mem::size_of::<SysImage>()),
        ]
    }

    pub(crate) fn offsets() -> Vec<(&'static str, &'static str, usize)> {
        vec![
            ("GhosttyKittyGraphicsPlacementRenderInfo", "pixel_width", std::mem::offset_of!(RenderInfo, pixel_width)),
            ("GhosttyKittyGraphicsPlacementRenderInfo", "grid_cols", std::mem::offset_of!(RenderInfo, grid_cols)),
            ("GhosttyKittyGraphicsPlacementRenderInfo", "viewport_col", std::mem::offset_of!(RenderInfo, viewport_col)),
            ("GhosttyKittyGraphicsPlacementRenderInfo", "viewport_row", std::mem::offset_of!(RenderInfo, viewport_row)),
            (
                "GhosttyKittyGraphicsPlacementRenderInfo",
                "viewport_visible",
                std::mem::offset_of!(RenderInfo, viewport_visible),
            ),
            ("GhosttyKittyGraphicsPlacementRenderInfo", "source_x", std::mem::offset_of!(RenderInfo, source_x)),
            (
                "GhosttyKittyGraphicsPlacementRenderInfo",
                "source_height",
                std::mem::offset_of!(RenderInfo, source_height),
            ),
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
            ("GhosttyKittyGraphicsPlacementData", "PLACEMENT_ID", PLACEMENT_ID),
            ("GhosttyKittyGraphicsPlacementData", "IS_VIRTUAL", PLACEMENT_IS_VIRTUAL),
            ("GhosttyKittyGraphicsPlacementData", "X_OFFSET", PLACEMENT_X_OFFSET),
            ("GhosttyKittyGraphicsPlacementData", "Y_OFFSET", PLACEMENT_Y_OFFSET),
            ("GhosttyKittyGraphicsPlacementData", "Z", PLACEMENT_Z),
            ("GhosttyKittyGraphicsImageData", "WIDTH", IMAGE_WIDTH),
            ("GhosttyKittyGraphicsImageData", "HEIGHT", IMAGE_HEIGHT),
            ("GhosttyKittyGraphicsImageData", "FORMAT", IMAGE_FORMAT),
            ("GhosttyKittyGraphicsImageData", "DATA_PTR", IMAGE_DATA_PTR),
            ("GhosttyKittyGraphicsImageData", "DATA_LEN", IMAGE_DATA_LEN),
            ("GhosttyKittyGraphicsImageData", "GENERATION", IMAGE_GENERATION),
            ("GhosttyKittyImageFormat", "RGB", FORMAT_RGB),
            ("GhosttyKittyImageFormat", "RGBA", FORMAT_RGBA),
            ("GhosttyKittyImageFormat", "GRAY_ALPHA", FORMAT_GRAY_ALPHA),
            ("GhosttyKittyImageFormat", "GRAY", FORMAT_GRAY),
            ("GhosttySysOption", "DECODE_PNG", SYS_DECODE_PNG),
        ]
    }
}
