//! Does a drag survive leaving the window?
//!
//! The requirement (W10–W12) is that a tab can be dragged out of its window and
//! become a window of its own, and dragged back into another one. GPUI's
//! drag-and-drop lives inside a single window, and its platform-level outbound
//! drag carries files only (`ExternalDragPayload::Files`) on Wayland and macOS.
//! So the mechanism has to be ours — and before designing it, one fact decides
//! everything:
//!
//!   **while a mouse button is held, does the window keep receiving mouse
//!   moves after the cursor has left it, and does it receive the mouse up?**
//!
//! If yes, the whole feature is arithmetic: we know every window's bounds in
//! global coordinates (`Window::bounds()`), so we know which window the cursor
//! is over, and the tab moves inside one process. If no, we need a platform
//! grab and the answer differs per platform.
//!
//! Two windows are opened at known positions so the second question can be
//! asked too: does a window get events from a drag that started in another one.
//!
//! Environment:
//!   MOLF_QUIT_MS=<ms>   quit after N milliseconds (the harness always sets it)

use std::time::Duration;

mod tab;

use std::{cell::Cell, rc::Rc};

use tab::Tab;

use gpui::{
    App, AppContext as _, Bounds, Context, DispatchPhase, Entity, HitboxBehavior, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, Window, WindowBounds, WindowOptions, canvas, div,
    point, prelude::*, px, rgb, size,
};
use gpui_platform::application;

struct Surface {
    index: usize,
    /// The tabs this window shows. A window does not own them — it lists them,
    /// and moving a tab is moving an entry between two lists.
    tabs: Vec<Entity<Tab>>,
    /// Set while a button is held in *this* window, so the log can tell a drag
    /// apart from an idle move.
    dragging: Rc<Cell<bool>>,
    /// Whether the pointer is captured on mouse down.
    ///
    /// The two runs are the experiment. `div`'s own `on_mouse_move` fires only
    /// while `hitbox.is_hovered(window)` — which is false once the cursor
    /// leaves — so a naive test cannot tell "the platform sent nothing" from
    /// "GPUI filtered it out". Listening at the window level separates the two,
    /// and `capture_pointer` makes `is_hovered` return true regardless
    /// (`window.rs:774`).
    capture: bool,
}

impl Surface {
    /// Where the cursor is on the desktop, not in the window.
    ///
    /// `Window::bounds()` is documented as global and may span displays, and
    /// `mouse_position()` is window-relative — so this is the whole coordinate
    /// story, and it is the same on every platform.
    fn global(window: &Window, local: Point<Pixels>) -> Point<Pixels> {
        let origin = window.bounds().origin;
        point(origin.x + local.x, origin.y + local.y)
    }

    fn outside(window: &Window, local: Point<Pixels>) -> bool {
        let size = window.bounds().size;
        local.x < px(0.) || local.y < px(0.) || local.x > size.width || local.y > size.height
    }

}

impl Render for Surface {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colour = if self.index == 0 { 0x1e2430 } else { 0x2a1e30 };
        let index = self.index;
        let capture = self.capture;
        let dragging = self.dragging.clone();

        let listing: Vec<String> = self
            .tabs
            .iter()
            .map(|tab| {
                let tab = tab.read(cx);
                format!("{} · тиков {}", tab.title, tab.ticks)
            })
            .collect();

        div().size_full().bg(rgb(colour)).children(
            listing.into_iter().map(|line| div().child(line)),
        ).child(
            canvas(
                |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                move |_bounds, hitbox, window, _| {
                    let id = hitbox.id;

                    // Re-arm the capture on every frame.
                    //
                    // `next_hitbox_id` is never reset (`window.rs:1859` sets it
                    // once, `:4733` only increments), so each frame hands out
                    // fresh ids and a capture taken in an earlier frame goes
                    // stale the moment anything repaints. Measured: with a
                    // single `capture_pointer` at mouse-down the hitbox reads
                    // as hovered for exactly one event.
                    if capture && dragging.get() {
                        window.capture_pointer(id);
                    }

                    let down_dragging = dragging.clone();
                    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, _| {
                        if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                            return;
                        }
                        down_dragging.set(true);
                        if capture {
                            window.capture_pointer(id);
                        }
                        report(index, "down", window, event.position, true);
                    });

                    let move_dragging = dragging.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _| {
                        // Listening at the window level, without asking the
                        // hitbox anything: if this fires, the platform did
                        // deliver the event.
                        if phase == DispatchPhase::Bubble && move_dragging.get() {
                            report(index, "move", window, event.position, id.is_hovered(window));
                        }
                    });

