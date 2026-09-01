//! A terminal in a GPUI window, on libghostty-vt.
//!
//! The benchmark next door answers "which engine", by feeding recorded bytes
//! to three of them. It cannot answer the question that actually decides
//! whether D13 was right: does this engine behave like a terminal when a real
//! shell is running in a real window — input, output, resize, reflow — and
//! does its snapshot bring a session back after the window is gone.
//!
//! So: a real pty, a real shell, the grid read through libghostty-vt's render
//! API, drawn by GPUI. F5 writes the session to a file; starting with
//! `--attach` brings that screen back.
//!
//!   molf-terminal-demo [--attach] [--snapshot PATH] [--cmd "sh -i"]
//!
//! Environment:
//!   MOLF_QUIT_MS=<ms>   quit after N milliseconds (used by the screenshot run)

mod pty;

use futures::StreamExt as _;
use futures::channel::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ghostty_vt::{Frame, Renderer, Rgb, Term};
use gpui::{
    App, AppContext as _, Bounds, Context, Entity, FocusHandle, Focusable, KeyDownEvent, Rgba,
    Task, Window, WindowBounds, WindowOptions, div, font, prelude::*, px, rgb, size,
};
use gpui_platform::application;
use pty::Session;

const FONT_SIZE: f32 = 13.0;
const HEADER: f32 = 26.0;
const SCROLLBACK: usize = 10_000;

fn colour(c: Rgb) -> Rgba {
    rgb(((c.r as u32) << 16) | ((c.g as u32) << 8) | c.b as u32)
}

struct TerminalView {
    term: Arc<Mutex<Term>>,
    session: Session,
    renderer: Renderer,
    frame: Frame,
    grid: (u16, u16),
    snapshot_path: String,
    status: String,
    focus: FocusHandle,
    _pump: Task<()>,
}

