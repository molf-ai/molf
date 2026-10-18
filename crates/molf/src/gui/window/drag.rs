//! Dragging a tab or a row (W5, W7): what the view keeps while the
//! gesture lasts, and where a release puts it.

use gpui_kit::{App, Context, DragMoveEvent, MouseUpEvent, Pixels, Point, Window, px};
use molf_keymap::actions::workspace as ws_actions;
use molf_layout::{GroupId, Place, WindowId, Zone, drop_zone};

use super::WindowView;
use crate::gui::shell::{self, Dragged};

impl WindowView {
    pub(super) fn begin_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus_before_drag.is_none() {
            self.focus_before_drag = window.focused(cx);
            // Escape must reach `CancelDrag`, not a focused terminal.
            window.focus(&self.root_focus, cx);
        }
    }

    pub(super) fn end_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Dragged> {
        self.hover = None;
        cx.notify();
        let dragged = shell::shell(cx).update(cx, |shell, _| shell.take_drag());
        // The drag took the focus to the root; it goes to whatever tab the
        // model selects now.
        if self.focus_before_drag.take().is_some() {
            self.refocus(window, cx);
        }
        dragged
    }

    pub(super) fn cancel_drag(&mut self, _: &ws_actions::CancelDrag, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.focus_before_drag.clone();
        cx.stop_active_drag(window);
        self.end_drag(window, cx);
        if let Some(focus) = focus {
            window.focus(&focus, cx);
        }
    }

    /// Released outside this window, which is what the root covers (W7):
    /// over another of our windows the tab joins its active group; anywhere
    /// else it becomes a window of its own at that spot.
    ///
    /// Which window is under the pointer is asked of the compositor, not
    /// worked out from window bounds: on Wayland every window's origin reads
    /// (0, 0), and on X11 the arithmetic cannot see a stranger's window lying
    /// on top. The compositor tells a window the pointer entered it only once
    /// the button is up (the press grabbed the pointer), so the answer comes a
    /// moment after the release.
    pub(super) fn drop_outside(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.end_drag(window, cx) else { return };
        let area = window.viewport_size();
        let p = event.position;
        if p.x >= px(0.) && p.y >= px(0.) && p.x < area.width && p.y < area.height {
            return;
        }
        let origin = window.bounds().origin;
        let (x, y) = (f32::from(origin.x + p.x), f32::from(origin.y + p.y));
        let size = window.bounds().size;
        let (width, height) = (f32::from(size.width), f32::from(size.height));
        let here = self.id;
        cx.spawn(async move |_, cx| {
            let mut target = None;
            for _ in 0..HOVER_CHECKS {
                cx.background_executor().timer(HOVER_CHECK_EVERY).await;
                target = cx.update(|cx| hovered_window(here, cx));
                if target.is_some() {
                    break;
                }
            }
            cx.update(|cx| {
                shell::later(cx, move |shell, cx| {
                    let place = match target {
                        Some(other) => Place::Window(other),
                        // The tab's strip lands under the cursor: the strip of
                        // the top-left card, past the macOS buttons (D287).
                        None => {
                            use crate::gui::look::{GAP, STRIP_HEIGHT, STRIP_INSET, TRAFFIC_LIGHTS_SPACE};
                            let (dx, dy) = (TRAFFIC_LIGHTS_SPACE + 40.0, GAP + 1.0 + STRIP_INSET + STRIP_HEIGHT / 2.0);
                            #[allow(unused_mut, reason = "moved onto the display on Windows only")]
                            let mut bounds = molf_layout::Bounds { x: x - dx, y: y - dy, width, height };
                            #[cfg(windows)]
                            onto_display(&mut bounds, (x, y), cx);
                            Place::NewWindow { bounds: Some(bounds) }
                        }
                    };
                    shell.drop_at(drag, place, cx);
                })
            });
        })
        .detach();
    }

    /// A tab let go over the list: the list takes every drop there (see
    /// `SessionList`), and hands a tab on to the group it stands in, with the
    /// zone the group already worked out.
    pub(in crate::gui) fn drop_on_list(&mut self, drag: &Dragged, window: &mut Window, cx: &mut Context<Self>) {
        let group = shell::shell(cx).read(cx).model().window(self.id).and_then(|w| {
            let tab = w.list_tab()?;
            w.groups().find(|g| g.tabs().iter().any(|t| t.id == tab)).map(|g| g.id)
        });
        match group {
            Some(group) => self.drop_on_group(group, false, drag, window, cx),
            None => drop(self.end_drag(window, cx)),
        }
    }

    pub(super) fn drop_on_group(
        &mut self,
        group: GroupId,
        shows_list: bool,
        drag: &Dragged,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A row let go over the list is the list's (D115); the list takes it
        // before the group does, and this is only the fallback.
        if shows_list && matches!(drag, Dragged::Session(_)) {
            self.end_drag(window, cx);
            return;
        }
        let zone = match self.hover {
            Some((g, zone)) if g == group => zone,
            _ => Zone::Center,
        };
        let dragged = *drag;
        self.end_drag(window, cx);
        let place = match zone {
            Zone::Center => Place::Group { group, index: None },
            Zone::Edge(side) => Place::Edge { group, side },
        };
        shell::later(cx, move |shell, cx| shell.drop_at(dragged, place, cx));
    }

    /// Let go in a gap of a strip: before the `index`-th tab, past the end
    /// after the last, or on the line between the sections (D123).
    pub(super) fn drop_on_strip(
        &mut self,
        group: GroupId,
        index: usize,
        on_line: bool,
        drag: &Dragged,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dragged = *drag;
        self.end_drag(window, cx);
        shell::later(cx, move |shell, cx| shell.drop_in_strip(dragged, group, index, on_line, cx));
    }

    pub(super) fn hover_group(
        &mut self,
        group: GroupId,
        shows_list: bool,
        event: &DragMoveEvent<Dragged>,
        cx: &mut Context<Self>,
    ) {
        let b = event.bounds;
        let p = event.event.position;
        // Over the list a row shows where it lands in the list, not a zone
        // of the layout: the top quarter of the list's group — its pinned
        // section — read as "split above" (D115).
        let own_row = shows_list && matches!(event.drag(cx), Dragged::Session(_));
        let next = if b.contains(&p) && !own_row {
            let local: Point<Pixels> = p - b.origin;
            Some((
                group,
                drop_zone(f32::from(b.size.width), f32::from(b.size.height), f32::from(local.x), f32::from(local.y)),
            ))
        } else if self.hover.is_some_and(|(g, _)| g == group) {
            None
        } else {
            return;
        };
        if next != self.hover {
            self.hover = next;
            cx.notify();
        }
    }
}

