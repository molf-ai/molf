//! A terminal tab: the session's frame drawn as rows of text.
//!
//! The renderer is the one from research/terminal-engine — a `div` per run of
//! same-coloured cells — and it is known not to be the product's renderer.
//! What this view *is* here to prove: the same entity can be shown by any
//! window, keys reach the pty only when no binding claimed them, and the grid
//! follows the pane it is in.

use std::sync::Arc;

use gpui::{
    App, Context, FocusHandle, Focusable, KeyDownEvent, Keystroke, MouseButton, Rgba, SharedString,
    Window, canvas, div, font, prelude::*, px, rgb,
};
use gpui_component::ActiveTheme as _;
use molf_session::{Frame, Rgb, Session};

use crate::{actions::SendKeystroke, keys};

fn colour(c: Rgb) -> Rgba {
    rgb(((c.r as u32) << 16) | ((c.g as u32) << 8) | c.b as u32)
}

pub struct TerminalView {
    pub session: Arc<Session>,
    frame: Frame,
    grid: (u16, u16),
    focus: FocusHandle,
    font_size: f32,
    /// Set by whoever activated the tab; the next render takes the focus.
    /// Focus is a window property and the workspace has no window in hand.
    pub wants_focus: bool,
    /// Called on every key that reaches the pty: typing into a terminal is
    /// looking at it, which is what acknowledges a finished agent turn.
    pub on_input: Option<Arc<dyn Fn(&mut App)>>,
    pub renders: u64,
    /// Render time, summed, for the trace: what a frame of this renderer costs.
    pub render_ns: u128,
}

impl TerminalView {
    pub fn new(session: Arc<Session>, font_size: f32, cx: &mut Context<Self>) -> Self {
        let frame = session.frame();
        let grid = session.size();
        Self {
            session,
            frame,
            grid,
            focus: cx.focus_handle(),
            font_size,
            wants_focus: false,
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
    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let bytes = keys::encode(&event.keystroke);
        if !bytes.is_empty() {
            self.session.write(&bytes);
            self.typed(cx);
        }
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
        let measure = canvas(
            |bounds, _, _| bounds,
            move |bounds, _, _, cx: &mut App| {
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
                        let mut element = div().child(SharedString::from(span.text.clone()));
                        if let Some(fg) = span.fg {
                            element = element.text_color(colour(fg));
                        }
                        if let Some(bg) = span.bg {
                            element = element.bg(colour(bg));
                        }
                        element
                    }));
                } else {
                    let cursor_x = cursor.map(|(x, _)| x as usize).unwrap_or(0);
                    let mut x = 0usize;
                    for span in spans {
                        for ch in span.text.chars() {
                            let mut element = div().child(SharedString::from(ch.to_string()));
                            if x == cursor_x && focused {
                                element = element
                                    .bg(span.fg.map(colour).unwrap_or(default_fg))
                                    .text_color(span.bg.map(colour).unwrap_or(default_bg));
                            } else {
                                if x == cursor_x {
                                    element = element.border_1().border_color(default_fg);
                                }
                                if let Some(fg) = span.fg {
                                    element = element.text_color(colour(fg));
                                }
                                if let Some(bg) = span.bg {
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
            .on_action(cx.listener(Self::send_keystroke))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus, cx);
                }),
            )
            .child(measure)
            .child(lines)
            .when(!focused, |el| el.opacity(0.92))
            .into_any_element()
    }
}
