//! Settings → Integrations (D400): what the host the pages are about is
//! connected to, a card per service — paste.dev.su, OpenRouter (D459) — and
//! whether its agents get paste.dev.su's tools; below them the models the
//! "+" menu's DeepSeek offers, which are this window's (`openrouter.*` of
//! `settings.json`), the same for every host.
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
    link::Link,
    v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, IntoElement, ParentElement as _, SharedString,
    Styled as _, Subscription, Window, div, prelude::*,
};
use molf_proto::{CallResult, IntegrationInfo, OPENROUTER, PASTEDEV, Secret, openrouter_model_ok};
use molf_settings::Edit;

use super::{
    SettingsView, daemon_set, mono,
    widgets::{Colors, card, chip, danger_button, letter, note, row, section, stacked_row, switch},
    with_shell,
};
use crate::gui::{
    scale::{rems_from_px, scaled_px},
    shell,
    table::HostId,
};
use crate::t;

/// OpenRouter's pages the models section links to: the vendor's models,
/// and every one.
const DEEPSEEK_PAGE: &str = "https://openrouter.ai/deepseek";
const MODELS_PAGE: &str = "https://openrouter.ai/models";

/// A service of the page: its card and its sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    Paste,
    OpenRouter,
}

impl Service {
    const ALL: [Service; 2] = [Service::Paste, Service::OpenRouter];

    /// Its id among the integrations.
    fn id(self) -> &'static str {
        match self {
            Service::Paste => PASTEDEV,
            Service::OpenRouter => OPENROUTER,
        }
    }

    /// Product names: not translated.
    fn name(self) -> &'static str {
        match self {
            Service::Paste => "paste.dev.su",
            Service::OpenRouter => "OpenRouter",
        }
    }

    fn letter(self) -> &'static str {
        match self {
            Service::Paste => "P",
            Service::OpenRouter => "O",
        }
    }

    /// Where the service is unless the person says otherwise: what the
    /// address field shows. The daemon has the same default.
    fn base(self) -> &'static str {
        match self {
            Service::Paste => "https://paste.dev.su",
            Service::OpenRouter => "https://openrouter.ai/api",
        }
    }

    fn connect_selector(self) -> &'static str {
        match self {
            Service::Paste => "integration-connect-pastedev",
            Service::OpenRouter => "integration-connect-openrouter",
        }
    }

    fn status_selector(self) -> &'static str {
        match self {
            Service::Paste => "integration-status-pastedev",
            Service::OpenRouter => "integration-status-openrouter",
        }
    }

    fn disconnect_selector(self) -> &'static str {
        match self {
            Service::Paste => "integration-disconnect-pastedev",
            Service::OpenRouter => "integration-disconnect-openrouter",
        }
    }

    fn about(self) -> String {
        match self {
            Service::Paste => t!("settings-integration-pastedev-about"),
            Service::OpenRouter => t!("settings-integration-openrouter-about"),
        }
    }

    fn connect_title(self, host: &str) -> String {
        match self {
            Service::Paste => t!("settings-integration-connect-title", host = host),
            Service::OpenRouter => t!("settings-integration-openrouter-connect-title", host = host),
        }
    }

    /// What its secret is called: paste.dev.su's a token, OpenRouter's a key.
    fn secret(self) -> String {
        match self {
            Service::Paste => t!("settings-integration-token"),
            Service::OpenRouter => t!("settings-integration-key"),
        }
    }

    fn placeholder(self) -> String {
        match self {
            Service::Paste => t!("settings-integration-token-placeholder"),
            Service::OpenRouter => t!("settings-integration-openrouter-key-placeholder"),
        }
    }

    fn secret_about(self, host: &str) -> String {
        match self {
            Service::Paste => t!("settings-integration-token-about", host = host),
            Service::OpenRouter => t!("settings-integration-openrouter-key-about", host = host),
        }
    }

    fn secret_missing(self) -> String {
        match self {
            Service::Paste => t!("settings-integration-token-missing"),
            Service::OpenRouter => t!("settings-integration-key-missing"),
        }
    }

    fn base_about(self) -> String {
        match self {
            Service::Paste => t!("settings-integration-base-about"),
            Service::OpenRouter => t!("settings-integration-openrouter-base-about"),
        }
    }

    fn checking(self) -> String {
        match self {
            Service::Paste => t!("settings-integration-checking"),
            Service::OpenRouter => t!("settings-integration-openrouter-checking"),
        }
    }

    fn disconnect_title(self, host: &str) -> String {
        match self {
            Service::Paste => t!("settings-integration-disconnect-title", host = host),
            Service::OpenRouter => t!("settings-integration-openrouter-disconnect-title", host = host),
        }
    }

    fn disconnect_body(self, host: &str) -> String {
        match self {
            Service::Paste => t!("settings-integration-disconnect-body", host = host),
            Service::OpenRouter => t!("settings-integration-openrouter-disconnect-body", host = host),
        }
    }
}

