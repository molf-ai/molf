//! Settings → Integrations (D400): what the host the pages are about is
//! connected to, a card per service, and whether its agents get them.
//!
//! The token is typed here and goes to that host's daemon in one call; it
//! is kept there (D401) and never comes back — the card shows only what the
//! daemon says of it: connected, whose, where, and what went wrong last.
//! This window holds it for as long as the sheet is open, in a masked
//! field, and nowhere else.

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::DialogFooter,
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, IntoElement, ParentElement as _, SharedString,
    Styled as _, Subscription, Window, div, prelude::*,
};
use molf_proto::{CallResult, IntegrationInfo, PASTEDEV, Secret};

use super::{
    SettingsView, daemon_set, mono,
    widgets::{Colors, card, danger_button, letter, note, row, section, switch},
    with_shell,
};
use crate::gui::{
    scale::{rems_from_px, scaled_px},
    shell,
    table::HostId,
};
use crate::t;

/// Where paste.dev.su is unless the person says otherwise: what the field
/// starts with. The daemon has the same default.
const BASE: &str = "https://paste.dev.su";

impl SettingsView {
    pub(super) fn integrations_page(&mut self, colors: Colors, cx: &mut Context<Self>) -> AnyElement {
        let host = self.about(cx);
        let shell = shell::shell(cx);
        let (connected, info, name, agents) = {
            let shell = shell.read(cx);
            let info = shell.integrations_of(host).iter().find(|info| info.id == PASTEDEV).cloned();
            let agents = shell.daemon_settings_of(host).map(|daemon| daemon.settings.integrations.agents);
            (shell.connected_to(host), info, shell.host_name(host), agents)
        };
        if !connected {
            return self.waiting(colors, cx);
        }
        let font = mono(cx);
        let pastedev = pastedev_card(colors, host, &name, info.as_ref(), font);
        let mut page = v_flex().gap_6().child(section(colors, t!("settings-integrations-services"), pastedev));
        if let Some(agents) = agents {
            let toggle = switch("integrations-agents", t!("settings-integrations-agents"), agents, |on, _, cx| {
                with_shell(cx, move |shell, cx| {
                    shell.edit_daemon(vec![daemon_set(&["integrations", "agents"], on)], cx)
                })
            });
            page = page.child(card(
                colors,
                [row(
                    colors,
                    t!("settings-integrations-agents"),
                    Some(t!("settings-integrations-agents-about", host = name.as_str()).into()),
                    toggle,
                )],
            ));
        }
        page.child(note(colors, t!("settings-integrations-note", host = name.as_str()))).into_any_element()
    }
}

/// paste.dev.su: what it is, how it stands, and Connect or Disconnect.
fn pastedev_card(
    colors: Colors,
    host: HostId,
    name: &str,
    info: Option<&IntegrationInfo>,
    font: SharedString,
) -> gpui_kit::Div {
    let connected = info.is_some_and(|info| info.connected);
    let (state, warn) = state_line(info);
    let problem = info.and_then(|info| info.problem.as_ref()).map(|problem| {
        div()
            .text_xs()
            .line_height(rems_from_px(17.))
            .text_color(colors.warning)
            .child(crate::errors::describe_integration(problem, None))
    });
    let base = info.and_then(|info| info.base_url.clone()).filter(|base| base != BASE);
    let action: AnyElement = if connected {
        let name = name.to_string();
        div()
            .debug_selector(|| "integration-disconnect".into())
            .child(
                danger_button(colors, "integration-disconnect", t!("settings-integration-disconnect"))
                    .on_click(move |_, window, cx| confirm_disconnect(host, name.clone(), window, cx)),
            )
            .into_any_element()
    } else {
        div()
            .debug_selector(|| "integration-connect-pastedev".into())
            .child(
                Button::new("integration-connect-pastedev")
                    .label(t!("settings-integration-connect"))
                    .primary()
                    .small()
                    .h(rems_from_px(32.))
                    .on_click(move |_, window, cx| open_connect(host, window, cx)),
            )
            .into_any_element()
    };
    card(
        colors,
        [h_flex()
            .min_h(rems_from_px(72.))
            .px_4()
            .py(rems_from_px(12.))
            .gap_3()
            .items_center()
            .child(letter(colors, "P", 32.))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(rems_from_px(2.))
                    // A product's name: not translated.
                    .child(div().text_sm().text_color(colors.strong).child("paste.dev.su"))
                    .child(
                        div()
                            .text_xs()
                            .line_height(rems_from_px(17.))
                            .text_color(colors.description)
                            .child(t!("settings-integration-pastedev-about")),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .debug_selector(|| "integration-status-pastedev".into())
                                    .text_xs()
                                    .text_color(if warn { colors.warning } else { colors.description })
                                    .child(state),
                            )
                            .children(
                                base.map(|base| div().font_family(font).text_xs().text_color(colors.faint).child(base)),
                            ),
                    )
                    .children(problem),
            )
            .child(div().flex_none().child(action))
            .into_any_element()],
    )
}

