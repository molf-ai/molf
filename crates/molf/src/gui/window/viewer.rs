//! A picture opened to be looked at alone (D365): a layer over the whole
//! window, as `ssh`'s question is a sheet in it — not a window of the
//! desktop's.
//!
//! Which picture is the shell's to say (`Shell::viewed_picture`): it keeps
//! the texture alive while this layer paints it. Where the picture lies —
//! fitted, zoomed about a point, dragged no further than its edge — is
//! `molf_client::images::view::View`, the phone's viewer too; here are the
//! gestures and keys that become its operations, and the frame.
//!
//! `View` counts in the pixels of the display, not the window's: a picture
//! at its own size is one of its pixels to one of the screen's, whatever
//! the scale of the window.

use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    AnyElement, Bounds, Context, CursorStyle, FocusHandle, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PinchEvent, Pixels, Point, RenderImage, Role, ScrollDelta, ScrollWheelEvent, Size, Window, canvas, fill, point,
    prelude::*, px, size,
};
use molf_client::images::{place, view::View};
use molf_keymap::actions::pictures as actions;

use super::WindowView;
use crate::gui::{control::control, shell, terminal::picture_edge as EDGE};
use crate::t;

/// What one press of a zoom key zooms by.
const KEY_STEP: f32 = 1.25;

/// What one notch of a wheel zooms by.
const NOTCH: f32 = 1.2;

/// How much travel of a trackpad is worth a notch of a wheel.
const NOTCH_PIXELS: f32 = 40.0;

/// What a turn of the wheel zooms by: up is closer.
fn wheel_factor(delta: ScrollDelta) -> f32 {
    let notches = match delta {
        ScrollDelta::Lines(delta) => delta.y,
        ScrollDelta::Pixels(delta) => f32::from(delta.y) / NOTCH_PIXELS,
    };
    NOTCH.powf(notches)
}

/// The viewer as its last frame laid it out: what a gesture is measured
/// against. A listener has no bounds of its own.
#[derive(Clone, Copy)]
struct Laid {
    /// Where the layer is in the window, and how large.
    bounds: Bounds<Pixels>,
    /// Pixels of the display to one of the window's.
    scale: f32,
    /// The picture's own size.
    picture: (u32, u32),
    view: View,
}

impl Laid {
    fn new(bounds: Bounds<Pixels>, scale: f32, picture: (u32, u32), before: Option<Laid>) -> Self {
        let viewer = Self::viewer(bounds.size, scale);
        let view = match before {
            Some(before) if (before.bounds.size, before.scale) == (bounds.size, scale) => before.view,
            // The window was resized, or moved to another display.
            Some(mut before) => {
                before.view.resized(viewer);
                before.view
            }
            None => View::fitted(picture, viewer),
        };
        Self { bounds, scale, picture, view }
    }

    fn viewer(size: Size<Pixels>, scale: f32) -> (f32, f32) {
        (f32::from(size.width) * scale, f32::from(size.height) * scale)
    }

    /// A position in the window as a point of the viewer.
    fn at(&self, position: Point<Pixels>) -> (f32, f32) {
        let within = position - self.bounds.origin;
        (f32::from(within.x) * self.scale, f32::from(within.y) * self.scale)
    }

    fn middle(&self) -> (f32, f32) {
        let (width, height) = Self::viewer(self.bounds.size, self.scale);
        (width / 2.0, height / 2.0)
    }

    fn on_picture(&self, (x, y): (f32, f32)) -> bool {
        let rect = self.view.rect();
        x >= rect.x && x < rect.x + rect.width && y >= rect.y && y < rect.y + rect.height
    }

    /// A rectangle of the viewer in the window.
    fn in_window(&self, rect: place::Rect) -> Bounds<Pixels> {
        Bounds::new(
            point(self.bounds.origin.x + px(rect.x / self.scale), self.bounds.origin.y + px(rect.y / self.scale)),
            size(px(rect.width / self.scale), px(rect.height / self.scale)),
        )
    }
}

