//! The control experiment: a window made purely of GPUI, nothing of ours.
//!
//! It was written for two roles.
//!
//! **The first is to separate the platform from our own code.** A background
//! task does an `update` + `notify` every `MOLF_TICK_MS` milliseconds and
//! prints how late the wakeup was. If the ticks are steady in this window but
//! not in the host, then the problem is not GPUI, not the compositor and not
//! infrequent updates as such.
//!
//! **The second is to measure the price of a font name.** `MOLF_TICK_FONT`
//! sets the family, `MOLF_TICK_HEAVY=1` draws four hundred text nodes. In this
//! window an existing name and a non-existent one differ by a factor of
//! sixteen, and it is the same mechanism that stretched a panel frame to three
//! quarters of a second.
//!
//! ```sh
//! MOLF_TICK_MS=700 cargo run --release --bin tick
//! MOLF_TICK_HEAVY=1 MOLF_TICK_MS=5 MOLF_TICK_FONT='DejaVu Sans' cargo run --release --bin tick
//! MOLF_TICK_HEAVY=1 MOLF_TICK_MS=5 MOLF_TICK_FONT='sans-serif'  cargo run --release --bin tick
//! ```

use std::time::{Duration, Instant};

use gpui::{
    Bounds, Context, SharedString, Window, WindowBounds, WindowOptions, div, prelude::*, px, size,
};
use gpui_platform::application;

struct Tick {
    n: u64,
    font: Option<SharedString>,
    heavy: bool,
    /// The start of the previous frame: the gap to the start of the next one
    /// is the price of a frame, because between them the window is busy with
    /// nothing else.
    last_frame: Option<Instant>,
}

impl Render for Tick {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if self.n % 20 == 0 {
            println!(
                "кадр #{}: прошлый круг {:.1} мс",
                self.n,
                self.last_frame.map(|t| t.elapsed().as_secs_f64() * 1000.0).unwrap_or(0.0)
            );
        }
        self.last_frame = Some(Instant::now());

        let mut root = div().flex().flex_col().p_4().child(format!("тик {}", self.n));
        if let Some(family) = &self.font {
            root = root.font_family(family.clone());
        }
        if self.heavy {
            for i in 0..200 {
                root = root.child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(4.))
                        .child(format!("строка {i}"))
                        .child(format!("значение {}", self.n)),
                );
            }
        }
        root
    }
}

fn main() {
    let pause: u64 =
        std::env::var("MOLF_TICK_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(700);
    let heavy = std::env::var("MOLF_TICK_HEAVY").is_ok();
    let font: Option<SharedString> = std::env::var("MOLF_TICK_FONT").ok().map(Into::into);
    println!(
        "контроль: интервал {pause} мс, тяжёлый кадр {heavy}, шрифт {}",
        font.as_deref().unwrap_or("по умолчанию")
    );

    application().run(move |cx| {
        let bounds = Bounds::centered(None, size(px(480.), px(640.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("контроль".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |_, cx| {
                cx.new(move |cx| {
                    cx.spawn(async move |this, cx| {
                        loop {
                            let started = Instant::now();
                            cx.background_executor().timer(Duration::from_millis(pause)).await;
                            let late = started.elapsed().as_secs_f64() * 1000.0 - pause as f64;
                            if this
                                .update(cx, |this: &mut Tick, cx| {
                                    this.n += 1;
                                    cx.notify();
                                })
                                .is_err()
                            {
                                break;
                            }
                            if late > 5.0 {
                                println!("пробуждение опоздало на {late:.1} мс");
                            }
                        }
                    })
                    .detach();
                    Tick { n: 0, font, heavy, last_frame: None }
                })
            },
        )
        .unwrap();
        cx.activate(true);
    });
}
