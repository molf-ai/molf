//! Pictures on the grid (T16, D363): where a placement lands in this
//! window's own cells, and what stands there while its pixels are on their
//! way.
//!
//! The daemon says where a picture stands in cells and how large it is in
//! the pixels of the cell it counted with — the cell of whoever typed
//! last, which need not be this window's. Here those pixels are stretched
//! by this window's cell over that one, each way, so the picture covers
//! the same cells in every window that shows the session, whatever its
//! font. No window and no GPUI in the arithmetic: it is the same for every
//! frame, and tested as numbers.

use std::sync::Arc;

use gpui_kit::RenderImage;
use molf_proto::Placement;

/// How long a picture may be on its way before the window says so. On this
/// machine it is there in less, and a frame that flashed up and went would
/// be the only thing seen of the wait.
pub const SHOWN_AFTER: std::time::Duration = std::time::Duration::from_millis(150);

/// How many pixels of its own edge a picture's texture carries around it.
///
/// GPUI keeps images side by side in an atlas and samples them smoothly:
/// at the edge of a picture the sample is half the neighbour — whatever
/// lies beside it in the atlas, or nothing. A one-pixel swatch stretched
/// over a few cells came out as a blob fading to grey (seen under Xvfb,
/// 2026-11-29), and a photograph at its own size with a washed-out rim.
/// With its edge repeated once around it, what the sample strays into is
/// the picture's own colour.
pub const EDGE: u32 = 1;

/// One placement as a frame draws it.
pub struct Painted {
    pub placement: Placement,
    pub what: What,
}

pub enum What {
    /// The picture's texture: its pixels with [`EDGE`] of them repeated
    /// around.
    Picture(Arc<RenderImage>),
    /// On its way for long enough to say so: the part of it that came,
    /// `None` until the daemon has said how much there is.
    Coming(Option<f32>),
    /// It came and cannot be drawn here: an empty frame says a picture
    /// belongs there.
    Unusable,
}

/// Which of the three passes of a frame a placement is drawn in — kitty's
/// rule, and Ghostty's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    /// Under the cells' own backgrounds.
    BelowBackground,
    /// Over the backgrounds, under the text.
    BelowText,
    OverText,
}

pub fn layer(z: i32) -> Layer {
    if z < i32::MIN / 2 {
        Layer::BelowBackground
    } else if z < 0 {
        Layer::BelowText
    } else {
        Layer::OverText
    }
}

/// A rectangle in this window's pixels, from the top left corner of the
/// first row drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Where one placement lies.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    /// The cells it covers: where its frame stands while it is on its way.
    pub cells: Rect,
    /// Where its pixels are drawn: inside those cells, begun at its offset
    /// into the first.
    pub shown: Rect,
}

/// `placement` on a grid whose first drawn row is absolute row `top` and
/// whose cell is `cell` wide and high. A row above `top` is a negative `y`:
/// the picture begins above the frame and its lower part shows.
pub fn place(placement: &Placement, top: u64, cell: (f32, f32)) -> Place {
    let (cell_width, cell_height) = cell;
    // This window's pixels per pixel of the daemon's cell, each way: a
    // window with the same cell draws at one to one.
    let (across, down) =
        (cell_width / f32::from(placement.cell.0.max(1)), cell_height / f32::from(placement.cell.1.max(1)));
    let x = placement.col as f32 * cell_width;
    let y = (placement.row - top.min(i64::MAX as u64) as i64) as f32 * cell_height;
    Place {
        cells: Rect { x, y, width: placement.cols as f32 * cell_width, height: placement.rows as f32 * cell_height },
        shown: Rect {
            x: x + placement.offset.0 as f32 * across,
            y: y + placement.offset.1 as f32 * down,
            width: placement.size.0 as f32 * across,
            height: placement.size.1 as f32 * down,
        },
    }
}

/// Where the whole texture, `texture` pixels wide and high with its
/// [`EDGE`] around the picture, would lie for the part a placement shows
/// (`source`: x, y, width, height in the picture's own pixels) to cover
/// `shown`. GPUI draws a part of an image by being told where all of it
/// would be and what of that is to be seen. `None` when the part is no
/// part of the picture.
pub fn whole(shown: Rect, source: (u32, u32, u32, u32), texture: (u32, u32)) -> Option<Rect> {
    let (x, y, width, height) = source;
    if width == 0 || height == 0 || texture.0 <= 2 * EDGE || texture.1 <= 2 * EDGE {
        return None;
    }
    let (across, down) = (shown.width / width as f32, shown.height / height as f32);
    // The picture begins `EDGE` into its texture.
    Some(Rect {
        x: shown.x - (x + EDGE) as f32 * across,
        y: shown.y - (y + EDGE) as f32 * down,
        width: texture.0 as f32 * across,
        height: texture.1 as f32 * down,
    })
}