/// How long a drop outside the window waits to hear which of our windows
/// the pointer entered: the enter follows the release within a round trip to
/// the compositor; nothing heard by then means no window of ours is there.
const HOVER_CHECKS: u32 = 10;
const HOVER_CHECK_EVERY: std::time::Duration = std::time::Duration::from_millis(20);

/// Moves `bounds` onto the display under `at`, as far as it must and no
/// further. GPUI on Windows opens a window whose middle is off every display
/// at that display's default bounds instead — the whole screen, under a tab
/// let go near its edge (seen in the live layer); elsewhere the window may
/// stand partly off the screen, as W7 places it.
#[cfg(windows)]
fn onto_display(bounds: &mut molf_layout::Bounds, at: (f32, f32), cx: &App) {
    let point = gpui_kit::point(px(at.0), px(at.1));
    let Some(display) = cx.displays().into_iter().find(|display| display.bounds().contains(&point)) else {
        return;
    };
    let area = display.bounds();
    let (left, top) = (f32::from(area.origin.x), f32::from(area.origin.y));
    let (right, bottom) = (left + f32::from(area.size.width), top + f32::from(area.size.height));
    bounds.x = bounds.x.min(right - bounds.width).max(left);
    bounds.y = bounds.y.min(bottom - bounds.height).max(top);
}

/// The one of our windows, other than `except`, that the pointer is over.
fn hovered_window(except: WindowId, cx: &mut App) -> Option<WindowId> {
    let shell = shell::shell(cx);
    let candidates: Vec<(WindowId, gpui_kit::AnyWindowHandle)> = {
        let shell = shell.read(cx);
        shell
            .model()
            .windows()
            .iter()
            .filter(|w| w.id != except)
            .filter_map(|w| Some((w.id, shell.handle(w.id)?)))
            .collect()
    };
    candidates
        .into_iter()
        .find_map(|(id, handle)| handle.update(cx, |_, window, _| under_pointer(window)).ok()?.then_some(id))
}

/// Whether the pointer is over `window`, as the platform tells it. GPUI's
/// hover on Linux and macOS (D83). On Windows the hover follows a mouse
/// move, and a hand that lets go without moving leaves none — seen in the
/// live layer, where the tab went to a window of its own: Windows itself
/// is asked there, which window is topmost at the pointer, a stranger's
/// included (D281).
fn under_pointer(window: &gpui_kit::Window) -> bool {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::{
            Foundation::POINT,
            UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, GetCursorPos, WindowFromPoint},
        };
        // The trait's, not GPUI's own `window_handle`, which is its id.
        let Ok(handle) = HasWindowHandle::window_handle(window) else { return false };
        let RawWindowHandle::Win32(ours) = handle.as_raw() else { return false };
        let mut at = POINT { x: 0, y: 0 };
        // SAFETY: plain queries about the pointer and the window under it.
        let root = unsafe {
            GetCursorPos(&mut at);
            GetAncestor(WindowFromPoint(at), GA_ROOT)
        };
        root as isize == ours.hwnd.get()
    }
    #[cfg(not(windows))]
    window.is_window_hovered()
}