                    let up_dragging = dragging.clone();
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                            return;
                        }
                        if !up_dragging.get() {
                            return;
                        }
                        up_dragging.set(false);
                        report(index, "up  ", window, event.position, id.is_hovered(window));

                        if !Surface::outside(window, event.position) {
                            return;
                        }

                        // Released outside every window of ours: this is the
                        // tear-off. The whole mechanism is arithmetic — the
                        // global point is where the cursor is, and that is
                        // where the window goes.
                        let dropped_at = Surface::global(window, event.position);
                        // Deferred: we are inside an update of this very
                        // window, and moving a tab touches the same entity.
                        cx.defer(move |cx| {
                        let over = window_under(dropped_at, cx);
                        match over {
                            Some(other) if other != index => {
                                // Reattach: the same entity changes list.
                                if let Some(tab) = take_first_tab(index, cx) {
                                    let ticks = tab.read(cx).ticks;
                                    give_tab_to(other, tab, cx);
                                    println!(
                                        "  → вкладка вернулась в окно {other}, тиков было {ticks}"
                                    );
                                } else {
                                    println!("  → окно {index} пустое, переносить нечего");
                                }
                            }
                            Some(other) => println!("  → отпущено над своим же окном {other}"),
                            None => {
                                let bounds = Bounds {
                                    origin: point(
                                        dropped_at.x - px(60.),
                                        dropped_at.y - px(20.),
                                    ),
                                    size: size(px(320.), px(240.)),
                                };
                                // Take the tab out of this window's list and
                                // carry the entity itself — not a description
                                // of it — into the new window.
                                let carried = take_first_tab(index, cx);
                                if let Some(tab) = &carried {
                                    let ticks = tab.read(cx).ticks;
                                    println!("  → уносим вкладку, тиков было {ticks}");
                                }
                                let opened = cx.open_window(
                                    WindowOptions {
                                        window_bounds: Some(WindowBounds::Windowed(bounds)),
                                        ..Default::default()
                                    },
                                    |_, cx| {
                                        cx.new(|_| Surface {
                                            index: 9,
                                            tabs: carried.into_iter().collect(),
                                            dragging: Rc::new(Cell::new(false)),
                                            capture: false,
                                        })
                                    },
                                );
                                match opened {
                                    Ok(handle) => {
                                        let landed = handle
                                            .update(cx, |_, window, _| window.bounds())
                                            .ok();
                                        match landed {
                                            Some(landed) => println!(
                                                "  → новое окно: просили ({:.0}, {:.0}), получили ({:.0}, {:.0})",
                                                f32::from(bounds.origin.x),
                                                f32::from(bounds.origin.y),
                                                f32::from(landed.origin.x),
                                                f32::from(landed.origin.y),
                                            ),
                                            None => println!("  → окно открылось, но границ не отдало"),
                                        }
                                    }
                                    Err(error) => println!("  → окно не открылось: {error}"),
                                }
                            }
                        }
                        });
                    });
                },
            )
            .size_full(),
        )
    }
}

/// Which of our own windows is under a point on the desktop.
///
/// Pure geometry, and that is its limit: it cannot know that somebody else's
/// window lies on top. The platforms all offer a real hit test for this
/// (`WindowFromPoint`, `windowNumber(at:)`, `XQueryPointer`), and GPUI exposes
/// none of them — noted rather than solved.
fn window_under(dropped_at: Point<Pixels>, cx: &mut App) -> Option<usize> {
    for (index, handle) in cx.windows().into_iter().enumerate() {
        let Ok(bounds) = handle.update(cx, |_, window, _| window.bounds()) else { continue };
        if bounds.contains(&dropped_at) {
            return Some(index);
        }
    }
    None
}