/// How the service stands, and whether that wants the person.
fn state_line(info: Option<&IntegrationInfo>) -> (String, bool) {
    match info {
        Some(info) if info.connected => {
            let words = match (&info.account, info.unverified) {
                (Some(account), _) => t!("settings-integration-connected-as", account = account.as_str()),
                (None, true) => t!("settings-integration-connected-unverified"),
                (None, false) => t!("settings-integration-connected"),
            };
            (words, info.problem.is_some())
        }
        _ => (t!("settings-integration-not-connected"), false),
    }
}

fn confirm_disconnect(host: HostId, name: String, window: &mut Window, cx: &mut App) {
    window.open_alert_dialog(cx, move |alert, _, _| {
        alert
            .title(SharedString::from(t!("settings-integration-disconnect-title", host = name.as_str())))
            .description(SharedString::from(t!("settings-integration-disconnect-body", host = name.as_str())))
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("integration-disconnect-cancel")
                            .label(t!("dialog-cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        div().debug_selector(|| "integration-disconnect-confirm".into()).child(
                            Button::new("integration-disconnect-confirm")
                                .label(t!("settings-integration-disconnect"))
                                .danger()
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    with_shell(cx, move |shell, _| shell.disconnect_integration(host, PASTEDEV));
                                }),
                        ),
                    ),
            )
    });
}

/// Where the sheet stands.
#[derive(Clone, PartialEq)]
enum Phase {
    Idle,
    /// The daemon is asking the service whom the token is for.
    Connecting,
    Failed(String),
}

/// "Connect paste.dev.su": the token, where the service is, Connect.
pub struct ConnectSheet {
    host: HostId,
    token: Entity<InputState>,
    base: Entity<InputState>,
    phase: Phase,
    _subscriptions: Vec<Subscription>,
}

pub fn open_connect(host: HostId, window: &mut Window, cx: &mut App) {
    let name = shell::shell(cx).read(cx).host_name(host);
    let view = cx.new(|cx| {
        let token = cx.new(|cx| {
            InputState::new(window, cx).masked(true).placeholder(t!("settings-integration-token-placeholder"))
        });
        // Empty is the service's usual address, which the placeholder shows.
        let base = cx.new(|cx| InputState::new(window, cx).placeholder(BASE));
        let mut subscriptions = Vec::new();
        for input in [&token, &base] {
            subscriptions.push(cx.subscribe_in(
                input,
                window,
                |this: &mut ConnectSheet, _, event, _, cx| match event {
                    InputEvent::PressEnter { .. } => this.connect(cx),
                    InputEvent::Change if matches!(this.phase, Phase::Failed(_)) => {
                        this.phase = Phase::Idle;
                        cx.notify();
                    }
                    _ => {}
                },
            ));
        }
        ConnectSheet { host, token, base, phase: Phase::Idle, _subscriptions: subscriptions }
    });
    let focus = view.read(cx).token.read(cx).focus_handle(cx);
    let content = view.clone();
    window.open_dialog(cx, move |dialog, window, _| {
        let view = content.clone();
        dialog
            .title(SharedString::from(t!("settings-integration-connect-title", host = name.as_str())))
            .w(scaled_px(500., window))
            // Enter is the fields' own Connect, which waits for the daemon.
            .on_ok(|_, _, _| false)
            .content(move |content, _, _| content.child(view.clone()))
    });
    window.defer(cx, move |window, cx| window.focus(&focus, cx));
}

