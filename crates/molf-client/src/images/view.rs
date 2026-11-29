//! A picture opened to be looked at alone (D365): where it lies in the
//! viewer, and what a pinch, a wheel, a drag and a double tap make of
//! that. The window's overlay and the phone's screen are one viewer, so
//! the arithmetic is one — and, being numbers, tested here.
//!
//! The picture opens whole, as large as fits, in the middle, and is never
//! smaller than that — a small picture too: shrunk below fitted it would
//! only be harder to see. Zoomed past the viewer's edges it is dragged,
//! and never further than its own edge; where it does not fill the viewer
//! it stays centred.

use super::place::Rect;

/// How many pixels of the viewer one of the picture's may cover at the
/// closest zoom: enough to count them.
const CLOSEST: f32 = 8.0;

/// How far past fitting the zoom goes for a picture so large that
/// [`CLOSEST`] is less than that.
const PAST_FIT: f32 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// The picture's own size, in its pixels.
    picture: (f32, f32),
    /// The viewer's, in its own.
    viewer: (f32, f32),
    /// Pixels of the viewer to one of the picture.
    scale: f32,
    /// Where the picture's top left corner lies in the viewer.
    origin: (f32, f32),
}

impl View {
    /// The picture whole, as large as fits, in the middle.
    pub fn fitted(picture: (u32, u32), viewer: (f32, f32)) -> Self {
        let picture = (picture.0.max(1) as f32, picture.1.max(1) as f32);
        let viewer = (viewer.0.max(1.0), viewer.1.max(1.0));
        let mut view = Self { picture, viewer, scale: 1.0, origin: (0.0, 0.0) };
        view.scale = view.fit();
        view.keep_within();
        view
    }

    /// The scale at which the whole picture just fits.
    fn fit(&self) -> f32 {
        (self.viewer.0 / self.picture.0).min(self.viewer.1 / self.picture.1)
    }

    fn is_fitted(&self) -> bool {
        (self.scale / self.fit() - 1.0).abs() < 0.01
    }

    /// The viewer changed size — the phone turned, the window was
    /// resized. A fitted picture is fitted anew; a zoomed one keeps its
    /// zoom and what was in the middle.
    pub fn resized(&mut self, viewer: (f32, f32)) {
        if !(viewer.0.is_finite() && viewer.1.is_finite()) {
            return;
        }
        let fitted = self.is_fitted();
        let middle = self.in_picture((self.viewer.0 / 2.0, self.viewer.1 / 2.0));
        self.viewer = (viewer.0.max(1.0), viewer.1.max(1.0));
        if fitted {
            self.scale = self.fit();
        }
        self.scale = self.scale.clamp(self.least(), self.most());
        self.origin = (self.viewer.0 / 2.0 - middle.0 * self.scale, self.viewer.1 / 2.0 - middle.1 * self.scale);
        self.keep_within();
    }

    /// Zoomed by `factor` — more than one is closer — with the point `at`
    /// of the viewer staying on the same point of the picture: the
    /// fingers' middle, the pointer.
    pub fn zoomed(&mut self, factor: f32, at: (f32, f32)) {
        // A gesture's arithmetic may divide by a span of nothing: one
        // number that is none would leave the picture nowhere for good.
        if !(factor.is_finite() && factor > 0.0 && at.0.is_finite() && at.1.is_finite()) {
            return;
        }
        let held = self.in_picture(at);
        self.scale = (self.scale * factor).clamp(self.least(), self.most());
        self.origin = (at.0 - held.0 * self.scale, at.1 - held.1 * self.scale);
        self.keep_within();
    }

    /// Dragged by this much of the viewer's pixels.
    pub fn panned(&mut self, by: (f32, f32)) {
        if !(by.0.is_finite() && by.1.is_finite()) {
            return;
        }
        self.origin = (self.origin.0 + by.0, self.origin.1 + by.1);
        self.keep_within();
    }

    /// A double tap or a double click at `at`: from fitted to the
    /// picture's own size there — or to twice as close as fitted, if that
    /// is closer: a picture that fits at its own size or larger would
    /// otherwise go nowhere, or away — and from anything else back to
    /// fitted.
    pub fn toggled(&mut self, at: (f32, f32)) {
        if !self.is_fitted() {
            self.scale = self.fit();
            self.keep_within();
            return;
        }
        let closer = (2.0 * self.fit()).max(1.0);
        self.zoomed(closer / self.scale, at);
    }

    /// Where the whole picture lies in the viewer.
    pub fn rect(&self) -> Rect {
        let (x, y) = self.origin;
        Rect { x, y, width: self.picture.0 * self.scale, height: self.picture.1 * self.scale }
    }

    /// How many of the picture's pixels one of the viewer's covers: what a
    /// holder of a reduced copy needs to know (`place::detail`).
    pub fn detail(&self) -> f32 {
        1.0 / self.scale
    }

    /// Whether the picture is larger than the viewer either way: a drag
    /// moves it.
    pub fn pans(&self) -> bool {
        let rect = self.rect();
        rect.width > self.viewer.0 + 0.5 || rect.height > self.viewer.1 + 0.5
    }

    fn least(&self) -> f32 {
        self.fit()
    }

    fn most(&self) -> f32 {
        CLOSEST.max(self.fit() * PAST_FIT)
    }

    /// The point of the picture under a point of the viewer.
    fn in_picture(&self, at: (f32, f32)) -> (f32, f32) {
        ((at.0 - self.origin.0) / self.scale, (at.1 - self.origin.1) / self.scale)
    }