/// Take the first tab out of the window with this index.
///
/// The tab is an `Entity`, and entities belong to the application rather than
/// to a window — so this hands over the living thing itself, not a description
/// of it.
fn take_first_tab(index: usize, cx: &mut App) -> Option<Entity<Tab>> {
    // `WindowHandle::entity` needs no window update — which matters, because
    // this runs from inside a mouse handler that is already updating one.
    let surfaces: Vec<Entity<Surface>> = cx
        .windows()
        .into_iter()
        .filter_map(|handle| handle.downcast::<Surface>())
        .filter_map(|handle| handle.entity(cx).ok())
        .collect();

    for surface in surfaces {
        let taken = surface.update(cx, |surface, cx| {
            if surface.index != index || surface.tabs.is_empty() {
                return None;
            }
            cx.notify();
            Some(surface.tabs.remove(0))
        });
        if taken.is_some() {
            return taken;
        }
    }
    None
}

/// Hand a tab to the window with this index.
fn give_tab_to(index: usize, tab: Entity<Tab>, cx: &mut App) {
    let surfaces: Vec<Entity<Surface>> = cx
        .windows()
        .into_iter()
        .filter_map(|handle| handle.downcast::<Surface>())
        .filter_map(|handle| handle.entity(cx).ok())
        .collect();

    let mut tab = Some(tab);
    for surface in surfaces {
        surface.update(cx, |surface, cx| {
            if surface.index == index && let Some(tab) = tab.take() {
                surface.tabs.push(tab);
                cx.notify();
            }
        });
    }
}

fn report(index: usize, what: &str, window: &Window, local: Point<Pixels>, hovered: bool) {
    let global = Surface::global(window, local);
    println!(
        "window {index} · {what} · local ({:.0}, {:.0}) · global ({:.0}, {:.0}) · outside {} · hitbox hovered {hovered}",
        f32::from(local.x),
        f32::from(local.y),
        f32::from(global.x),
        f32::from(global.y),
        Surface::outside(window, local),
    );
}

fn main() {
    application().run(|cx: &mut App| {
        // Known positions, so the log can be checked against arithmetic rather
        // than against a screenshot.
        for (index, origin) in [(0usize, point(px(100.), px(100.))), (1, point(px(700.), px(100.)))] {
            let bounds = Bounds { origin, size: size(px(400.), px(300.)) };
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                |_, cx| {
                    let tabs = if index == 0 {
                        vec![Tab::spawn("agent", cx)]
                    } else {
                        Vec::new()
                    };
                    cx.new(|_| Surface {
                        index,
                        tabs,
                        dragging: Rc::new(Cell::new(false)),
                        // The same binary answers both halves of the question:
                        // MOLF_CAPTURE=1 turns pointer capture on.
                        capture: std::env::var("MOLF_CAPTURE").is_ok(),
                    })
                },
            )
            .expect("window");
        }

        // Report where the windows actually landed: on Wayland a client cannot
        // position its own window, so the asked-for origin may be a fiction —
        // and if it is, the whole "which window is the cursor over" plan needs
        // a different answer there.
        let handles = cx.windows();
        for (index, handle) in handles.into_iter().enumerate() {
            let bounds = handle.update(cx, |_, window, _| window.bounds()).ok();
            match bounds {
                Some(bounds) => println!(
                    "window {index} asked for origin ({}, {}) and reports ({:.0}, {:.0}) size {:.0}x{:.0}",
                    if index == 0 { 100 } else { 700 },
                    100,
                    f32::from(bounds.origin.x),
                    f32::from(bounds.origin.y),
                    f32::from(bounds.size.width),
                    f32::from(bounds.size.height),
                ),
                None => println!("window {index}: no bounds"),
            }
        }

        if let Some(quit_after) = std::env::var("MOLF_QUIT_MS").ok().and_then(|v| v.parse().ok()) {
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_millis(quit_after)).await;
                let _ = cx.update(|cx| cx.quit());
            })
            .detach();
        }
    });
}
