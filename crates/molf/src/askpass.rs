//! molf as `ssh`'s `SSH_ASKPASS` (D201): when another computer wants a
//! password, a key's passphrase or a yes for a host it has not seen, `ssh`
//! runs this executable with its question as the one argument, and takes
//! what it prints as the answer. The window that started `ssh` set
//! `MOLF_ASKPASS` so that `main` knows the argument is a question, not a
//! folder (`link::Remote`).
//!
//! The question is `ssh`'s own words, shown as they are: they name the
//! user, the host and the key, and are data, not a message of ours.

use std::sync::{Arc, Mutex};

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::{
    App, AppContext as _, Bounds, Context, Entity, Focusable as _, SharedString, Subscription, Window, WindowBounds,
    WindowOptions, div, prelude::*, px, size,
};
use molf_platform::{Dirs, Platform};
use molf_settings::{GuiSettings, Store};

use crate::{fonts, t, themes};

/// The variable the window sets on the `ssh` it starts.
pub const VARIABLE: &str = "MOLF_ASKPASS";

/// Asks, prints the answer and returns 0; returns 1 when the person said
/// no — `ssh` then gives up on that way in.
pub fn run(question: String) -> i32 {
    let answer: Arc<Mutex<Option<String>>> = Arc::default();
    let given = answer.clone();
    gpui_kit::application().with_assets(crate::assets::Assets).run(move |cx: &mut App| {
        fonts::register(cx);
        gpui_kit::init(cx);
        themes::init(cx);
        let dirs = Dirs::resolve(&[]);
        let settings = Store::<GuiSettings>::open(dirs.settings_file(), Platform::current());
        crate::i18n::select(&settings.settings().appearance.language);
        themes::apply(&settings.settings().appearance, cx.window_appearance(), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(480.), px(220.)), cx))),
            app_id: Some("molf".to_string()),
            ..Default::default()
        };
        let opened = gpui_kit::open_window(options, cx, |window, cx| {
            window.set_window_title(&t!("askpass-title"));
            cx.new(|cx| AskPass::new(question.clone(), given.clone(), window, cx))
        });
        if let Err(error) = opened {
            tracing::error!("askpass: no window: {error}");
            cx.quit();
        }
        cx.activate(true);
    });
    match answer.lock().unwrap().take() {
        Some(text) => {
            println!("{text}");
            0
        }
        None => 1,
    }
}

struct AskPass {
    question: SharedString,
    input: Entity<InputState>,
    answer: Arc<Mutex<Option<String>>>,
    _subscription: Subscription,
}

impl AskPass {
    fn new(question: String, answer: Arc<Mutex<Option<String>>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).masked(secret(&question)));
        let subscription = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.answer(cx);
            }
        });
        let handle = input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        Self { question: question.into(), input, answer, _subscription: subscription }
    }

    fn answer(&mut self, cx: &mut Context<Self>) {
        *self.answer.lock().unwrap() = Some(self.input.read(cx).value().to_string());
        cx.quit();
    }
}

/// A password or a passphrase is not shown as it is typed; a yes for a
/// host key is.
fn secret(question: &str) -> bool {
    let lower = question.to_lowercase();
    lower.contains("password") || lower.contains("passphrase") || lower.contains("pin")
}

impl Render for AskPass {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .size_full()
            .p_4()
            .gap_3()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(div().text_sm().child(self.question.clone()))
            .child(Input::new(&self.input))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("askpass-cancel").label(t!("dialog-cancel")).small().on_click(|_, _, cx| cx.quit()),
                    )
                    .child(
                        Button::new("askpass-ok")
                            .label(t!("askpass-ok"))
                            .primary()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.answer(cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::secret;

    #[test]
    fn a_secret_is_masked_and_a_yes_is_not() {
        assert!(secret("ada@devbox's password: "));
        assert!(secret("Enter passphrase for key '/home/ada/.ssh/id_ed25519': "));
        assert!(!secret("Are you sure you want to continue connecting (yes/no/[fingerprint])? "));
    }
}