impl TerminalView {
    fn new(
        command: &str,
        input: Option<String>,
        snapshot_path: String,
        attach: bool,
        snapshot_after: Option<u64>,
        cx: &mut Context<Self>,
    ) -> Self {
        let (cols, rows) = (100u16, 30u16);

        // Attach first: if a snapshot is there, the terminal is not created
        // empty, it is decoded — screen, scrollback, modes and all — and the
        // new shell starts writing into a session that already has a past.
        let (term, status) = match (attach, std::fs::read(&snapshot_path)) {
            (true, Ok(bytes)) => {
                let term = Term::restore(&bytes);
                let status = format!("восстановлено из снимка: {} байт", bytes.len());
                (term, status)
            }
            _ => (Term::new(cols, rows, SCROLLBACK), "новая сессия".to_string()),
        };
        let mut term = term;
        // Has to be on before the input it is meant to keep: a snapshot taken
        // mid-sequence is refused otherwise.
        term.track_continuation(4096);
        term.resize(cols, rows);
        let term = Arc::new(Mutex::new(term));

        // The reader thread only signals; the data is already in the terminal
        // by then. No polling and no timer — W18 in the windowing requirement.
        let (tx, mut rx) = mpsc::unbounded::<()>();
        let mut session = Session::spawn(command, cols, rows, term.clone(), move || {
            let _ = tx.unbounded_send(());
        });

        // Typed for us, into the same pty a keystroke would go to. This exists
        // because a virtual display has no window manager to hand the keyboard
        // focus to, and a screenshot of an empty prompt proves nothing. The
        // delay lets the shell come up first, so its echo lands in order.
        if let Some(text) = input {
            let bytes = text.replace("\\n", "\n").into_bytes();
            let mut writer = session.writer();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(400));
                for line in bytes.split_inclusive(|b| *b == b'\n') {
                    writer.write(line);
                    std::thread::sleep(Duration::from_millis(250));
                }
            });
        }

        let pump = cx.spawn(async move |this, cx| {
            while rx.next().await.is_some() {
                if this.update(cx, |view, cx| view.refresh(cx)).is_err() {
                    break;
                }
                // One repaint per batch of output rather than per read: a
                // build log arrives in hundreds of chunks a second, and each
                // one of them is not worth a frame.
                cx.background_executor().timer(Duration::from_millis(8)).await;
                while rx.try_next().is_ok() {}
            }
        });

        // Does what F5 does, on a timer: the screenshot run has no window
        // manager, so nothing there can hand the window keyboard focus.
        if let Some(delay) = snapshot_after {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(delay)).await;
                let _ = this.update(cx, |view, cx| view.snapshot(cx));
            })
            .detach();
        }

        let mut view = Self {
            term,
            session,
            renderer: Renderer::new(),
            frame: Frame::default(),
            grid: (cols, rows),
            snapshot_path,
            status,
            focus: cx.focus_handle(),
            _pump: pump,
        };
        view.pull();
        view
    }

    /// The only place that touches the terminal from the UI thread, and it
    /// holds the lock for exactly one call.
    fn pull(&mut self) {
        {
            let term = self.term.lock().unwrap();
            self.renderer.update(&term);
        }
        self.frame = self.renderer.frame();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.pull();
        cx.notify();
    }

    fn resize_to(&mut self, cols: u16, rows: u16, cx: &mut Context<Self>) {
        if (cols, rows) == self.grid || cols == 0 || rows == 0 {
            return;
        }
        self.grid = (cols, rows);
        // Both halves: the grid reflows, the program is told through the pty.
        self.session.resize(cols, rows);
        self.refresh(cx);
    }

    fn snapshot(&mut self, cx: &mut Context<Self>) {
        let bytes = self.term.lock().unwrap().snapshot();
        match std::fs::write(&self.snapshot_path, &bytes) {
            Ok(()) => {
                self.status = format!(
                    "снимок {} байт -> {} (перезапуск с --attach вернёт этот экран)",
                    bytes.len(),
                    self.snapshot_path
                )
            }
            Err(error) => self.status = format!("снимок не записан: {error}"),
        }
        cx.notify();
    }

    /// Keys to bytes. Deliberately hand-rolled and minimal: libghostty-vt has
    /// a whole key-encoding API (`key.h`) which a real host would use, and
    /// finding out how much is missing without it is part of the point.
    fn on_key(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;

        if modifiers.secondary() || keystroke.key == "f5" {
            match keystroke.key.as_str() {
                "f5" | "s" => {
                    self.snapshot(cx);
                    return;
                }
                _ => {}
            }
        }

        let bytes: Vec<u8> = match keystroke.key.as_str() {
            "enter" => vec![b'\r'],
            "backspace" => vec![0x7f],
            "tab" => vec![b'\t'],
            "escape" => vec![0x1b],
            "up" => b"\x1b[A".to_vec(),
            "down" => b"\x1b[B".to_vec(),
            "right" => b"\x1b[C".to_vec(),
            "left" => b"\x1b[D".to_vec(),
            "home" => b"\x1b[H".to_vec(),
            "end" => b"\x1b[F".to_vec(),
            key => {
                if modifiers.control && key.len() == 1 {
                    // Ctrl-A..Ctrl-Z, which is how a shell gets Ctrl-C.
                    let c = key.as_bytes()[0].to_ascii_lowercase();
                    if c.is_ascii_lowercase() {
                        vec![c - b'a' + 1]
                    } else {
                        Vec::new()
                    }
                } else {
                    keystroke
                        .key_char
                        .as_ref()
                        .map(|text| text.as_bytes().to_vec())
                        .unwrap_or_default()
                }
            }
        };

        if !bytes.is_empty() {
            self.session.write(&bytes);
        }
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Cell size straight from the text system, so the grid matches the
        // glyphs instead of being guessed.
        let font = font("monospace");
        let font_id = window.text_system().resolve_font(&font);
        let cell_width = window
            .text_system()
            .ch_width(font_id, px(FONT_SIZE))
            .unwrap_or(px(FONT_SIZE * 0.6));
        let line_height = px(FONT_SIZE * 1.3);

        let viewport = window.viewport_size();
        let cols = (f32::from(viewport.width) / f32::from(cell_width)).floor() as u16;
        let rows = ((f32::from(viewport.height) - HEADER) / f32::from(line_height)).floor() as u16;
        if (cols, rows) != self.grid {
            let (cols, rows) = (cols.max(20), rows.max(4));
            cx.defer_in(window, move |view, _window, cx| view.resize_to(cols, rows, cx));
        }

        let default_fg = colour(self.frame.fg);
        let default_bg = colour(self.frame.bg);
        let cursor = self.frame.cursor;

        let grid = div().flex().flex_col().children(self.frame.rows.iter().enumerate().map(
            |(y, spans)| {
                let is_cursor_row = cursor.map(|(_, cy)| cy as usize == y).unwrap_or(false);
                let mut line = div().flex().flex_row().h(line_height);

                if !is_cursor_row {
                    // The common case: one element per run of same-coloured
                    // cells, not per cell.
                    line = line.children(spans.iter().map(|span| {
                        let mut element = div().child(span.text.clone());
                        if let Some(fg) = span.fg {
                            element = element.text_color(colour(fg));
                        }
                        if let Some(bg) = span.bg {
                            element = element.bg(colour(bg));
                        }
                        element
                    }));
                } else {
                    // The row under the cursor is expanded to cells so the
                    // cursor can invert exactly one of them.
                    let cursor_x = cursor.map(|(x, _)| x as usize).unwrap_or(0);
                    let mut x = 0usize;
                    for span in spans {
                        for ch in span.text.chars() {
                            let mut element = div().child(ch.to_string());
                            if x == cursor_x {
                                element = element
                                    .bg(span.fg.map(colour).unwrap_or(default_fg))
                                    .text_color(span.bg.map(colour).unwrap_or(default_bg));
                            } else {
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
            .size_full()
            .bg(default_bg)
            .text_color(default_fg)
            .font(font)
            .text_size(px(FONT_SIZE))
            .track_focus(&self.focus)
            .key_context("terminal")
            .on_key_down(cx.listener(Self::on_key))
            .child(
                div()
                    .h(px(HEADER))
                    .w_full()
                    .bg(rgb(0x1b1f27))
                    .text_color(rgb(0x9aa5b1))
                    .px(px(8.))
                    .child(format!(
                        "libghostty-vt · {}×{} · F5 снимок · {}",
                        self.grid.0, self.grid.1, self.status
                    )),
            )
            .child(grid)
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| args.iter().any(|a| a == name);
    let value = |name: &str, default: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
            .unwrap_or_else(|| default.to_string())
    };

    let command = value("--cmd", "sh -i");
    let snapshot = value("--snapshot", "/tmp/molf-terminal-demo.snap");
    let attach = flag("--attach");
    let input = args
        .iter()
        .position(|a| a == "--input")
        .and_then(|i| args.get(i + 1))
        .cloned();
    // Takes the snapshot without a keypress: the screenshot run has no window
    // manager, so nothing can give the window keyboard focus.
    let snapshot_after: Option<u64> = args
        .iter()
        .position(|a| a == "--snapshot-after")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse().ok());

    application().run(move |cx: &mut App| {
        let bounds = Bounds {
            origin: gpui::point(px(80.), px(80.)),
            size: size(px(900.), px(560.)),
        };
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| {
                let view: Entity<TerminalView> = cx.new(|cx| {
                    TerminalView::new(
                        &command,
                        input.clone(),
                        snapshot.clone(),
                        attach,
                        snapshot_after,
                        cx,
                    )
                });
                let handle = view.focus_handle(cx);
                window.focus(&handle, cx);
                view
            },
        )
        .expect("window");

        if let Some(quit_after) = std::env::var("MOLF_QUIT_MS").ok().and_then(|v| v.parse().ok()) {
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_millis(quit_after)).await;
                let _ = cx.update(|cx| cx.quit());
            })
            .detach();
        }
    });
}
