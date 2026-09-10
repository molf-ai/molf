//! A terminal tab: the session's screen drawn as rows of text.
//!
//! Carried over from `research/assembly` with one thing changed, and it is the
//! thing this folder is about: the screen no longer comes from an engine in
//! this process. It is a copy the daemon patched, so drawing it cannot
//! disagree with what the daemon thinks is on screen — there is only one
//! parser and it is not here.
//!
//! The renderer is still a `div` per run of same-coloured cells, still known
//! not to be the product's renderer.

use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui::{
    App, Bounds, Context, FocusHandle, Focusable, KeyDownEvent, Keystroke, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Rgba, ScrollDelta, ScrollWheelEvent,
    SharedString, Window, canvas, div, font, prelude::*, px, rgb,
};
use gpui_component::ActiveTheme as _;
use molf_client::RemoteSession;
use molf_proto::{Screen, ScrollTo};

use crate::{actions::SendKeystroke, keys};

fn colour(value: u32) -> Rgba {
    rgb(value)
}

pub struct TerminalView {
    pub session: Arc<RemoteSession>,
    frame: Screen,
    grid: (u16, u16),
    focus: FocusHandle,
    font_size: f32,
    /// Set by whoever activated the tab; the next render takes the focus.
    /// Focus is a window property and the workspace has no window in hand.
    pub wants_focus: bool,
    /// Rows the wheel has turned but not yet spent. A trackpad reports
    /// fractions of a line and dropping them would make it feel dead.
    scroll_debt: f32,
    /// Where the terminal actually sits in the window, filled in during paint.
    /// The scrollbar needs it to turn a pointer position into a row, and a
    /// listener has no bounds of its own.
    area: Rc<Cell<(f32, f32)>>,
    /// Dragging the thumb: how far down the thumb the grab was, as a fraction
    /// of the thumb's own height. Without it the thumb jumps under the pointer
    /// on the first pixel of movement.
    thumb_grab: Option<f32>,
    /// Called on every key that reaches the pty: typing into a terminal is
    /// looking at it, which is what acknowledges a finished agent turn.
    pub on_input: Option<Arc<dyn Fn(&mut App)>>,
    pub renders: u64,
    /// Render time, summed, for the trace: what a frame of this renderer costs.
    pub render_ns: u128,
}

impl TerminalView {
    pub fn new(session: Arc<RemoteSession>, font_size: f32, cx: &mut Context<Self>) -> Self {
        let frame = session.frame();
        let grid = session.size();
        Self {
            session,
            frame,
            grid,
            focus: cx.focus_handle(),
            font_size,
            wants_focus: false,
            scroll_debt: 0.0,
            area: Rc::new(Cell::new((0.0, 1.0))),
            thumb_grab: None,
            on_input: None,
            renders: 0,
            render_ns: 0,
        }
    }

    /// Pull the screen from the engine. Called once per batch of output.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.frame = self.session.frame();
        cx.notify();
    }

    fn resize_to(&mut self, cols: u16, rows: u16, cx: &mut Context<Self>) {
        if (cols, rows) == self.grid {
            return;
        }
        self.grid = (cols, rows);
        self.session.resize(cols, rows);
        self.refresh(cx);
    }

    /// Whatever no binding claimed goes to the pty — molf-first (D9) in one
    /// line: bindings are matched before this handler is reached.
    ///
    /// The three exceptions are the history keys. They are not sent to the
    /// program because the history is not the program's: it belongs to the
    /// engine, which is on the daemon, so they become a call.
    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let shift = event.keystroke.modifiers.shift;
        let page = (self.grid.1 as i32 - 1).max(1);
        let scroll = match (key, shift) {
            ("pageup", true) => Some(ScrollTo::By { rows: -page }),
            ("pagedown", true) => Some(ScrollTo::By { rows: page }),
            ("home", true) => Some(ScrollTo::Top),
            ("end", true) => Some(ScrollTo::Bottom),
            _ => None,
        };
        if let Some(to) = scroll {
            self.session.scroll(to);
            self.refresh(cx);
            return;
        }

        let bytes = keys::encode(&event.keystroke);
        if !bytes.is_empty() {
            // Typing goes to the bottom, the way every terminal behaves: a key
            // pressed while reading history means the reading is over.
            if !self.session.scrollbar().at_bottom() {
                self.session.scroll(ScrollTo::Bottom);
            }
            self.session.write(&bytes);
            self.typed(cx);
        }
    }

    /// The wheel moves the daemon's viewport. Three rows a notch is what a
    /// terminal does; a trackpad's fractions are kept until they add up to a
    /// row rather than being rounded away.
    fn on_scroll(&mut self, event: &ScrollWheelEvent, window: &mut Window, cx: &mut Context<Self>) {
        let line_height = f32::from(px(self.font_size * 1.3));
        let rows = match event.delta {
            ScrollDelta::Lines(point) => f32::from(point.y) * 3.0,
            ScrollDelta::Pixels(point) => f32::from(point.y) / line_height,
        };
        self.scroll_debt += rows;
        let whole = self.scroll_debt.trunc();
        if whole == 0.0 {
            return;
        }
        self.scroll_debt -= whole;
        // Up on the wheel is back in history, which is negative rows.
        self.session.scroll(ScrollTo::By { rows: -(whole as i32) });
        self.refresh(cx);
        let _ = window;
    }

    /// A key the user gave back to the shell in their keymap.
    fn send_keystroke(&mut self, action: &SendKeystroke, _: &mut Window, cx: &mut Context<Self>) {
        if let Ok(keystroke) = Keystroke::parse(&action.0) {
            let bytes = keys::encode(&keystroke);
            if !bytes.is_empty() {
                self.session.write(&bytes);
                self.typed(cx);
            }
        }
    }

    fn typed(&self, cx: &mut Context<Self>) {
        if let Some(on_input) = &self.on_input {
            on_input(cx);
        }
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let started = std::time::Instant::now();
        self.renders += 1;
        let element = self.render_inner(window, cx);
        self.render_ns += started.elapsed().as_nanos();
        if self.renders % 50 == 0 && std::env::var("MOLF_TRACE").is_ok() {
            eprintln!(
                "terminal {}: {} renders, {:.3} ms each (element build only)",
                self.session.id.0,
                self.renders,
                self.render_ns as f64 / self.renders as f64 / 1e6
            );
        }
        element
    }
}

