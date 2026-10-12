//! A computer's own page (D219): how it stands, what it is called, how this
//! app reaches it, and — last, being rare and destructive — taking it out.
//!
//! The name is the computer's, in its `daemon.json` (D218): a rename here
//! reaches every window and phone. How it is reached is this app's, the
//! entry in `computers` of `settings.json`.

use gpui_kit::component::{
    Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::DialogFooter,
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::{
    AnyElement, App, Context, Entity, Focusable as _, Hsla, IntoElement, ParentElement as _, SharedString, Styled as _,
    Subscription, Window, div, prelude::*,
};
use molf_proto::SettingEdit;

use super::{
    SettingsView, mono,
    widgets::{Colors, card, danger_button, note, row},
    with_shell,
};
use crate::gui::{
    computer::status::Kind,
    scale::rems_from_px,
    shell,
    table::{Computer, HERE},
};
use crate::t;

pub struct State {
    name: Entity<InputState>,
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsView>, subscriptions: &mut Vec<Subscription>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx));
        // Committed on Enter and when the field is left: a name half typed
        // is not a name yet.
        subscriptions.push(cx.subscribe_in(&name, window, |view, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                view.commit_name(cx);
            }
        }));
        Self { name }
    }
}

/// The colour of a computer's dot on its page, by its kind: the attention
/// colour only for what the person has to settle (D260).
fn color(kind: Kind, colors: Colors) -> Hsla {
    match kind {
        Kind::Connected => colors.success,
        Kind::NotConnected => colors.faint,
        Kind::ActionNeeded => colors.warning,
    }
}

impl SettingsView {
    /// The name as typed, into the computer's `daemon.json`; empty, or the
    /// host name itself, takes the key out and the host name stands.
    fn commit_name(&mut self, cx: &mut Context<Self>) {
        let typed = self.computer.name.read(cx).value().trim().to_string();
        let shell = shell::shell(cx).read(cx);
        let computer = shell.settings_computer();
        if typed == shell.computer_name(computer) || !shell.connected_to(computer) {
            return;
        }
        let value = (!typed.is_empty() && typed != shell.machine_of(computer).host).then(|| serde_json::json!(typed));
        with_shell(cx, move |shell, cx| shell.edit_daemon(vec![SettingEdit { path: vec!["name".into()], value }], cx));
    }

