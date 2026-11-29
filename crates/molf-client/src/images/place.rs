//! Pictures on the grid (T16, D363): where a placement lands in a client's
//! own cells, and in which pass of a frame it is drawn.
//!
//! The daemon says where a picture stands in cells and how large it is in
//! the pixels of the cell it counted with — the cell of whoever typed
//! last, which need not be this client's. Here those pixels are stretched
//! by this client's cell over that one, each way, so the picture covers
//! the same cells in every window and on every phone that shows the
//! session, whatever its font. No window and no toolkit in the arithmetic:
//! it is the same for every frame and every client, and tested as numbers.

use molf_proto::Placement;

/// How long a picture may be on its way before a client says so. On the
/// daemon's own machine it is there in less, and a frame that flashed up
/// and went would be the only thing seen of the wait.
pub const SHOWN_AFTER: std::time::Duration = std::time::Duration::from_millis(150);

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

/// A rectangle in the client's pixels, from the top left corner of the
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
    // This client's pixels per pixel of the daemon's cell, each way: a
    // client with the same cell draws at one to one.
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

/// Where the whole of a picture `size` pixels wide and high would lie for
/// the part a placement shows (`source`: x, y, width, height in the
/// picture's own pixels) to cover `shown` — with `edge` more pixels around
/// it, for a client whose texture carries them. Every toolkit draws a part
/// of an image this way or can: told where all of it would be, and clipped
/// to what is to be seen; and stated so, the answer does not depend on how
/// many pixels the client really keeps of the picture. `None` when the
/// part is no part of the picture.
pub fn whole(shown: Rect, source: (u32, u32, u32, u32), size: (u32, u32), edge: u32) -> Option<Rect> {
    let (x, y, width, height) = source;
    if width == 0 || height == 0 || size.0 == 0 || size.1 == 0 {
        return None;
    }
    let (across, down) = (shown.width / width as f32, shown.height / height as f32);
    // The picture begins `edge` into what is drawn.
    Some(Rect {
        x: shown.x - (x + edge) as f32 * across,
        y: shown.y - (y + edge) as f32 * down,
        width: (size.0 + 2 * edge) as f32 * across,
        height: (size.1 + 2 * edge) as f32 * down,
    })
}

/// How many of the picture's own pixels one pixel of this client covers
/// where `placement` draws it, the lesser of the two ways: what a client
/// that keeps a reduced copy may reduce it by and lose nothing a person
/// sees. `None` for a placement that shows nothing.
pub fn detail(placement: &Placement, cell: (f32, f32)) -> Option<f32> {
    let shown = place(placement, 0, cell).shown;
    let (.., width, height) = placement.source;
    if width == 0 || height == 0 || shown.width <= 0.0 || shown.height <= 0.0 {
        return None;
    }
    Some((width as f32 / shown.width).min(height as f32 / shown.height))
}

/// The placement under a point of the client's grid — `x` and `y` in its
/// pixels from the top left corner of absolute row `top` — for a client
/// that lets a person point at a picture. The one drawn last there: the
/// highest layer, and within it the later of `placements`, which is the
/// order a frame draws them in. A picture is where its pixels are shown,
/// not all over the cells it covers.
///
/// A picture under the cells' backgrounds is not pointed at (D365): it is
/// the wallpaper of whatever stands over it, and one that fills the screen
/// would take every click meant for the text.
pub fn under(placements: &[Placement], point: (f32, f32), top: u64, cell: (f32, f32)) -> Option<&Placement> {
    under_where(placements, point, top, cell, |_| true)
}