impl TerminalView {
    /// The scrollbar: a track down the right edge with a thumb that can be
    /// taken hold of.
    ///
    /// It was a mark and nothing more at first, and the owner said the obvious
    /// thing about it: you cannot drag that. A bar you cannot grab is not a
    /// scrollbar, it is a decoration that looks like one, which is worse than
    /// none. Now the whole track is a hit area: a press anywhere on it puts
    /// the viewport there, and holding drags it.
    fn scrollbar_element(&self, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        let bar = self.session.scrollbar();
        if bar.total == 0 || bar.total <= bar.len {
            return None;
        }
        let fraction = bar.offset as f32 / bar.total as f32;
        let height = (bar.len as f32 / bar.total as f32).clamp(0.04, 1.0);
        // Dimmed at the bottom, bright while reading back: the same shape
        // carries "there is history" and "you are inside it".
        let colour = if bar.at_bottom() { rgb(0x4a4a56) } else { rgb(0xa8a8b6) };
        Some(
            div()
                .id("scrollbar")
                .absolute()
                .top_0()
                .right_0()
                .w(px(10.0))
                .h_full()
                .on_mouse_down(MouseButton::Left, cx.listener(Self::on_thumb_down))
                .child(
                    div()
                        .absolute()
                        .top(gpui::relative(fraction))
                        .right(px(2.0))
                        .w(px(6.0))
                        .h(gpui::relative(height))
                        .rounded(px(3.0))
                        .bg(colour),
                ),
        )
    }

    /// A press on the track. Anywhere on it, not only on the thumb: pressing
    /// above or below jumps there, which is what every scrollbar does and what
    /// makes a long history usable at all.
    fn on_thumb_down(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let bar = self.session.scrollbar();
        if std::env::var("MOLF_TRACE").is_ok() {
            eprintln!("scrollbar: press at y={} area={:?} bar={bar:?}", f32::from(event.position.y), self.area.get());
        }
        if bar.total <= bar.len {
            return;
        }
        let (top, height) = self.area.get();
        let thumb = (bar.len as f32 / bar.total as f32).clamp(0.04, 1.0);
        let hit = ((f32::from(event.position.y) - top) / height).clamp(0.0, 1.0);
        let thumb_top = bar.offset as f32 / bar.total as f32;
        // Inside the thumb: remember where, so it does not jump. Outside: put
        // the thumb's middle under the pointer and carry on from there.
        self.thumb_grab = Some(if hit >= thumb_top && hit <= thumb_top + thumb {
            (hit - thumb_top) / thumb
        } else {
            0.5
        });
        self.scroll_to_fraction(hit, cx);
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.thumb_grab.is_none() {
            return;
        }
        if std::env::var("MOLF_TRACE").is_ok() {
            eprintln!("scrollbar: drag to y={}", f32::from(event.position.y));
        }
        let (top, height) = self.area.get();
        let hit = ((f32::from(event.position.y) - top) / height).clamp(0.0, 1.0);
        self.scroll_to_fraction(hit, cx);
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.thumb_grab = None;
    }

