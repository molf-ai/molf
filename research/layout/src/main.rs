//! The layout spike: molf-layout drawn on bare GPUI (windowing.md, «Спайк»).
//!
//!   cargo run -p layout-spike [N]   N ticking tabs in one window (default 3)

mod shell;
mod stub;
mod view;

#[cfg(test)]
mod tests;

use gpui::App;

fn main() {
    let tabs = std::env::args().nth(1).and_then(|n| n.parse().ok()).unwrap_or(3);
    gpui_platform::application().run(move |cx: &mut App| {
        view::bind_keys(cx);
        shell::Shell::start(tabs, true, cx);
        cx.activate(true);
    });
}