/// The models section's fields: a model to add, the small model.
pub struct State {
    model: Entity<InputState>,
    small: Entity<InputState>,
    /// What was typed to add and is no model's id: said under the models
    /// until the next try.
    wrong_model: Option<String>,
    /// What was typed as the small model and is no model's id: said under
    /// its own field while the field holds something other than the one
    /// in use.
    wrong_small: Option<String>,
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsView>, subscriptions: &mut Vec<Subscription>) -> Self {
        let model = cx.new(|cx| InputState::new(window, cx).placeholder(t!("settings-openrouter-model-add")));
        let small = cx.new(|cx| InputState::new(window, cx));
        subscriptions.push(cx.subscribe_in(&model, window, |view, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                view.add_model(window, cx);
            }
        }));
        // Committed on Enter and when the field is left, as a command line is.
        subscriptions.push(cx.subscribe_in(&small, window, |view, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                view.commit_small_model(cx);
            }
        }));
        Self { model, small, wrong_model: None, wrong_small: None }
    }
}

impl SettingsView {
    pub(super) fn integrations_page(
        &mut self,
        colors: Colors,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let host = self.about(cx);
        let shell = shell::shell(cx);
        let (connected, infos, name, agents) = {
            let shell = shell.read(cx);
            let infos: Vec<Option<IntegrationInfo>> = Service::ALL
                .iter()
                .map(|service| shell.integrations_of(host).iter().find(|info| info.id == service.id()).cloned())
                .collect();
            let agents = shell.daemon_settings_of(host).map(|daemon| daemon.settings.integrations.agents);
            (shell.connected_to(host), infos, shell.host_name(host), agents)
        };
        if !connected {
            return self.waiting(colors, cx);
        }
        let font = mono(cx);
        let cards = Service::ALL
            .iter()
            .zip(&infos)
            .map(|(service, info)| service_card(*service, colors, host, &name, info.as_ref(), font.clone()));
        let mut page = v_flex().gap_6().child(section(
            colors,
            t!("settings-integrations-services"),
            v_flex().gap_3().children(cards),
        ));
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
        page.child(note(colors, t!("settings-integrations-note", host = name.as_str())))
            .child(self.openrouter_models(colors, font, window, cx))
            .into_any_element()
    }