/// What a key of the viewer does to where the picture lies.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Key {
    Closer,
    Further,
    Fit,
}

impl Laid {
    /// A key has no pointer: it zooms about the middle.
    fn key(&mut self, key: Key) {
        match key {
            Key::Closer => self.view.zoomed(KEY_STEP, self.middle()),
            Key::Further => self.view.zoomed(1.0 / KEY_STEP, self.middle()),
            Key::Fit => self.view = View::fitted(self.picture, Self::viewer(self.bounds.size, self.scale)),
        }
    }
}

pub(super) struct Viewer {
    /// The picture this was opened for: another one is another viewer.
    picture: Arc<RenderImage>,
    focus: FocusHandle,
    /// Where the keyboard was: it goes back there.
    focus_before: Option<FocusHandle>,
    /// Written by the frame, moved by the gestures.
    laid: Rc<Cell<Option<Laid>>>,
    /// Where the pointer last was in a drag: a press that began on the
    /// picture and still lasts.
    grab: Option<Point<Pixels>>,
    /// The press began beside the picture: its release closes the viewer.
    /// The release of the click that opened it began on no part of it.
    beside: bool,
}

impl WindowView {
    /// The picture's layer, while the shell says this window shows one.
    pub(super) fn viewer_layer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(picture) = shell::shell(cx).read(cx).viewed_picture(self.id).cloned() else {
            // Closed from elsewhere.
            if let Some(viewer) = self.viewer.take() {
                self.focus_after(viewer, window, cx);
            }
            return None;
        };
        if self.viewer.as_ref().is_none_or(|viewer| !Arc::ptr_eq(&viewer.picture, &picture)) {
            let focus = cx.focus_handle();
            let focus_before = match self.viewer.take() {
                Some(before) => before.focus_before,
                None => window.focused(cx),
            };
            window.focus(&focus, cx);
            self.viewer = Some(Viewer { picture, focus, focus_before, laid: Rc::default(), grab: None, beside: false });
        }
        let viewer = self.viewer.as_ref()?;
        let (laid, picture) = (viewer.laid.clone(), viewer.picture.clone());
        let texture = picture.size(0);
        let own = (
            (texture.width.0.max(0) as u32).saturating_sub(2 * EDGE),
            (texture.height.0.max(0) as u32).saturating_sub(2 * EDGE),
        );
        let theme = cx.theme();
        // A dark ground in a light theme too, and still the theme's: the
        // darker of its background and its text. Opaque — nothing of the
        // terminal shows through a picture that is partly clear.
        let ground = gpui_kit::Hsla {
            a: 1.0,
            ..if theme.background.l <= theme.foreground.l { theme.background } else { theme.foreground }
        };
        let drags = viewer.laid.get().is_some_and(|laid| laid.view.pans());
        let frame = canvas(
            {
                let laid = laid.clone();
                move |bounds, window, _| {
                    let now = Laid::new(bounds, window.scale_factor(), own, laid.get());
                    laid.set(Some(now));
                    now
                }
            },
            move |bounds, laid, window, _| {
                window.paint_quad(fill(bounds, ground));
                let rect = laid.view.rect();
                // The texture carries the picture's edge around it.
                let Some(whole) = place::whole(rect, (0, 0, own.0, own.1), own, EDGE) else { return };
                window.with_content_mask(Some(gpui_kit::ContentMask { bounds }), |window| {
                    let outcome = window.paint_image(
                        laid.in_window(rect),
                        laid.in_window(whole),
                        gpui_kit::Corners::default(),
                        picture,
                        0,
                        false,
                    );
                    if let Err(error) = outcome {
                        tracing::debug!("a picture was not painted: {error}");
                    }
                });
            },
        )
        .size_full();
        let layer = control(Role::Image, t!("picture-viewer"))
            .key_context("PictureViewer")
            .track_focus(&viewer.focus)
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            // Nothing under it hears the mouse: the viewer is all there is
            // until it closes.
            .occlude()
            .cursor(if drags { CursorStyle::OpenHand } else { CursorStyle::Arrow })
            .on_action(cx.listener(|this, _: &actions::ZoomIn, _, cx| this.viewer_key(Key::Closer, cx)))
            .on_action(cx.listener(|this, _: &actions::ZoomOut, _, cx| this.viewer_key(Key::Further, cx)))
            .on_action(cx.listener(|this, _: &actions::Fit, _, cx| this.viewer_key(Key::Fit, cx)))
            .on_action(cx.listener(|this, _: &actions::Close, window, cx| this.close_viewer(window, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::viewer_pressed))
            .on_mouse_move(cx.listener(Self::viewer_dragged))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::viewer_released))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::viewer_released))
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, _, cx| {
                // With the modifier or without: there is nothing here for a
                // wheel to scroll.
                let factor = wheel_factor(event.delta);
                this.view_moved(cx, |laid| laid.view.zoomed(factor, laid.at(event.position)));
            }))
            .on_pinch(cx.listener(|this, event: &PinchEvent, _, cx| {
                this.view_moved(cx, |laid| laid.view.zoomed(1.0 + event.delta, laid.at(event.position)));
            }))
            .child(frame);
        Some(layer.into_any_element())
    }

    /// A gesture or a key moved the picture.
    fn view_moved(&mut self, cx: &mut Context<Self>, by: impl FnOnce(&mut Laid)) {
        let Some(viewer) = &self.viewer else { return };
        // Before its first frame there is nothing to move.
        let Some(mut laid) = viewer.laid.get() else { return };
        by(&mut laid);
        viewer.laid.set(Some(laid));
        cx.notify();
    }

    fn viewer_key(&mut self, key: Key, cx: &mut Context<Self>) {
        self.view_moved(cx, |laid| laid.key(key));
    }

    fn viewer_pressed(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(viewer) = &mut self.viewer else { return };
        let Some(laid) = viewer.laid.get() else { return };
        let at = laid.at(event.position);
        viewer.grab = None;
        viewer.beside = !laid.on_picture(at);
        if viewer.beside {
            return;
        }
        if event.click_count == 2 {
            return self.view_moved(cx, |laid| laid.view.toggled(at));
        }
        viewer.grab = Some(event.position);
    }

    fn viewer_dragged(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(viewer) = &mut self.viewer else { return };
        if event.pressed_button != Some(MouseButton::Left) {
            viewer.grab = None;
            return;
        }
        let Some(from) = viewer.grab.replace(event.position) else { return };
        let by = event.position - from;
        self.view_moved(cx, |laid| laid.view.panned((f32::from(by.x) * laid.scale, f32::from(by.y) * laid.scale)));
    }

    fn viewer_released(&mut self, _: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(viewer) = &mut self.viewer else { return };
        viewer.grab = None;
        if std::mem::take(&mut viewer.beside) {
            self.close_viewer(window, cx);
        }
    }

    /// `Escape`, or a click beside the picture: the terminal is as it was,
    /// and has the keyboard again.
    fn close_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(viewer) = self.viewer.take() else { return };
        self.focus_after(viewer, window, cx);
        let here = self.id;
        shell::later(cx, move |shell, cx| shell.close_picture(here, cx));
        cx.notify();
    }

    fn focus_after(&mut self, viewer: Viewer, window: &mut Window, cx: &mut Context<Self>) {
        match viewer.focus_before {
            Some(before) => window.focus(&before, cx),
            None => self.refocus(window, cx),
        }
    }

    /// Whether a picture is open over this window: the keyboard is its own
    /// until it closes.
    pub(super) fn viewing(&self) -> bool {
        self.viewer.is_some()
    }

    /// Where the picture lies in the viewer, in the display's pixels: x, y,
    /// width, height.
    #[cfg(test)]
    pub(crate) fn viewed_at(&self) -> Option<(f32, f32, f32, f32)> {
        let rect = self.viewer.as_ref()?.laid.get()?.view.rect();
        Some((rect.x, rect.y, rect.width, rect.height))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn laid(picture: (u32, u32), viewer: (f32, f32), scale: f32) -> Laid {
        let bounds = Bounds::new(point(px(10.), px(20.)), size(px(viewer.0), px(viewer.1)));
        Laid::new(bounds, scale, picture, None)
    }

    /// Where the picture lies, to a hundredth of a pixel: a zoom there and
    /// back is the same place but for the arithmetic.
    fn rect(laid: &Laid) -> (f32, f32, f32, f32) {
        let rect = laid.view.rect();
        let round = |value: f32| (value * 100.0).round() / 100.0 + 0.0;
        (round(rect.x), round(rect.y), round(rect.width), round(rect.height))
    }

    /// The keys are `View`'s operations about the middle: closer and
    /// further by a step, and back to whole.
    #[test]
    fn the_keys_zoom_about_the_middle_and_fit() {
        let mut laid = laid((800, 400), (400.0, 600.0), 1.0);
        assert_eq!(rect(&laid), (0.0, 200.0, 400.0, 200.0), "opened whole, in the middle");
        laid.key(Key::Closer);
        assert_eq!(rect(&laid), (-50.0, 175.0, 500.0, 250.0), "a quarter larger, the middle where it was");
        laid.key(Key::Further);
        assert_eq!(rect(&laid), (0.0, 200.0, 400.0, 200.0));
        laid.key(Key::Further);
        assert_eq!(rect(&laid), (0.0, 200.0, 400.0, 200.0), "never smaller than whole");
        laid.key(Key::Closer);
        laid.key(Key::Closer);
        laid.key(Key::Fit);
        assert_eq!(rect(&laid), (0.0, 200.0, 400.0, 200.0));
    }

    /// A pointer is told in the window's pixels and the picture counted in
    /// the display's: on a display of two to one, a picture at its own size
    /// covers half as many of the window's.
    #[test]
    fn the_picture_is_counted_in_the_displays_pixels() {
        let laid = laid((400, 300), (400.0, 600.0), 2.0);
        assert_eq!(rect(&laid), (0.0, 300.0, 800.0, 600.0), "fitted to 800 by 1200 of the display");
        assert_eq!(laid.at(point(px(110.), px(220.))), (200.0, 400.0), "from the layer's corner, doubled");
        assert!(laid.on_picture(laid.at(point(px(110.), px(220.)))));
        assert!(!laid.on_picture(laid.at(point(px(110.), px(100.)))), "beside it: the ground");
        let whole = laid.in_window(laid.view.rect());
        assert_eq!(whole, Bounds::new(point(px(10.), px(170.)), size(px(400.), px(300.))));
    }

    /// The window resized: a fitted picture fits the new size, and the
    /// same size again changes nothing.
    #[test]
    fn a_resized_window_lays_the_picture_out_anew() {
        let first = laid((800, 400), (400.0, 600.0), 1.0);
        let same = Laid::new(first.bounds, 1.0, first.picture, Some(first));
        assert_eq!(rect(&same), rect(&first));
        let wider = Bounds::new(first.bounds.origin, size(px(600.), px(400.)));
        let resized = Laid::new(wider, 1.0, first.picture, Some(first));
        assert_eq!(rect(&resized), (0.0, 50.0, 600.0, 300.0));
    }

    /// A notch of a wheel up is a step closer, down the same step back; a
    /// trackpad's travel is worth a notch for every forty pixels.
    #[test]
    fn a_wheel_zooms_by_its_notches() {
        let lines = |y: f32| wheel_factor(ScrollDelta::Lines(point(0.0, y)));
        let pixels = |y: f32| wheel_factor(ScrollDelta::Pixels(point(px(0.), px(y))));
        assert_eq!((lines(1.0), pixels(40.0)), (NOTCH, NOTCH));
        assert!((lines(1.0) * lines(-1.0) - 1.0).abs() < 1e-6);
        assert_eq!((lines(0.0), pixels(0.0)), (1.0, 1.0), "a sideways turn is none");
    }
}
