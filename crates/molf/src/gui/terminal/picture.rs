//! Pictures on the grid (T16, D363), as this window draws them: what a
//! frame is handed for each placement, and the edge a texture carries.
//!
//! Where a placement lands in a client's own cells and which pass of a
//! frame draws it is every client's arithmetic, the phone's too:
//! `molf_client::images::place`.

use std::sync::Arc;

use gpui_kit::RenderImage;
pub use molf_client::images::place::{Layer, Rect, SHOWN_AFTER, layer, place, under_where};
use molf_proto::Placement;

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

/// Where the whole texture, `texture` pixels wide and high with its
/// [`EDGE`] around the picture, would lie for the part a placement shows
/// (`source`: x, y, width, height in the picture's own pixels) to cover
/// `shown`. GPUI draws a part of an image by being told where all of it
/// would be and what of that is to be seen. `None` when the part is no
/// part of the picture.
pub fn whole(shown: Rect, source: (u32, u32, u32, u32), texture: (u32, u32)) -> Option<Rect> {
    if texture.0 <= 2 * EDGE || texture.1 <= 2 * EDGE {
        return None;
    }
    molf_client::images::place::whole(shown, source, (texture.0 - 2 * EDGE, texture.1 - 2 * EDGE), EDGE)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All of a picture shown at one screen pixel for two of its own: its
    /// texture, an edge wider each way, lies half a screen pixel beyond
    /// the cells all around.
    #[test]
    fn a_whole_texture_lies_its_edge_beyond_the_cells() {
        let cells = Rect { x: 30.0, y: 40.0, width: 40.0, height: 40.0 };
        assert_eq!(whole(cells, (0, 0, 80, 80), (82, 82)), Some(Rect { x: 29.5, y: 39.5, width: 41.0, height: 41.0 }));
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
}