/// [`under`], among the placements `seen` says a person sees: a client
/// that draws nothing for some of them — a picture it has not got, one the
/// daemon has no more — leaves those out before the top one is chosen, or
/// what is not there would hide what is.
pub fn under_where(
    placements: &[Placement],
    (x, y): (f32, f32),
    top: u64,
    cell: (f32, f32),
    seen: impl Fn(&Placement) -> bool,
) -> Option<&Placement> {
    let within = |placement: &&Placement| {
        let shown = place(placement, top, cell).shown;
        x >= shown.x && x < shown.x + shown.width && y >= shown.y && y < shown.y + shown.height
    };
    let pointed = |placement: &&Placement| layer(placement.z) != Layer::BelowBackground && seen(placement);
    // The last of the highest: `max_by_key` keeps the later of equals.
    placements.iter().filter(pointed).filter(within).max_by_key(|placement| layer(placement.z) == Layer::OverText)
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
        // All of it is shown: the whole picture lies exactly on the cells,
        // however many pixels are kept of it.
        assert_eq!(whole(at.shown, (0, 0, 80, 80), (80, 80), 0), Some(at.cells));
    }

    /// Another font, another display: the picture is stretched by this
    /// client's cell over the daemon's, each way, and so covers the same
    /// cells.
    #[test]
    fn a_client_with_another_cell_covers_the_same_cells() {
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
        // one to one.
        let all = whole(shown, (40, 0, 40, 40), (80, 40), 0).unwrap();
        assert_eq!(all, Rect { x: -10.0, y: 40.0, width: 80.0, height: 40.0 });
        // A quarter from the middle, twice enlarged.
        let all = whole(shown, (20, 10, 20, 20), (80, 40), 0).unwrap();
        assert_eq!(all, Rect { x: -10.0, y: 20.0, width: 160.0, height: 80.0 });
        // With an edge around it, the whole begins that much further out.
        let all = whole(shown, (40, 0, 40, 40), (80, 40), 1).unwrap();
        assert_eq!(all, Rect { x: -11.0, y: 39.0, width: 82.0, height: 42.0 });
        assert_eq!(whole(shown, (0, 0, 0, 20), (80, 40), 0), None, "no part at all");
        assert_eq!(whole(shown, (0, 0, 1, 1), (0, 0), 1), None, "no picture at all");
    }

    /// Pointing at a picture finds the one a person sees there: the one on
    /// top where two overlap, only where its pixels are, and also the part
    /// that shows of one begun above the first row.
    #[test]
    fn the_picture_under_a_point_is_the_one_drawn_on_top_there() {
        let cell = (10.0, 20.0);
        // Row 12, columns 3 to 7, forty pixels down.
        let below = Placement { image: 1, z: -1, ..placement() };
        // Over its right half and further right, drawn after it.
        let over = Placement { image: 2, col: 5, z: 0, ..placement() };
        let under_text = Placement { image: 3, col: 5, z: -1, ..placement() };
        let all = [over, below, under_text];
        let at = |x: f32, y: f32| under(&all, (x, y), 12, cell).map(|placement| placement.image);
        assert_eq!(at(35.0, 10.0), Some(1), "only the first is there");
        assert_eq!(at(55.0, 10.0), Some(2), "the layer over the text wins, whatever the order");
        assert_eq!(at(85.0, 10.0), Some(2));
        assert_eq!(at(95.0, 10.0), None, "right of both");
        assert_eq!(at(35.0, 45.0), None, "below them");
        assert_eq!(
            under(&[below, under_text], (55.0, 10.0), 12, cell).map(|p| p.image),
            Some(3),
            "the later of a layer"
        );

        // What the client draws nothing for hides nothing.
        let seen = |x: f32, seen: fn(&Placement) -> bool| {
            under_where(&all, (x, 10.0), 12, cell, seen).map(|placement| placement.image)
        };
        assert_eq!(seen(55.0, |placement| placement.image != 2), Some(3));
        assert_eq!(seen(85.0, |placement| placement.image == 1), None);
        // Under the cells' backgrounds a picture is wallpaper: not pointed
        // at, and the one over it is.
        let wallpaper = Placement { image: 4, z: i32::MIN, ..placement() };
        assert_eq!(under(&[wallpaper], (35.0, 10.0), 12, cell), None);
        assert_eq!(under(&[below, wallpaper], (35.0, 10.0), 12, cell).map(|p| p.image), Some(1));

        // Seen from row 13, its first row is above the frame: the second
        // is at the top, and a point above the frame is in no picture.
        assert_eq!(under(&[below], (35.0, 5.0), 13, cell).map(|p| p.image), Some(1));
        assert_eq!(under(&[below], (35.0, 25.0), 13, cell), None);
        // A picture that does not fill its cells is not under a point in
        // the rest of them.
        let narrow = Placement { size: (20, 40), ..placement() };
        assert_eq!(under(&[narrow], (45.0, 10.0), 12, cell).map(|p| p.image), Some(1));
        assert_eq!(under(&[narrow], (55.0, 10.0), 12, cell), None);
    }

    #[test]
    fn the_layer_is_kittys() {
        assert_eq!(layer(0), Layer::OverText);
        assert_eq!(layer(7), Layer::OverText);
        assert_eq!(layer(-1), Layer::BelowText);
        assert_eq!(layer(i32::MIN / 2), Layer::BelowText);
        assert_eq!(layer(i32::MIN / 2 - 1), Layer::BelowBackground);
    }

    /// Eighty pixels of picture over forty of screen is two to one; a
    /// client with a cell twice as large draws them one to one; and of two
    /// ways the lesser counts, or the picture would lose pixels that way.
    #[test]
    fn the_detail_is_the_pictures_pixels_to_a_pixel_drawn() {
        assert_eq!(detail(&placement(), (10.0, 20.0)), Some(2.0));
        assert_eq!(detail(&placement(), (20.0, 40.0)), Some(1.0));
        let wide = Placement { source: (0, 0, 320, 80), ..placement() };
        assert_eq!(detail(&wide, (10.0, 20.0)), Some(2.0));
        // A part of the picture drawn over the same cells is drawn larger.
        let part = Placement { source: (0, 0, 20, 20), ..placement() };
        assert_eq!(detail(&part, (10.0, 20.0)), Some(0.5));
        assert_eq!(detail(&Placement { size: (0, 40), ..placement() }, (10.0, 20.0)), None);
        assert_eq!(detail(&Placement { source: (0, 0, 0, 80), ..placement() }, (10.0, 20.0)), None);
    }
}