    /// The models DeepSeek offers in the "+" menu, the small model, and
    /// where to find more (D459): the window's, for every host.
    fn openrouter_models(
        &mut self,
        colors: Colors,
        font: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let settings = shell::shell(cx).read(cx).settings().openrouter.clone();
        let small = self.integrations.small.clone();
        let focused = small.read(cx).focus_handle(cx).is_focused(window);
        if !focused && small.read(cx).value() != settings.small_model.as_str() {
            let value = settings.small_model.clone();
            small.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        // Shown again, the one in use was not refused.
        if small.read(cx).value() == settings.small_model.as_str() {
            self.integrations.wrong_small = None;
        }
        let chips = settings.models.iter().enumerate().map(|(index, model)| {
            let removed = model.clone();
            chip(
                colors,
                ("remove-model", index),
                model.clone(),
                Some(font.clone()),
                move |_, _, cx| SettingsView::remove_model(removed.clone(), cx),
                t!("settings-remove").into(),
            )
        });
        let models = v_flex()
            .gap(rems_from_px(10.))
            .child(
                h_flex().flex_wrap().gap(rems_from_px(6.)).children(chips).child(
                    div()
                        .debug_selector(|| "openrouter-model-add".into())
                        .w(rems_from_px(260.))
                        .child(Input::new(&self.integrations.model).small().font_family(font.clone())),
                ),
            )
            .children(
                self.integrations.wrong_model.clone().map(|wrong| refusal(colors, "openrouter-model-wrong", &wrong)),
            );
        let links = h_flex()
            .px_4()
            .py(rems_from_px(12.))
            .gap_4()
            .text_sm()
            .child(Link::new("openrouter-deepseek").href(DEEPSEEK_PAGE).child(t!("settings-openrouter-deepseek-page")))
            .child(Link::new("openrouter-models").href(MODELS_PAGE).child(t!("settings-openrouter-models-page")));
        v_flex()
            .gap_2()
            .child(section(
                colors,
                t!("settings-openrouter"),
                card(
                    colors,
                    [
                        stacked_row(
                            colors,
                            t!("settings-openrouter-models"),
                            Some(t!("settings-openrouter-models-about").into()),
                            models,
                        ),
                        row(
                            colors,
                            t!("settings-openrouter-small"),
                            Some(t!("settings-openrouter-small-about").into()),
                            v_flex()
                                .w(rems_from_px(260.))
                                .gap_1()
                                .child(
                                    div()
                                        .debug_selector(|| "openrouter-small-model".into())
                                        .child(Input::new(&small).font_family(font)),
                                )
                                .children(
                                    self.integrations
                                        .wrong_small
                                        .clone()
                                        .map(|wrong| refusal(colors, "openrouter-small-wrong", &wrong)),
                                ),
                        ),
                        links.into_any_element(),
                    ],
                ),
            ))
            .child(note(colors, t!("settings-openrouter-note")))
    }

    /// The typed model at the end of the list, unless it is there already;
    /// one that is no model's id stays in the field and is said.
    fn add_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.integrations.model.read(cx).value().trim().to_string();
        if typed.is_empty() {
            return;
        }
        if !openrouter_model_ok(&typed) {
            self.integrations.wrong_model = Some(typed);
            cx.notify();
            return;
        }
        self.integrations.wrong_model = None;
        self.integrations.model.update(cx, |input, cx| input.set_value("", window, cx));
        let mut models = shell::shell(cx).read(cx).settings().openrouter.models.clone();
        if models.contains(&typed) {
            cx.notify();
            return;
        }
        models.push(typed);
        with_shell(cx, move |shell, cx| shell.edit_settings(vec![Edit::set(&["openrouter", "models"], models)], cx));
    }

    fn remove_model(model: String, cx: &mut App) {
        with_shell(cx, move |shell, cx| {
            let mut models = shell.settings().openrouter.models.clone();
            models.retain(|entry| *entry != model);
            shell.edit_settings(vec![Edit::set(&["openrouter", "models"], models)], cx)
        });
    }

    /// The small model as typed; one that is no model's id is said under
    /// its field, and the field shows the one in use again once it is left.
    fn commit_small_model(&mut self, cx: &mut Context<Self>) {
        let typed = self.integrations.small.read(cx).value().trim().to_string();
        if typed == shell::shell(cx).read(cx).settings().openrouter.small_model {
            return;
        }
        if !openrouter_model_ok(&typed) {
            self.integrations.wrong_small = Some(typed);
            cx.notify();
            return;
        }
        self.integrations.wrong_small = None;
        with_shell(cx, move |shell, cx| {
            shell.edit_settings(vec![Edit::set(&["openrouter", "small_model"], typed)], cx)
        });
    }
}

/// What was typed into a models field and is no model's id, said under it.
fn refusal(colors: Colors, selector: &'static str, typed: &str) -> impl IntoElement + use<> {
    div()
        .debug_selector(move || selector.into())
        .text_xs()
        .text_color(colors.warning)
        .child(t!("settings-openrouter-model-wrong", model = typed))
}