    fn keep_within(&mut self) {
        let along = |origin: f32, size: f32, viewer: f32| {
            if size <= viewer { (viewer - size) / 2.0 } else { origin.clamp(viewer - size, 0.0) }
        };
        self.origin = (
            along(self.origin.0, self.picture.0 * self.scale, self.viewer.0),
            along(self.origin.1, self.picture.1 * self.scale, self.viewer.1),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect { x, y, width, height }
    }

    /// Whole, as large as fits, in the middle: a wide picture touches the
    /// sides, a small one is enlarged.
    #[test]
    fn a_picture_opens_whole_and_centred() {
        let wide = View::fitted((800, 400), (400.0, 600.0));
        assert_eq!(wide.rect(), rect(0.0, 200.0, 400.0, 200.0));
        assert_eq!(Some(wide.detail()), Some(2.0), "two of its pixels to one of the viewer's");
        assert!(!wide.pans());
        let small = View::fitted((100, 100), (400.0, 600.0));
        assert_eq!(small.rect(), rect(0.0, 100.0, 400.0, 400.0));
    }

    /// The point under the fingers stays where it is while the picture
    /// grows around it.
    #[test]
    fn a_zoom_keeps_the_point_under_the_fingers() {
        let mut view = View::fitted((800, 400), (400.0, 600.0));
        // The picture's point (200, 100) is at (100, 250); across, it stays
        // there. Down, the picture still fits, and stays centred.
        view.zoomed(2.0, (100.0, 250.0));
        assert_eq!(view.rect(), rect(-100.0, 100.0, 800.0, 400.0));
        assert_eq!(Some(view.detail()), Some(1.0));
        assert!(view.pans());
    }

    /// Never smaller than fitted, never closer than a pixel can be
    /// counted; and a picture larger than the viewer is dragged no
    /// further than its own edge, while the way it fits stays centred.
    #[test]
    fn zoom_and_drag_stop_at_their_ends() {
        let mut view = View::fitted((800, 400), (400.0, 600.0));
        view.zoomed(0.1, (0.0, 0.0));
        assert_eq!(view.rect(), rect(0.0, 200.0, 400.0, 200.0), "fitted is the least");
        view.zoomed(1000.0, (200.0, 300.0));
        assert_eq!(Some(view.detail()), Some(1.0 / 8.0));

        let mut view = View::fitted((800, 400), (400.0, 600.0));
        view.zoomed(2.0, (200.0, 300.0));
        view.panned((1000.0, 1000.0));
        assert_eq!(view.rect(), rect(0.0, 100.0, 800.0, 400.0), "its left edge at the viewer's; centred down");
        view.panned((-5000.0, -30.0));
        assert_eq!(view.rect(), rect(-400.0, 100.0, 800.0, 400.0), "its right edge at the viewer's");
        // A picture smaller than the viewer is fitted too, and no smaller.
        let mut tiny = View::fitted((100, 100), (400.0, 600.0));
        tiny.zoomed(0.01, (200.0, 300.0));
        assert_eq!(tiny.rect(), rect(0.0, 100.0, 400.0, 400.0));
    }

    /// A number that is none — a pinch of no span — moves nothing.
    #[test]
    fn a_gesture_that_is_no_number_moves_nothing() {
        let mut view = View::fitted((800, 400), (400.0, 600.0));
        view.zoomed(2.0, (200.0, 300.0));
        let before = view;
        view.zoomed(2.0, (f32::NAN, 300.0));
        view.zoomed(f32::INFINITY, (200.0, 300.0));
        view.panned((f32::NAN, 0.0));
        view.panned((0.0, f32::INFINITY));
        view.resized((f32::NAN, 600.0));
        assert_eq!(view, before);
    }

    /// A double tap goes from fitted to the picture's own size at the
    /// finger and back; a picture that fits at its own size or larger
    /// goes twice closer instead of nowhere, or away.
    #[test]
    fn a_double_tap_goes_between_fitted_and_the_pictures_own_size() {
        let mut view = View::fitted((800, 400), (400.0, 600.0));
        view.toggled((100.0, 250.0));
        assert_eq!(view.rect(), rect(-100.0, 100.0, 800.0, 400.0));
        view.toggled((300.0, 300.0));
        assert_eq!(view.rect(), rect(0.0, 200.0, 400.0, 200.0));
        let mut same = View::fitted((400, 400), (400.0, 600.0));
        same.toggled((200.0, 300.0));
        assert_eq!(Some(same.detail()), Some(0.5));
        // Fitted at four to one, its own size would be a step back.
        let mut tiny = View::fitted((100, 100), (400.0, 600.0));
        tiny.toggled((200.0, 300.0));
        assert_eq!(Some(tiny.detail()), Some(1.0 / 8.0));
        tiny.toggled((200.0, 300.0));
        assert_eq!(tiny.rect(), rect(0.0, 100.0, 400.0, 400.0));
    }

    /// The phone turned: a fitted picture fits the new shape; a zoomed one
    /// keeps its zoom and its middle.
    #[test]
    fn a_viewer_resized_fits_anew_or_keeps_its_zoom() {
        let mut view = View::fitted((800, 400), (400.0, 600.0));
        view.resized((600.0, 400.0));
        assert_eq!(view.rect(), rect(0.0, 50.0, 600.0, 300.0));
        let mut zoomed = View::fitted((800, 400), (400.0, 600.0));
        zoomed.zoomed(2.0, (200.0, 300.0));
        zoomed.resized((600.0, 400.0));
        assert_eq!(Some(zoomed.detail()), Some(1.0));
        assert_eq!(zoomed.rect(), rect(-100.0, 0.0, 800.0, 400.0), "the same middle");
    }
}
