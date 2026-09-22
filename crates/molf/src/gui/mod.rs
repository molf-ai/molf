//! The window role (A3): everything a person sees, and no pty, no engine.

mod assets;
mod control;

use gpui::{App, AppContext as _, Bounds, Context, IntoElement, Render, Role, Window, WindowBounds, WindowOptions, div, prelude::*, px, size};
use gpui_component::{ActiveTheme as _, Root};

use crate::{fonts, t};

pub fn run() -> i32 {
    gpui_platform::application().with_assets(assets::Assets).run(|cx: &mut App| {
        // Before any window: a font that is always there costs nothing to
        // resolve, and a font that is missing costs a great deal (D2).
        fonts::register(cx);
        gpui_component::init(cx);
        // Our families on top of any theme: they travel inside the binary.
        let theme = gpui_component::Theme::global_mut(cx);
        theme.font_family = fonts::UI_FAMILY.into();
        theme.mono_font_family = fonts::MONO_FAMILY.into();
        let bounds = Bounds::centered(None, size(px(960.), px(640.)), cx);
        let options = WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() };
        cx.open_window(options, |window, cx| {
            window.set_window_title(&t!("app-title"));
            let view = cx.new(|_| Empty);
            cx.new(|cx| Root::new(view, window, cx))
        })
        .expect("the first window opens");
        cx.activate(true);
    });
    0
}

struct Empty;

impl Render for Empty {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(cx.theme().background)
            .text_color(cx.theme().muted_foreground)
            .child({
                let text = t!("empty-window");
                control::control(Role::Label, text.clone()).child(text)
            })
    }
}
