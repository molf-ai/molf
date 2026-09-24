//! One window, one line of text. `idle` (default) ticks nothing; `spin`
//! asks for a frame after every frame and prints the rate it gets.

use std::time::Instant;

use gpui::{App, AppContext, Context, IntoElement, ParentElement, Render, Styled, Window, WindowOptions, div};

struct View {
    spin: bool,
    frames: u64,
    since: Instant,
}

impl Render for View {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if self.spin {
            self.frames += 1;
            if self.since.elapsed().as_secs_f64() >= 2.0 {
                println!("{:.1} frames/s", self.frames as f64 / self.since.elapsed().as_secs_f64());
                self.frames = 0;
                self.since = Instant::now();
            }
            window.request_animation_frame();
        }
        div().size_full().bg(gpui::white()).child(format!("frame {}", self.frames))
    }
}

fn main() {
    let spin = std::env::args().nth(1).as_deref() == Some("spin");
    gpui_platform::application().run(move |cx: &mut App| {
        cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| View { spin, frames: 0, since: Instant::now() }))
            .unwrap();
        cx.activate(true);
    });
}