    /// Turns "the pointer is this far down the track" into a row, in the same
    /// row space the scrollbar reports its offset in — which is why the thumb
    /// lands where it was let go instead of somewhere near it.
    fn scroll_to_fraction(&mut self, hit: f32, cx: &mut Context<Self>) {
        let bar = self.session.scrollbar();
        if bar.total <= bar.len {
            return;
        }
        let thumb = (bar.len as f32 / bar.total as f32).clamp(0.04, 1.0);
        let grab = self.thumb_grab.unwrap_or(0.5);
        let travel = (1.0 - thumb).max(f32::EPSILON);
        let position = ((hit - grab * thumb) / travel).clamp(0.0, 1.0);
        let row = (position * (bar.total - bar.len) as f32).round() as u64;
        if std::env::var("MOLF_TRACE").is_ok() {
            eprintln!("scrollbar: hit={hit:.3} grab={grab:.3} -> row {row} (was {})", bar.offset);
        }
        self.session.scroll(ScrollTo::Row { row });
        self.refresh(cx);
    }

    fn render_inner(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        if self.wants_focus {
            self.wants_focus = false;
            window.focus(&self.focus, cx);
        }

        let font = font(cx.theme().mono_font_family.clone());
        let font_id = window.text_system().resolve_font(&font);
        let cell_width = window
            .text_system()
            .ch_width(font_id, px(self.font_size))
            .unwrap_or(px(self.font_size * 0.6));
        let line_height = px(self.font_size * 1.3);

        // The view learns its own size from the canvas: a resize is deferred
        // out of the frame, and the next frame draws the new grid.
        let entity = cx.entity().downgrade();
        let grid = self.grid;
        let area = self.area.clone();
        let measure = canvas(
            |bounds, _, _| bounds,
            move |bounds: Bounds<Pixels>, _, _, cx: &mut App| {
                // The scrollbar turns a pointer position into a row and needs
                // to know where the terminal starts and how tall it is.
                area.set((f32::from(bounds.origin.y), f32::from(bounds.size.height).max(1.0)));
                let cols = (f32::from(bounds.size.width) / f32::from(cell_width)).floor() as u16;
                let rows = (f32::from(bounds.size.height) / f32::from(line_height)).floor() as u16;
                if (cols, rows) != grid && cols >= 2 && rows >= 1 {
                    let entity = entity.clone();
                    cx.defer(move |cx| {
                        let _ = entity.update(cx, |view, cx| view.resize_to(cols, rows, cx));
                    });
                }
            },
        )
        .absolute()
        .size_full();

        let default_fg = colour(self.frame.fg);
        let default_bg = colour(self.frame.bg);
        let cursor = self.frame.cursor;
        let focused = self.focus.is_focused(window);
        let rows = self.grid.1 as usize;

        let lines = div().flex().flex_col().children(self.frame.rows.iter().take(rows).enumerate().map(
            |(y, spans)| {
                let is_cursor_row = cursor.map(|(_, cy)| cy as usize == y).unwrap_or(false);
                let mut line = div().flex().flex_row().h(line_height).whitespace_nowrap();
                if !is_cursor_row {
                    line = line.children(spans.iter().map(|span| {
                        let mut element = div().child(SharedString::from(span.0.clone()));
                        if let Some(fg) = span.1 {
                            element = element.text_color(colour(fg));
                        }
                        if let Some(bg) = span.2 {
                            element = element.bg(colour(bg));
                        }
                        element
                    }));
                } else {
                    let cursor_x = cursor.map(|(x, _)| x as usize).unwrap_or(0);
                    let mut x = 0usize;
                    for span in spans {
                        for ch in span.0.chars() {
                            let mut element = div().child(SharedString::from(ch.to_string()));
                            if x == cursor_x && focused {
                                element = element
                                    .bg(span.1.map(colour).unwrap_or(default_fg))
                                    .text_color(span.2.map(colour).unwrap_or(default_bg));
                            } else {
                                if x == cursor_x {
                                    element = element.border_1().border_color(default_fg);
                                }
                                if let Some(fg) = span.1 {
                                    element = element.text_color(colour(fg));
                                }
                                if let Some(bg) = span.2 {
                                    element = element.bg(colour(bg));
                                }
                            }
                            line = line.child(element);
                            x += 1;
                        }
                    }
                }
                line
            },
        ));

        div()
            .id("terminal")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(default_bg)
            .text_color(default_fg)
            .font(font)
            .text_size(px(self.font_size))
            .line_height(line_height)
            .track_focus(&self.focus)
            .key_context("Terminal")
            .on_key_down(cx.listener(Self::on_key))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .on_action(cx.listener(Self::send_keystroke))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus, cx);
                }),
            )
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .child(measure)
            .child(lines)
            .children(self.scrollbar_element(cx))
            .when(!focused, |el| el.opacity(0.92))
            .into_any_element()
    }
}
