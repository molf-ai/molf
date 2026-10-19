//! The daemon's automatic account policy, separately for each provider.

use gpui_kit::component::{
    Sizable as _, h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::{App, Context, Entity, Focusable as _, Subscription, Window, div, prelude::*};

use super::{
    Agent, SettingsView, daemon_set,
    widgets::{Colors, card, row, section, switch},
    with_shell,
};
use crate::{
    gui::{scale::rems_from_px, shell},
    t,
};

const KEYS: [&str; 2] = ["auto_switch_at", "codex_auto_switch_at"];
const IDS: [&str; 2] = ["account-threshold-claude", "account-threshold-codex"];
const SWITCHES: [&str; 2] = ["account-auto-claude", "account-auto-codex"];

pub(super) struct State {
    thresholds: [Entity<InputState>; 2],
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsView>, subscriptions: &mut Vec<Subscription>) -> Self {
        let thresholds = std::array::from_fn(|index| {
            let input = cx.new(|cx| InputState::new(window, cx));
            subscriptions.push(cx.subscribe_in(&input, window, move |view, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    view.commit_threshold(index, window, cx);
                }
            }));
            input
        });
        Self { thresholds }
    }
}

impl SettingsView {
    fn account_thresholds(&self, cx: &App) -> Option<[f32; 2]> {
        let config = &shell::shell(cx).read(cx).daemon_settings_of(self.about(cx))?.settings.accounts;
        Some([config.auto_switch_at.get(), config.codex_auto_switch_at.get()])
    }

    fn commit_threshold(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(values) = self.account_thresholds(cx) else { return };
        if values[index] == 0.0 {
            return;
        }
        let input = &self.accounts.thresholds[index];
        let value = input.read(cx).value().trim().parse::<u32>().ok().filter(|v| (50..=100).contains(v));
        match value {
            Some(value) if value as f32 != values[index] => with_shell(cx, move |shell, cx| {
                shell.edit_daemon(vec![daemon_set(&["accounts", KEYS[index]], value)], cx);
            }),
            None => {
                input.update(cx, |input, cx| input.set_value(values[index].to_string(), window, cx));
                with_shell(cx, |shell, cx| shell.notice(t!("settings-account-threshold-invalid"), cx));
            }
            _ => {}
        }
    }

    pub(super) fn accounts_page(
        &mut self,
        colors: Colors,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let Some(values) = self.account_thresholds(cx) else { return self.waiting(colors, cx) };
        let mut sections = Vec::new();
        for (index, agent) in Agent::ALL.into_iter().enumerate() {
            let value = values[index];
            let enabled = value > 0.0;
            let input = &self.accounts.thresholds[index];
            if !input.read(cx).focus_handle(cx).is_focused(window) {
                let shown = if enabled { value } else { 95.0 }.to_string();
                if input.read(cx).value() != shown.as_str() {
                    input.update(cx, |input, cx| input.set_value(shown, window, cx));
                }
            }
            let toggle = switch(SWITCHES[index], t!("settings-account-auto"), enabled, move |on, _, cx| {
                with_shell(cx, move |shell, cx| {
                    shell.edit_daemon(vec![daemon_set(&["accounts", KEYS[index]], if on { 95 } else { 0 })], cx)
                });
            });
            let threshold = h_flex()
                .gap_2()
                .child(
                    div()
                        .debug_selector(move || IDS[index].into())
                        .w(rems_from_px(72.))
                        .child(Input::new(input).small().disabled(!enabled)),
                )
                .child(t!("settings-account-percent"));
            sections.push(section(
                colors,
                agent.name(),
                card(
                    colors,
                    [
                        row(
                            colors,
                            t!("settings-account-auto"),
                            Some(t!("settings-account-auto-about").into()),
                            toggle,
                        ),
                        row(colors, t!("settings-account-threshold"), None, threshold),
                    ],
                ),
            ));
        }
        v_flex().gap_4().children(sections).into_any_element()
    }
}