/// A service: what it is, how it stands, and Connect or Disconnect.
fn service_card(
    service: Service,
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
            .child(crate::errors::describe_integration(service.id(), problem, None))
    });
    let base = info.and_then(|info| info.base_url.clone()).filter(|base| base != service.base());
    let action: AnyElement = if connected {
        let name = name.to_string();
        let selector = service.disconnect_selector();
        div()
            .debug_selector(move || selector.into())
            .child(
                danger_button(colors, selector, t!("settings-integration-disconnect"))
                    .on_click(move |_, window, cx| confirm_disconnect(service, host, name.clone(), window, cx)),
            )
            .into_any_element()
    } else {
        let selector = service.connect_selector();
        div()
            .debug_selector(move || selector.into())
            .child(
                Button::new(selector)
                    .label(t!("settings-integration-connect"))
                    .primary()
                    .small()
                    .h(rems_from_px(32.))
                    .on_click(move |_, window, cx| open_connect(service, host, window, cx)),
            )
            .into_any_element()
    };
    let status = service.status_selector();
    card(
        colors,
        [h_flex()
            .min_h(rems_from_px(72.))
            .px_4()
            .py(rems_from_px(12.))
            .gap_3()
            .items_center()
            .child(letter(colors, service.letter(), 32.))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(rems_from_px(2.))
                    .child(div().text_sm().text_color(colors.strong).child(service.name()))
                    .child(
                        div()
                            .text_xs()
                            .line_height(rems_from_px(17.))
                            .text_color(colors.description)
                            .child(service.about()),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .debug_selector(move || status.into())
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

fn confirm_disconnect(service: Service, host: HostId, name: String, window: &mut Window, cx: &mut App) {
    window.open_alert_dialog(cx, move |alert, _, _| {
        alert
            .title(SharedString::from(service.disconnect_title(name.as_str())))
            .description(SharedString::from(service.disconnect_body(name.as_str())))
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
                                    with_shell(cx, move |shell, _| shell.disconnect_integration(host, service.id()));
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

/// "Connect paste.dev.su", "Connect OpenRouter": the secret, where the
/// service is, Connect.
pub struct ConnectSheet {
    service: Service,
    host: HostId,
    token: Entity<InputState>,
    base: Entity<InputState>,
    phase: Phase,
    _subscriptions: Vec<Subscription>,
}

pub fn open_connect(service: Service, host: HostId, window: &mut Window, cx: &mut App) {
    let name = shell::shell(cx).read(cx).host_name(host);
    let view = cx.new(|cx| {
        let token = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder(service.placeholder()));
        // Empty is the service's usual address, which the placeholder shows.
        let base = cx.new(|cx| InputState::new(window, cx).placeholder(service.base()));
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
        ConnectSheet { service, host, token, base, phase: Phase::Idle, _subscriptions: subscriptions }
    });
    let focus = view.read(cx).token.read(cx).focus_handle(cx);
    let content = view.clone();
    window.open_dialog(cx, move |dialog, window, _| {
        let view = content.clone();
        dialog
            .title(SharedString::from(service.connect_title(name.as_str())))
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
            self.phase = Phase::Failed(self.service.secret_missing());
            cx.notify();
            return;
        }
        let base = self.base.read(cx).value().trim().trim_end_matches('/').to_string();
        // The service's usual address is the daemon's to know.
        let base = (!base.is_empty() && base != self.service.base()).then_some(base);
        self.phase = Phase::Connecting;
        cx.notify();
        let (view, host, id) = (cx.weak_entity(), self.host, self.service.id());
        shell::later(cx, move |shell, _| {
            shell.connect_integration(host, id, Secret::new(token), base, move |shell, result, cx| {
                let failed = match result {
                    CallResult::Integrations { .. } => None,
                    CallResult::Error(error) => {
                        Some(crate::errors::describe_for(id, &error, shell.daemon_named(host).as_deref()))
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
        let service = self.service;
        let outcome = match &self.phase {
            Phase::Idle => None,
            Phase::Connecting => Some(
                h_flex()
                    .gap_2()
                    .items_center()
                    .text_sm()
                    .child(div().size(rems_from_px(6.)).rounded_full().bg(primary))
                    .child(service.checking())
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
                    .child(label(service.secret()))
                    .child(
                        div()
                            .debug_selector(|| "integration-token".into())
                            .child(Input::new(&self.token).font_family(mono.clone()).disabled(connecting)),
                    )
                    .child(hint(service.secret_about(host.as_str()))),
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
                    .child(hint(service.base_about())),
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