impl ConnectSheet {
    fn connect(&mut self, cx: &mut Context<Self>) {
        if self.phase == Phase::Connecting {
            return;
        }
        let token = self.token.read(cx).value().trim().to_string();
        if token.is_empty() {
            self.phase = Phase::Failed(t!("settings-integration-token-missing"));
            cx.notify();
            return;
        }
        let base = self.base.read(cx).value().trim().trim_end_matches('/').to_string();
        // The service's usual address is the daemon's to know.
        let base = (!base.is_empty() && base != BASE).then_some(base);
        self.phase = Phase::Connecting;
        cx.notify();
        let (view, host) = (cx.weak_entity(), self.host);
        shell::later(cx, move |shell, _| {
            shell.connect_integration(host, PASTEDEV, Secret::new(token), base, move |shell, result, cx| {
                let failed = match result {
                    CallResult::Integrations { .. } => None,
                    CallResult::Error(error) => {
                        Some(crate::errors::describe_on(&error, shell.daemon_named(host).as_deref()))
                    }
                    other => Some(format!("{other:?}")),
                };
                let settings = shell.settings_window().map(|(handle, _)| handle);
                // Outside the shell's update: the sheet and its window are
                // updated, and the window reads the shell (W6).
                cx.defer(move |cx| {
                    let done = failed.is_none();
                    let _ = view.update(cx, |view, cx| {
                        view.phase = failed.map_or(Phase::Idle, Phase::Failed);
                        cx.notify();
                    });
                    if done && let Some(handle) = settings {
                        let _ = handle.update(cx, |_, window, cx| window.close_dialog(cx));
                    }
                });
            });
        });
    }
}

impl Render for ConnectSheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger, primary, mono) =
            (theme.muted_foreground, theme.danger, theme.primary, theme.mono_font_family.clone());
        let connecting = self.phase == Phase::Connecting;
        let label = |text: String| div().text_sm().child(text);
        let hint = |text: String| div().text_xs().text_color(muted).child(text);
        let host = shell::shell(cx).read(cx).host_name(self.host);
        let outcome = match &self.phase {
            Phase::Idle => None,
            Phase::Connecting => Some(
                h_flex()
                    .gap_2()
                    .items_center()
                    .text_sm()
                    .child(div().size(rems_from_px(6.)).rounded_full().bg(primary))
                    .child(t!("settings-integration-checking"))
                    .into_any_element(),
            ),
            Phase::Failed(why) => Some(
                div()
                    .debug_selector(|| "integration-failed".into())
                    .text_sm()
                    .text_color(danger)
                    .child(why.clone())
                    .into_any_element(),
            ),
        };
        v_flex()
            .gap_4()
            .child(
                v_flex()
                    .gap_2()
                    .child(label(t!("settings-integration-token")))
                    .child(
                        div()
                            .debug_selector(|| "integration-token".into())
                            .child(Input::new(&self.token).font_family(mono.clone()).disabled(connecting)),
                    )
                    .child(hint(t!("settings-integration-token-about", host = host.as_str()))),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(label(t!("settings-integration-base")))
                    .child(
                        div()
                            .debug_selector(|| "integration-base-url".into())
                            .child(Input::new(&self.base).font_family(mono).disabled(connecting)),
                    )
                    .child(hint(t!("settings-integration-base-about"))),
            )
            .children(outcome)
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("integration-cancel")
                            .label(t!("dialog-cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        div().debug_selector(|| "integration-confirm".into()).child(
                            Button::new("integration-confirm")
                                .label(t!("settings-integration-connect"))
                                .primary()
                                .loading(connecting)
                                .disabled(connecting)
                                .on_click(cx.listener(|this, _, _, cx| this.connect(cx))),
                        ),
                    ),
            )
    }
}