#[cfg(test)]
mod tests {
    use molf_proto::CellPixels;

    use super::*;

    /// A picture of four cells by two, counted in cells of ten by twenty,
    /// on absolute row twelve at column three.
    fn placement() -> Placement {
        Placement {
            image: 1,
            row: 12,
            col: 3,
            cols: 4,
            rows: 2,
            offset: (0, 0),
            size: (40, 40),
            source: (0, 0, 80, 80),
            z: 0,
            cell: CellPixels(10, 20),
        }
    }

    #[test]
    fn a_whole_picture_lies_on_its_cells() {
        let at = place(&placement(), 10, (10.0, 20.0));
        assert_eq!(at.cells, Rect { x: 30.0, y: 40.0, width: 40.0, height: 40.0 });
        assert_eq!(at.shown, at.cells, "the same cell here as there: one to one");
        // All of it is shown: its texture, an edge wider each way, lies
        // half a screen pixel beyond the cells all around — forty pixels
        // of screen for eighty of picture.
        assert_eq!(
            whole(at.shown, (0, 0, 80, 80), (82, 82)),
            Some(Rect { x: 29.5, y: 39.5, width: 41.0, height: 41.0 })
        );
    }

    /// Another font, another display: the picture is stretched by this
    /// window's cell over the daemon's, each way, and so covers the same
    /// cells.
    #[test]
    fn a_window_with_another_cell_covers_the_same_cells() {
        let at = place(&placement(), 10, (8.0, 17.0));
        assert_eq!(at.cells, Rect { x: 24.0, y: 34.0, width: 32.0, height: 34.0 });
        assert_eq!(at.shown, at.cells);
        // A picture at its own size, not filling its last cell: 35 of the
        // daemon's 40 pixels across, in the same proportion here.
        let narrower = Placement { size: (35, 40), ..placement() };
        assert_eq!(place(&narrower, 10, (8.0, 17.0)).shown, Rect { x: 24.0, y: 34.0, width: 28.0, height: 34.0 });
    }

    #[test]
    fn an_offset_into_the_first_cell_moves_the_pixels_not_the_cells() {
        let moved = Placement { offset: (5, 10), size: (35, 30), ..placement() };
        let at = place(&moved, 10, (10.0, 20.0));
        assert_eq!(at.cells, Rect { x: 30.0, y: 40.0, width: 40.0, height: 40.0 });
        assert_eq!(at.shown, Rect { x: 35.0, y: 50.0, width: 35.0, height: 30.0 });
        // In a cell twice as large the offset is twice as far.
        let at = place(&moved, 10, (20.0, 40.0));
        assert_eq!(at.shown, Rect { x: 70.0, y: 100.0, width: 70.0, height: 60.0 });
    }

    /// A picture whose top row is above the first row drawn begins above
    /// the frame; a placement hung on another may begin left of the grid.
    #[test]
    fn a_row_above_the_frame_is_a_negative_position() {
        let at = place(&placement(), 13, (10.0, 20.0));
        assert_eq!((at.cells.x, at.cells.y), (30.0, -20.0), "one row above: its second row is the first drawn");
        let hung = Placement { row: -1, col: -2, ..placement() };
        let at = place(&hung, 0, (10.0, 20.0));
        assert_eq!((at.cells.x, at.cells.y), (-20.0, -20.0));
    }

    /// A part of a picture: the whole of it is laid out so that the part
    /// lands on the cells, and what is beyond them is clipped.
    #[test]
    fn a_part_of_a_picture_is_the_whole_one_moved_and_stretched() {
        let shown = Rect { x: 30.0, y: 40.0, width: 40.0, height: 40.0 };
        // The right half of a picture 80 wide and 40 high, over 40 by 40:
        // one to one, so its texture begins a pixel further out.
        let all = whole(shown, (40, 0, 40, 40), (82, 42)).unwrap();
        assert_eq!(all, Rect { x: -11.0, y: 39.0, width: 82.0, height: 42.0 });
        // A quarter from the middle, twice enlarged — the edge with it.
        let all = whole(shown, (20, 10, 20, 20), (82, 42)).unwrap();
        assert_eq!(all, Rect { x: -12.0, y: 18.0, width: 164.0, height: 84.0 });
        assert_eq!(whole(shown, (0, 0, 0, 20), (82, 42)), None, "no part at all");
        assert_eq!(whole(shown, (0, 0, 1, 1), (2, 2)), None, "a texture that is all edge");
    }

    #[test]
    fn the_layer_is_kittys() {
        assert_eq!(layer(0), Layer::OverText);
        assert_eq!(layer(7), Layer::OverText);
        assert_eq!(layer(-1), Layer::BelowText);
        assert_eq!(layer(i32::MIN / 2), Layer::BelowText);
        assert_eq!(layer(i32::MIN / 2 - 1), Layer::BelowBackground);
    }
}
