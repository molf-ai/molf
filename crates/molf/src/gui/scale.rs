//! Zoom (D159): one factor, `appearance.zoom`, over the whole window — the
//! interface's rem and every terminal's font size.
//!
//! The interface scales through the rem: GPUI Kit's `Root` sets the
//! window's rem size from the theme's font size on every frame, so the theme
//! carries `BASE_REM × zoom` and anything sized in rems follows. A size
//! written in pixels does not, which is why the interface names its sizes
//! through `rems_from_px` — Zed's own spelling of the same idea — and keeps
//! `px` for what must stay a pixel: hairlines, window bounds, hit tests.

use gpui_kit::{Pixels, Rems, Window, rems};

/// GPUI Kit's default theme font size, which none of our themes
/// overrides: the rem at 100%.
pub const BASE_REM: f32 = 16.0;

/// The mono size GPUI Kit's default theme carries, scaled the same way.
pub const BASE_MONO: f32 = 13.0;

/// The stops the zoom keys walk, as in a browser: small steps near 100%,
/// where a person fine-tunes, larger ones further out, where they present.
const STEPS: [f32; 13] = [0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];

/// Any value in the file is taken, but only between the first and the last
/// stop: at a tenth nothing is readable, at ten times nothing fits.
pub fn clamp(zoom: f32) -> f32 {
    zoom.clamp(STEPS[0], STEPS[STEPS.len() - 1])
}

/// The next stop above `current`. A value between stops, written by hand,
/// goes to the nearest stop in the direction pressed rather than by a fixed
/// amount, so the keys always land on the same values.
pub fn zoom_in(current: f32) -> f32 {
    STEPS.iter().copied().find(|stop| *stop > current + 0.001).unwrap_or(STEPS[STEPS.len() - 1])
}

pub fn zoom_out(current: f32) -> f32 {
    STEPS.iter().rev().copied().find(|stop| *stop < current - 0.001).unwrap_or(STEPS[0])
}

/// A size from the design, in pixels at 100%, that grows with the zoom.
pub fn rems_from_px(px: f32) -> Rems {
    rems(px / BASE_REM)
}

/// The same, for the few library calls that take pixels only (a dialog's
/// width, a menu's height): resolved against the window's rem now.
pub fn scaled_px(px: f32, window: &Window) -> Pixels {
    rems_from_px(px).to_pixels(window.rem_size())
}

#[allow(
    clippy::float_cmp,
    reason = "each value compared is exact by construction (a table, a file, a literal, an exact division): equality is the claim"
)]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keys_walk_the_stops_and_stop_at_the_ends() {
        assert_eq!(zoom_in(1.0), 1.1);
        assert_eq!(zoom_out(1.0), 0.9);
        assert_eq!(zoom_in(3.0), 3.0);
        assert_eq!(zoom_out(0.5), 0.5);
        // Between two stops: the nearest one in the direction pressed.
        assert_eq!(zoom_in(1.2), 1.25);
        assert_eq!(zoom_out(1.2), 1.1);
        assert_eq!(clamp(10.0), 3.0);
        assert_eq!(clamp(0.1), 0.5);
    }
}