    pub(super) fn computer_page(&mut self, colors: Colors, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let shell = shell::shell(cx);
        let shell = shell.read(cx);
        let computer = shell.settings_computer();
        let here = computer == HERE;
        let name = shell.computer_name(computer);
        let key = shell.computer_key(computer);
        let connected = shell.connected_to(computer);
        let status = shell.status(computer);
        let sessions = shell.sessions_of(computer).len();
        let os = shell.machine_of(computer).os;
        let font = mono(cx);

        // The field follows the name unless the person is typing in it.
        let input = self.computer.name.clone();
        let focused = input.read(cx).focus_handle(cx).is_focused(window);
        if !focused && input.read(cx).value() != name.as_str() {
            input.update(cx, |input, cx| input.set_value(name.clone(), window, cx));
        }

        let action = status.action.map(|action| {
            Button::new("computer-page-action").label(crate::gui::computer::status::label(action)).small().on_click(
                move |_, _, cx| {
                    shell::later(cx, move |shell, cx| shell.retry_computer(computer, action.replaces(), cx))
                },
            )
        });
        let standing_card = card(
            colors,
            [h_flex()
                .min_h(rems_from_px(56.))
                .px_4()
                .py(rems_from_px(10.))
                .gap_3()
                .items_center()
                .child(div().flex_none().size(rems_from_px(8.)).rounded_full().bg(color(status.kind, colors)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(rems_from_px(2.))
                        .child(
                            div()
                                .text_sm()
                                .text_color(colors.strong)
                                .debug_selector(|| "computer-standing".into())
                                .child(status.head),
                        )
                        // The reason, under the kind; connected has none.
                        .children((status.kind != Kind::Connected).then(|| {
                            div()
                                .text_xs()
                                .line_height(rems_from_px(17.))
                                .text_color(colors.description)
                                .child(status.title)
                        }))
                        .children(status.detail.into_iter().map(|body| {
                            div().text_xs().line_height(rems_from_px(17.)).text_color(colors.description).child(body)
                        }))
                        // What `ssh` said, or where the server goes: as it
                        // came, the way a terminal would show it.
                        .children(status.said.map(|said| {
                            div()
                                .text_xs()
                                .font_family(font.clone())
                                .text_color(colors.description)
                                .debug_selector(|| "computer-said".into())
                                .child(said)
                        })),
                )
                .children(action)
                .into_any_element()],
        );

        let name_about =
            if here { t!("computer-name-about-here") } else { t!("computer-name-about", host = key.as_str()) };
        let name_card = card(
            colors,
            [row(
                colors,
                t!("computer-name"),
                Some(name_about.into()),
                div()
                    .w(rems_from_px(240.))
                    .debug_selector(|| "computer-name".into())
                    .child(Input::new(&self.computer.name).disabled(!connected)),
            )],
        );

        let mut page = v_flex().gap_6().child(standing_card).child(name_card);
        if here {
            page = page.child(note(colors, t!("computer-here-note")));
            return page.into_any_element();
        }

        let there = connected.then(|| {
            let system = molf_client::machine::os_name(os);
            row(colors, t!("computer-molf-there"), Some(t!("computer-same-build", os = system).into()), div())
        });
        let connection = v_flex()
            .gap_2()
            .child(card(
                colors,
                std::iter::once(row(
                    colors,
                    div()
                        .flex()
                        .gap_2()
                        .items_baseline()
                        .child(t!("computer-ssh"))
                        .child(div().font_family(font).text_sm().text_color(colors.description).child(key.clone())),
                    None,
                    div().debug_selector(|| "computer-change".into()).child(
                        Button::new("computer-change").label(t!("computer-change")).small().on_click(
                            move |_, window, cx| crate::gui::computer::add::open_add(Some(computer), window, cx),
                        ),
                    ),
                ))
                .chain(there),
            ))
            .child(note(colors, t!("computer-ssh-note")));

        let view = cx.entity();
        let remove = card(
            colors,
            [row(
                colors,
                t!("computer-remove"),
                Some(t!("computer-remove-about", computer = name.as_str()).into()),
                div().debug_selector(|| "computer-remove".into()).child(
                    danger_button(colors, "computer-remove", t!("computer-remove-button")).on_click(
                        move |_, window, cx| confirm_remove(view.clone(), computer, name.clone(), sessions, window, cx),
                    ),
                ),
            )],
        );
        page.child(connection).child(remove).into_any_element()
    }
}

/// Remove asks: the sessions there go on, only this app stops showing them.
fn confirm_remove(
    view: Entity<SettingsView>,
    computer: Computer,
    name: String,
    sessions: usize,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_alert_dialog(cx, move |alert, _, _| {
        let view = view.clone();
        alert
            .title(SharedString::from(t!("computer-remove-title", computer = name.as_str())))
            .description(SharedString::from(t!("computer-remove-body", computer = name.as_str(), count = sessions)))
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("computer-remove-cancel")
                            .label(t!("dialog-cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(div().debug_selector(|| "computer-remove-confirm".into()).child(
                        Button::new("computer-remove-confirm").label(t!("computer-remove-confirm")).danger().on_click(
                            move |_, window, cx| {
                                window.close_dialog(cx);
                                // The page it was on is gone with it.
                                let view = view.clone();
                                view.update(cx, |view, cx| view.go(super::Section::Computer, cx));
                                shell::later(cx, move |shell, cx| shell.remove_computer(computer, cx));
                            },
                        ),
                    )),
            )
    });
}
