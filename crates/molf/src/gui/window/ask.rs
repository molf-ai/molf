//! `ssh`'s question as a sheet under the top strips (D213).

use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::{AnyElement, Context, Focusable, SharedString, Window, div, prelude::*};

use super::WindowView;
use crate::gui::look;
use crate::gui::scale::rems_from_px;
use crate::gui::shell::{self};
use crate::t;

impl WindowView {
    /// `ssh`'s question, in the window in front, as a sheet under the top
    /// strips (D213): the known ones in words of ours, anything else as `ssh`
    /// put it. Enter answers, Escape and Cancel say no.
    pub(super) fn ask_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        use crate::askpass::Asked;
        use gpui_kit::component::{
            Sizable as _,
            button::{Button, ButtonVariants as _},
            input::{Input, InputEvent, InputState},
            v_flex,
        };
        let (id, host, asked) = {
            let shell = shell::shell(cx);
            let shell = shell.read(cx);
            let pending = shell.ask().filter(|_| shell.model().active_window() == self.id);
            match pending {
                Some(p) => (p.id, p.host.clone(), p.asked.clone()),
                None => {
                    self.ask = None;
                    return None;
                }
            }
        };
        if self.ask.as_ref().is_none_or(|(asked, _, _)| *asked != id) {
            let input = cx.new(|cx| InputState::new(window, cx).masked(asked.secret()));
            let subscription = cx.subscribe_in(&input, window, move |this, input, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    let answer = input.read(cx).value().to_string();
                    this.answer_ask(id, Some(answer), window, cx);
                }
            });
            let handle = input.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
            self.ask = Some((id, input, subscription));
        }
        let input = self.ask.as_ref().map(|(_, input, _)| input.clone())?;
        let (title, detail): (String, Option<String>) = match &asked {
            Asked::Passphrase { key } => (t!("ask-passphrase", key = key.as_str()), None),
            Asked::Password { account } => (t!("ask-password", account = account.as_str()), None),
            Asked::NewHost { host, fingerprint } => {
                (t!("ask-new-host", host = host.as_str()), Some(fingerprint.clone()))
            }
            Asked::Other { question, .. } => (t!("ask-other"), Some(question.clone())),
        };
        let trust = asked.trust();
        let theme = cx.theme();
        let sheet = v_flex()
            .id("ask-sheet")
            .debug_selector(|| "ask-sheet".into())
            .absolute()
            // Under the top strips, floating as the cards do (D287).
            .top(rems_from_px(look::GAP + 2. * look::STRIP_INSET + look::STRIP_HEIGHT))
            .left_0()
            .right_0()
            .flex()
            .items_center()
            .child(
                v_flex()
                    .w(rems_from_px(440.))
                    .p_5()
                    .gap_3()
                    .bg(theme.popover)
                    .border_1()
                    .border_color(theme.border)
                    .rounded(rems_from_px(look::PANEL_RADIUS))
                    .shadow_lg()
                    .on_action(cx.listener(move |this, _: &gpui_kit::component::input::Escape, window, cx| {
                        this.answer_ask(id, None, window, cx)
                    }))
                    .child(
                        v_flex()
                            .gap_1()
                            .child(div().text_xs().text_color(theme.muted_foreground).child(SharedString::from(host)))
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                    .child(SharedString::from(title)),
                            )
                            .children(detail.map(|detail| {
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .font_family(theme.mono_font_family.clone())
                                    .child(SharedString::from(detail))
                            })),
                    )
                    .when(!trust, |sheet| sheet.child(Input::new(&input)))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(SharedString::from(t!("ask-not-kept"))),
                            )
                            .child(
                                Button::new("ask-cancel")
                                    .debug_selector(|| "ask-cancel".into())
                                    .label(t!("dialog-cancel"))
                                    .ghost()
                                    .small()
                                    .on_click(
                                        cx.listener(move |this, _, window, cx| this.answer_ask(id, None, window, cx)),
                                    ),
                            )
                            .child(
                                Button::new("ask-ok")
                                    .debug_selector(|| "ask-ok".into())
                                    .label(if trust { t!("ask-trust") } else { t!("ask-connect") })
                                    .primary()
                                    .small()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let answer = if trust {
                                            "yes".to_string()
                                        } else {
                                            this.ask
                                                .as_ref()
                                                .map(|(_, input, _)| input.read(cx).value().to_string())
                                                .unwrap_or_default()
                                        };
                                        this.answer_ask(id, Some(answer), window, cx)
                                    })),
                            ),
                    ),
            );
        Some(sheet.into_any_element())
    }

    pub(super) fn answer_ask(&mut self, id: u64, answer: Option<String>, _: &mut Window, cx: &mut Context<Self>) {
        self.ask = None;
        let here = self.id;
        shell::later(cx, move |shell, cx| {
            shell.answer_ask(id, answer, cx);
            shell.focus_terminal(here, cx);
        });
        cx.notify();
    }
}
