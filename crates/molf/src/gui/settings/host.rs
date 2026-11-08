//! A host's own page (D219): how it stands, what it is called, how this
//! app reaches it, and — last, being rare and destructive — taking it out.
//!
//! The name is the host's, in its `daemon.json` (D218): a rename here
//! reaches every window and phone. How it is reached is this app's, the
//! entry in `hosts` of `settings.json`.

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
    host::status::Kind,
    scale::rems_from_px,
    shell,
    table::{HostId, LOCAL},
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

/// The colour of a host's dot on its page, by what the person has to do
/// — one colour for one meaning, as everywhere (D260, D342).
fn color(need: Option<Kind>, colors: Colors) -> Hsla {
    match need {
        None => colors.success,
        Some(Kind::Note) => colors.faint,
        Some(Kind::Progress) => colors.accent,
        Some(Kind::Action) => colors.warning,
        Some(Kind::Failure) => colors.danger,
    }
}

impl SettingsView {
    /// The name as typed, into the host's `daemon.json`; empty, or the
    /// hostname itself, takes the key out and the hostname stands.
    fn commit_name(&mut self, cx: &mut Context<Self>) {
        let typed = self.host.name.read(cx).value().trim().to_string();
        let shell = shell::shell(cx).read(cx);
        let host = shell.settings_host();
        if typed == shell.host_name(host) || !shell.connected_to(host) {
            return;
        }
        let value = (!typed.is_empty() && typed != shell.machine_of(host).hostname).then(|| serde_json::json!(typed));
        with_shell(cx, move |shell, cx| shell.edit_daemon(vec![SettingEdit { path: vec!["name".into()], value }], cx));
    }

    pub(super) fn host_page(&mut self, colors: Colors, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let shell = shell::shell(cx);
        let shell = shell.read(cx);
        let host = shell.settings_host();
        let here = host == LOCAL;
        let name = shell.host_name(host);
        let key = shell.host_key(host);
        let connected = shell.connected_to(host);
        let status = shell.status(host);
        let connected_now = status.connected();
        let share = shell
            .activity()
            .get(&crate::gui::activity::Source::Link(host))
            .and_then(|entry| entry.progress?.fraction());
        let sessions = shell.sessions_of(host).len();
        let os = shell.machine_of(host).os;
        let font = mono(cx);

        // The field follows the name unless the person is typing in it.
        let input = self.host.name.clone();
        let focused = input.read(cx).focus_handle(cx).is_focused(window);
        if !focused && input.read(cx).value() != name.as_str() {
            input.update(cx, |input, cx| input.set_value(name.clone(), window, cx));
        }

        let action = status.action.map(|action| {
            Button::new("host-page-action")
                .label(crate::gui::host::status::label(action))
                .small()
                .on_click(move |_, _, cx| shell::later(cx, move |shell, cx| shell.act_on(host, action, cx)))
        });
        let standing_card = card(
            colors,
            [h_flex()
                .min_h(rems_from_px(56.))
                .px_4()
                .py(rems_from_px(10.))
                .gap_3()
                .items_center()
                .child(div().flex_none().size(rems_from_px(8.)).rounded_full().bg(color(status.need, colors)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(rems_from_px(2.))
                        .child(
                            div()
                                .text_sm()
                                .text_color(colors.strong)
                                .debug_selector(|| "host-standing".into())
                                .child(status.head),
                        )
                        // The reason, under the kind; connected has none.
                        .children((!connected_now).then(|| {
                            div()
                                .text_xs()
                                .line_height(rems_from_px(17.))
                                .text_color(colors.description)
                                .child(status.title)
                        }))
                        .children(status.detail.into_iter().map(|body| {
                            div().text_xs().line_height(rems_from_px(17.)).text_color(colors.description).child(body)
                        }))
                        // How far the copy of the server has come.
                        .children(share.map(|share| crate::gui::activity::row::bar(share, cx)))
                        // What `ssh` said, or where the server goes: as it
                        // came, the way a terminal would show it.
                        .children(status.said.map(|said| {
                            div()
                                .text_xs()
                                .font_family(font.clone())
                                .text_color(colors.description)
                                .debug_selector(|| "host-said".into())
                                .child(said)
                        })),
                )
                .children(action)
                .into_any_element()],
        );

        let name_about =
            if here { t!("host-name-about-here") } else { t!("host-name-about", destination = key.as_str()) };
        let name_card = card(
            colors,
            [row(
                colors,
                t!("host-name"),
                Some(name_about.into()),
                div()
                    .w(rems_from_px(240.))
                    .debug_selector(|| "host-name".into())
                    .child(Input::new(&self.host.name).disabled(!connected)),
            )],
        );

        let mut page = v_flex().gap_6().child(standing_card).child(name_card);
        if here {
            page = page.child(note(colors, t!("host-here-note")));
            return page.into_any_element();
        }

        let there = connected.then(|| {
            let system = molf_client::machine::os_name(os);
            row(colors, t!("host-molf-there"), Some(t!("host-same-build", os = system).into()), div())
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
                        .child(t!("host-ssh"))
                        .child(div().font_family(font).text_sm().text_color(colors.description).child(key.clone())),
                    None,
                    div().debug_selector(|| "host-change".into()).child(
                        Button::new("host-change")
                            .label(t!("host-change"))
                            .small()
                            .on_click(move |_, window, cx| crate::gui::host::add::open_add(Some(host), window, cx)),
                    ),
                ))
                .chain(there),
            ))
            .child(note(colors, t!("host-ssh-note")));

        let view = cx.entity();
        let remove = card(
            colors,
            [row(
                colors,
                t!("host-remove"),
                Some(t!("host-remove-about", host = name.as_str()).into()),
                div().debug_selector(|| "host-remove".into()).child(
                    danger_button(colors, "host-remove", t!("host-remove-button")).on_click(move |_, window, cx| {
                        confirm_remove(view.clone(), host, name.clone(), sessions, window, cx)
                    }),
                ),
            )],
        );
        page.child(connection).child(remove).into_any_element()
    }
}

/// Remove asks: the sessions there go on, only this app stops showing them.
fn confirm_remove(
    view: Entity<SettingsView>,
    host: HostId,
    name: String,
    sessions: usize,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_alert_dialog(cx, move |alert, _, _| {
        let view = view.clone();
        alert
            .title(SharedString::from(t!("host-remove-title", host = name.as_str())))
            .description(SharedString::from(t!("host-remove-body", host = name.as_str(), count = sessions)))
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("host-remove-cancel")
                            .label(t!("dialog-cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(div().debug_selector(|| "host-remove-confirm".into()).child(
                        Button::new("host-remove-confirm").label(t!("host-remove-confirm")).danger().on_click(
                            move |_, window, cx| {
                                window.close_dialog(cx);
                                // The page it was on is gone with it.
                                let view = view.clone();
                                view.update(cx, |view, cx| view.go(super::Section::Host, cx));
                                shell::later(cx, move |shell, cx| shell.remove_host(host, cx));
                            },
                        ),
                    )),
            )
    });
}
