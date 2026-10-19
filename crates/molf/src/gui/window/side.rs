//! The panels at the island's right: a Markdown file's preview (D449) and
//! Changes (D300), side by side in that order. Together they take no more
//! than [`SHARE`] of the island, whatever each was dragged to: the terminal
//! beside them is where the agent works, and one squeezed to a few columns
//! makes the program in it reflow into them — Claude Code keeps such frames
//! in its history. When their widths do not fit, each gives way in
//! proportion to its own, as flexbox shrinks; [`drawn`] says what that
//! comes to, for the drag.
//!
//! A drag of a panel's left edge is heard here, by the island's row, which
//! knows the island's width and both panels: the edge follows the pointer
//! up to what the other panel leaves of the share (D436, D449).

use gpui_kit::{
    AnyElement, Context, Div, IntoElement, MouseButton, Render, Stateful, Window, div, prelude::*, px, relative,
};

use crate::gui::look;

/// The most of the island's width the panels take together (D436).
pub(in crate::gui) const SHARE: f32 = 0.6;
/// The least they take, in a window too narrow for `SHARE` to leave this
/// much: one panel's rows still read there (D436). It wins over `SHARE`.
pub(in crate::gui) const NARROWEST: f32 = 240.;
/// The least a drag gives a panel.
pub(in crate::gui) const MIN_WIDTH: f32 = 300.;

/// The left edge of one of the panels, being dragged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::gui) enum Edge {
    Preview,
    Changes,
}

/// What a dragged edge shows under the pointer: nothing.
struct Nothing;

impl Render for Nothing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// The strip at a panel's left edge that drags it wider or narrower.
pub(in crate::gui) fn edge(id: &'static str, which: Edge) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .top_0()
        .bottom_0()
        .left_0()
        .w(px(look::SPLIT_GRAB))
        .cursor_col_resize()
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_drag(which, |_, _, _, cx| cx.new(|_| Nothing))
}

/// The box the open panels stand in, if any is open: as wide as they want
/// together, within `NARROWEST..=SHARE` of the island; each panel in it
/// shrinks, from its own width, in proportion to it.
pub(super) fn panels(preview: Option<AnyElement>, changes: Option<AnyElement>) -> Option<Stateful<Div>> {
    (preview.is_some() || changes.is_some()).then(|| {
        div()
            .id("side-panels")
            .debug_selector(|| "side-panels".into())
            .flex()
            .flex_none()
            .h_full()
            .max_w(relative(SHARE))
            .min_w(px(NARROWEST))
            .children(preview)
            .children(changes)
    })
}

/// The widths the panels are drawn at in an island `island` wide, `wanted`
/// the ones they keep: as kept while together they fit, else scaled to the
/// box — `SHARE` of the island, `NARROWEST` at least.
pub(super) fn drawn(wanted: [Option<f32>; 2], island: f32) -> [Option<f32>; 2] {
    let total: f32 = wanted.iter().flatten().sum();
    let room = (island * SHARE).max(NARROWEST);
    if total <= room {
        return wanted;
    }
    wanted.map(|width| width.map(|width| width * room / total))
}

/// The widths to keep — preview's and Changes' — after `which` edge was
/// dragged to `left` of the island's right edge, the island `island` wide
/// and the panels keeping `wanted`. The dragged one gets what the pointer
/// says, at least `MIN_WIDTH` and at most what the other one, as drawn,
/// leaves of the share; the other keeps what it is drawn at, so that from
/// here on what is kept is what is seen and the edge stays under the
/// pointer.
pub(super) fn dragged(which: Edge, wanted: [Option<f32>; 2], island: f32, left: f32) -> [Option<f32>; 2] {
    let [preview, changes] = drawn(wanted, island);
    let (own, other) = match which {
        Edge::Preview => (left - changes.unwrap_or(0.), changes),
        Edge::Changes => (left, preview),
    };
    let most = (island * SHARE - other.unwrap_or(0.)).max(MIN_WIDTH);
    let width = own.clamp(MIN_WIDTH, most);
    match which {
        Edge::Preview => [preview.map(|_| width), changes],
        Edge::Changes => [preview, changes.map(|_| width)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D449 after review: each panel alone kept the terminal 40% of the
    /// island, and the two together took up to 120% of it.
    #[test]
    fn two_panels_share_one_part_of_the_island() {
        assert_eq!(drawn([Some(520.), None], 1400.), [Some(520.), None], "one that fits is as it is");
        assert_eq!(drawn([Some(520.), Some(440.)], 2000.), [Some(520.), Some(440.)], "two that fit too");
        let [preview, changes] = drawn([Some(520.), Some(440.)], 500.).map(Option::unwrap);
        assert!((preview + changes - 300.).abs() < 0.01, "60% of 500: {preview} + {changes}");
        assert!((preview / changes - 520. / 440.).abs() < 0.01, "each in proportion");
        assert_eq!(drawn([None, Some(440.)], 300.), [None, Some(NARROWEST)], "the least wins over the share");
    }

    #[test]
    fn a_drag_gives_what_the_other_panel_leaves() {
        // An island of 1200: the share is 720; both drawn as kept.
        let kept = [Some(300.), Some(250.)];
        assert_eq!(dragged(Edge::Preview, kept, 1200., 250. + 320.), [Some(320.), Some(250.)], "as the pointer says");
        assert_eq!(dragged(Edge::Preview, kept, 1200., 1190.), [Some(470.), Some(250.)], "no more than 720 - 250");
        assert_eq!(dragged(Edge::Preview, kept, 1200., 300.), [Some(300.), Some(250.)], "no less than the least");
        assert_eq!(dragged(Edge::Changes, kept, 1200., 350.), [Some(300.), Some(350.)]);
        assert_eq!(dragged(Edge::Changes, kept, 1200., 500.), [Some(300.), Some(420.)], "no more than 720 - 300");
        // Drawn narrower than kept, 3/4 of it: what is drawn is kept now.
        assert_eq!(dragged(Edge::Changes, [Some(520.), Some(440.)], 1200., 300.), [Some(390.), Some(300.)]);
        assert_eq!(
            dragged(Edge::Changes, [None, Some(440.)], 1000., 900.),
            [None, Some(600.)],
            "alone, up to the share"
        );
    }
}
