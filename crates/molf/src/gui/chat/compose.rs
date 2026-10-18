//! A field to write a message in, sent whole (D291): under a terminal as its
//! compose bar, and at the foot of the chat. Typing stays in this window —
//! no keystroke crosses the network — and Enter hands the text to whoever
//! owns the field, which sends it as one `Submit`.
//!
//! Enter sends, Shift+Enter starts a new line, Esc in an empty field stops
//! the agent (Esc into the program), as Esc in its terminal would.

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    input::{Escape, InputEvent, Textarea, TextareaState},
};
use gpui_kit::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString, Subscription, Window, div, prelude::*,
};

use crate::{gui::scale::rems_from_px, t};

/// What the field asks of its owner.
pub enum ComposeEvent {
    /// The person sent this text; the field is empty again.
    Submit(String),
    /// Esc in an empty field: the program gets an Esc.
    Escape,
    /// The field's own close button: its owner puts it away.
    Close,
}

pub struct Compose {
    input: Entity<TextareaState>,
    /// What the hint under the field says the keys do.
    hint: SharedString,
    /// A message refused on its way, back into the field when it is drawn.
    returned: Option<String>,
    /// A close button beside the field: under a terminal, where the field
    /// comes and goes; not in the chat, where it is the way in.
    closable: bool,
    _subscription: Subscription,
}

impl EventEmitter<ComposeEvent> for Compose {}

impl Compose {
    pub fn new(placeholder: SharedString, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input =
            cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 10).submit_on_enter(true).placeholder(placeholder));
        let subscription = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { shift: false, secondary: false } = event {
                this.send(window, cx);
            }
        });
        Self { input, hint: t!("compose-hint").into(), returned: None, closable: false, _subscription: subscription }
    }

    pub fn closable(mut self, closable: bool) -> Self {
        self.closable = closable;
        self
    }

    /// The text as it stands, sent if there is any.
    pub fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.input.read(cx).value();
        // Trailing line breaks are the Enter the person meant, not text.
        let text = value.trim_end_matches(['\n', '\r']).to_string();
        if text.trim().is_empty() {
            return;
        }
        self.input.update(cx, |state, cx| state.set_value("", window, cx));
        cx.emit(ComposeEvent::Submit(text));
    }

    /// A message that did not go out comes back to the field on its next
    /// frame, unless something new has been written there meanwhile.
    pub fn give_back(&mut self, text: String, cx: &mut Context<Self>) {
        self.returned = Some(text);
        cx.notify();
    }

    /// The field's own handle, for a caller that focuses it later.
    pub fn field_focus(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }

    pub fn is_empty(&self, cx: &App) -> bool {
        self.input.read(cx).value().trim().is_empty()
    }

    fn on_escape(&mut self, _: &Escape, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_empty(cx) {
            cx.emit(ComposeEvent::Escape);
        } else {
            cx.propagate();
        }
    }
}

impl Focusable for Compose {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
}

impl Render for Compose {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(text) = self.returned.take()
            && self.is_empty(cx)
        {
            self.input.update(cx, |state, cx| state.set_value(text, window, cx));
        }
        let theme = cx.theme();
        let empty = self.is_empty(cx);
        let focused = self.focus_handle(cx).contains_focused(window, cx);
        let send = Button::new("compose-send")
            .icon(IconName::ArrowUp)
            .primary()
            .xsmall()
            .disabled(empty)
            .tooltip(t!("compose-send"))
            .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)));
        div()
            .debug_selector(|| "compose".to_string())
            .key_context("Compose")
            .on_action(cx.listener(Self::on_escape))
            .w_full()
            .flex()
            .flex_col()
            .gap(rems_from_px(4.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_end()
                    .gap(rems_from_px(6.))
                    .px(rems_from_px(8.))
                    .py(rems_from_px(6.))
                    .rounded(rems_from_px(8.))
                    .border_1()
                    .border_color(if focused { theme.ring } else { theme.border })
                    .bg(theme.background)
                    .child(div().flex_1().min_w_0().child(Textarea::new(&self.input).appearance(false)))
                    .child(send)
                    .when(self.closable, |row| {
                        row.child(
                            Button::new("compose-close")
                                .icon(IconName::Close)
                                .ghost()
                                .xsmall()
                                .tooltip(t!("compose-close"))
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(ComposeEvent::Close))),
                        )
                    }),
            )
            .child(
                div()
                    .px(rems_from_px(4.))
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(self.hint.clone()),
            )
    }
}
