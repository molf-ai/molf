//! Opens one window and prints what GPUI drew it on, then quits: on the
//! stand that must be WARP, "Microsoft Basic Render Driver".

use gpui::{App, Bounds, Context, Window, WindowBounds, WindowOptions, div, prelude::*, px, size};
use gpui_platform::application;

struct Empty;

impl Render for Empty {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(specs) = window.gpu_specs() {
            println!(
                "gpu: device={:?} driver={:?} is_software_emulated={}",
                specs.device_name, specs.driver_name, specs.is_software_emulated
            );
        } else {
            println!("gpu: no specs");
        }
        cx.on_next_frame(window, |_, _, cx| cx.quit());
        div().size_full()
    }
}

fn main() {
    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(300.), px(200.)), cx);
        cx.open_window(
            WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() },
            |_, cx| cx.new(|_| Empty),
        )
        .unwrap();
    });
}
