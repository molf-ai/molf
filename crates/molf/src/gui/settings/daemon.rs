//! The daemon's pages that are its own configuration: Sessions, Agents,
//! Background (C13). Values come from the daemon and edits go
//! to it; nothing here reads `daemon.json` itself.

use gpui_kit::component::{
    Disableable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::DialogFooter,
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::{
    AnyElement, App, Context, Entity, Focusable as _, IntoElement, ParentElement as _, SharedString, Styled as _,
    Subscription, Window, div, prelude::*,
};
use molf_proto::AgentState;
use serde_json::Value;

use super::{
    SettingsView, daemon_set, mono,
    widgets::{Colors, card, choice, danger_button, note, row, select, switch, tag},
    with_shell,
};
use crate::gui::scale::rems_from_px;
use crate::gui::shell;
use crate::t;

pub struct State {
    scrollback: Entity<InputState>,
    idle: Entity<InputState>,
    /// A shell by path, for "Other…".
    other_shell: Entity<InputState>,
    other: bool,
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsView>, subscriptions: &mut Vec<Subscription>) -> Self {
        let number = |window: &mut Window, cx: &mut Context<SettingsView>| cx.new(|cx| InputState::new(window, cx));
        let scrollback = number(window, cx);
        let idle = number(window, cx);
        let other_shell = cx.new(|cx| InputState::new(window, cx).placeholder("/usr/bin/fish"));
        // Committed on Enter and when the field is left: a number half typed
        // is not a setting yet.
        let commit = |input: &Entity<InputState>,
                      apply: fn(&mut SettingsView, &mut Window, &mut Context<SettingsView>)| {
            let input = input.clone();
            move |cx: &mut Context<SettingsView>, window: &mut Window| {
                cx.subscribe_in(&input, window, move |view, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                        apply(view, window, cx);
                    }
                })
            }
        };
        subscriptions.push(commit(&scrollback, |view, _, cx| view.commit_scrollback(cx))(cx, window));
        subscriptions.push(commit(&idle, |view, _, cx| view.commit_idle(cx))(cx, window));
        subscriptions.push(commit(&other_shell, |view, _, cx| view.commit_other_shell(cx))(cx, window));
        Self { scrollback, idle, other_shell, other: false }
    }
}

/// A whole number from a field, or `None` for anything else.
fn number(input: &Entity<InputState>, cx: &App) -> Option<u64> {
    input.read(cx).value().trim().parse().ok()
}

/// Puts `value` into a field unless the person is typing in it.
fn show(input: &Entity<InputState>, value: String, window: &mut Window, cx: &mut Context<SettingsView>) {
    let focused = input.read(cx).focus_handle(cx).is_focused(window);
    if !focused && input.read(cx).value() != value.as_str() {
        input.update(cx, |input, cx| input.set_value(value, window, cx));
    }
}

impl SettingsView {
    fn commit_scrollback(&mut self, cx: &mut Context<Self>) {
        if let Some(lines) = number(&self.daemon.scrollback, cx) {
            with_shell(cx, move |shell, cx| {
                shell.edit_daemon(vec![daemon_set(&["terminal", "scrollback"], lines)], cx)
            });
        }
    }

    fn commit_idle(&mut self, cx: &mut Context<Self>) {
        if let Some(seconds) = number(&self.daemon.idle, cx) {
            with_shell(cx, move |shell, cx| shell.edit_daemon(vec![daemon_set(&["idle_exit_seconds"], seconds)], cx));
        }
    }

    fn commit_other_shell(&mut self, cx: &mut Context<Self>) {
        let path = self.daemon.other_shell.read(cx).value().trim().to_string();
        if !path.is_empty() {
            with_shell(cx, move |shell, cx| shell.edit_daemon(vec![daemon_set(&["terminal", "shell"], path)], cx));
        }
    }

    /// A page of the daemon's without the daemon's word yet.
    fn waiting(&self, colors: Colors, cx: &App) -> AnyElement {
        let (shell, host) = (shell::shell(cx).read(cx), self.about(cx));
        let text = match (shell.connected_to(host), shell.daemon_named(host)) {
            (true, None) => t!("settings-daemon-asking"),
            (true, Some(name)) => t!("settings-daemon-asking-on", host = name.as_str()),
            (false, _) => shell.daemon_away(host),
        };
        div().text_sm().text_color(colors.description).child(text).into_any_element()
    }

    pub(super) fn sessions_page(&mut self, colors: Colors, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let shell = shell::shell(cx);
        let Some(daemon) = shell.read(cx).daemon_settings_of(self.about(cx)) else { return self.waiting(colors, cx) };
        let terminal = daemon.settings.terminal.clone();
        let font = mono(cx);
        show(&self.daemon.scrollback, terminal.scrollback.to_string(), window, cx);

        // The daemon's machine's, not this one's (spec/remote.md RM7).
        let machine = shell.read(cx).machine_of(self.about(cx)).clone();
        let login = shell_name(&machine.login_shell);
        let current = terminal.shell.as_ref().map(|program| program.as_str().to_string());
        let shown: AnyElement = match &current {
            None => h_flex()
                .gap_1()
                .child(t!("settings-shell-login"))
                .child("·")
                .child(div().font_family(font.clone()).text_size(rems_from_px(13.)).child(login.clone()))
                .into_any_element(),
            Some(path) => {
                div().font_family(font.clone()).text_size(rems_from_px(13.)).child(path.clone()).into_any_element()
            }
        };
        let shells = machine.shells;
        let view = cx.entity();
        let shell_select = select(colors, "shell", 300., shown, move |mut menu, _, _| {
            menu = menu.item(choice(
                format!("{} · {}", t!("settings-shell-login"), login),
                current.is_none(),
                |_, cx| {
                    with_shell(cx, |shell, cx| {
                        shell.edit_daemon(vec![daemon_set(&["terminal", "shell"], Value::Null)], cx)
                    })
                },
            ));
            for path in &shells {
                let picked = path.clone();
                menu = menu.item(choice(path.clone(), current.as_deref() == Some(path.as_str()), move |_, cx| {
                    let picked = picked.clone();
                    with_shell(cx, move |shell, cx| {
                        shell.edit_daemon(vec![daemon_set(&["terminal", "shell"], picked)], cx)
                    })
                }));
            }
            let view = view.clone();
            menu.separator().item(choice(t!("settings-shell-other"), false, move |_, cx| {
                view.update(cx, |view, cx| {
                    view.daemon.other = true;
                    cx.notify();
                })
            }))
        });
        let mut shell_rows = vec![row(
            colors,
            h_flex().gap_2().child(t!("settings-shell")).child(tag(colors, t!("settings-new-sessions"))),
            Some(t!("settings-shell-about").into()),
            shell_select,
        )];
        if self.daemon.other {
            shell_rows.push(
                div()
                    .px_4()
                    .pb_3()
                    .child(Input::new(&self.daemon.other_shell).font_family(font.clone()))
                    .into_any_element(),
            );
        }
        shell_rows.push(row(
            colors,
            t!("settings-scrollback"),
            Some(t!("settings-scrollback-about").into()),
            h_flex()
                .gap_2()
                .items_center()
                .child(div().w(rems_from_px(110.)).child(Input::new(&self.daemon.scrollback).font_family(font.clone())))
                .child(div().text_xs().text_color(colors.description).child(t!("settings-lines"))),
        ));

        let sessions = shell.read(cx).sessions_of(shell.read(cx).settings_host());
        let count = sessions.len();
        let working =
            sessions.iter().filter(|s| s.agent.as_ref().is_some_and(|a| a.state == AgentState::Working)).count();
        let named = shell.read(cx).daemon_named(shell.read(cx).settings_host());
        let restart_label = match &named {
            Some(name) => t!("settings-restart-on", host = name.as_str()),
            None => t!("settings-restart"),
        };
        let restart = danger_button(colors, "restart-daemon", t!("settings-restart-button"))
            .on_click(move |_, window, cx| confirm_restart(named.clone(), count, working, window, cx));
        let stop = danger_button(colors, "stop-all", t!("settings-stop-all-button"))
            .disabled(count == 0)
            .on_click(move |_, window, cx| confirm_stop_all(count, working, window, cx));

        v_flex()
            .gap_6()
            .child(card(colors, shell_rows))
            .child(note(colors, t!("settings-shell-integration-note")))
            .child(
                v_flex()
                    .gap_2()
                    .child(super::widgets::caption_text(
                        colors,
                        t!("settings-running-now", sessions = count, agents = working),
                    ))
                    .child(card(
                        colors,
                        [
                            row(colors, restart_label, Some(t!("settings-restart-about").into()), restart),
                            row(colors, t!("settings-stop-all"), Some(t!("settings-stop-all-about").into()), stop),
                        ],
                    ))
                    .child(note(colors, t!("settings-both-ask"))),
            )
            .into_any_element()
    }

    pub(super) fn agents_page(&mut self, colors: Colors, cx: &mut Context<Self>) -> AnyElement {
        let shell = shell::shell(cx);
        let Some(daemon) = shell.read(cx).daemon_settings_of(self.about(cx)) else { return self.waiting(colors, cx) };
        let names_from_agent = daemon.settings.agents.names_from_agent;
        let names = row(
            colors,
            t!("settings-follow-title"),
            Some(t!("settings-follow-title-about").into()),
            switch("names-from-agent", t!("settings-follow-title"), names_from_agent, |on, _, cx| {
                with_shell(cx, move |shell, cx| {
                    shell.edit_daemon(vec![daemon_set(&["agents", "names_from_agent"], on)], cx)
                })
            }),
        );
        v_flex().gap_6().child(card(colors, [names])).child(note(colors, t!("settings-agents-note"))).into_any_element()
    }

    pub(super) fn background_page(
        &mut self,
        colors: Colors,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let shell = shell::shell(cx);
        let Some(daemon) = shell.read(cx).daemon_settings_of(self.about(cx)) else { return self.waiting(colors, cx) };
        let (tray, idle, remote) =
            (daemon.settings.tray, daemon.settings.idle_exit_seconds, daemon.settings.net.enabled);
        show(&self.daemon.idle, idle.to_string(), window, cx);
        let font = mono(cx);
        let about = if remote { t!("settings-idle-net") } else { t!("settings-idle-about") };
        // The tray is this machine's: another host's daemon has no
        // desktop to put an icon on (spec/remote.md RM13).
        let here = shell.read(cx).settings_host() == crate::gui::table::LOCAL;
        let tray_row = here.then(|| {
            row(
                colors,
                t!("settings-tray"),
                Some(t!("settings-tray-about").into()),
                switch("tray", t!("settings-tray"), tray, |on, _, cx| {
                    with_shell(cx, move |shell, cx| shell.edit_daemon(vec![daemon_set(&["tray"], on)], cx))
                }),
            )
        });
        v_flex()
            .gap_6()
            .child(card(
                colors,
                tray_row.into_iter().chain([row(
                    colors,
                    div().when(remote, |this| this.text_color(colors.faint)).child(t!("settings-idle")),
                    Some(about.into()),
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .w(rems_from_px(80.))
                                .child(Input::new(&self.daemon.idle).font_family(font).disabled(remote)),
                        )
                        .child(div().text_xs().text_color(colors.description).child(t!("settings-seconds"))),
                )]),
            ))
            .into_any_element()
    }
}

/// `named`: the host, when the window has several (D258).
fn confirm_restart(named: Option<String>, sessions: usize, working: usize, window: &mut Window, cx: &mut App) {
    let title = match named {
        Some(name) => t!("settings-restart-title-on", host = name.as_str()),
        None => t!("settings-restart-title"),
    };
    window.open_alert_dialog(cx, move |alert, _, _| {
        alert
            .title(SharedString::from(title.clone()))
            .description(SharedString::from(t!("settings-restart-body", sessions = sessions, agents = working)))
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("restart-cancel")
                            .label(t!("dialog-cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(Button::new("restart-confirm").label(t!("settings-restart-confirm")).danger().on_click(
                        |_, window, cx| {
                            window.close_dialog(cx);
                            with_shell(cx, |shell, cx| shell.restart_daemon(cx));
                        },
                    )),
            )
    });
}

fn confirm_stop_all(sessions: usize, working: usize, window: &mut Window, cx: &mut App) {
    window.open_alert_dialog(cx, move |alert, _, _| {
        alert
            .title(SharedString::from(t!("settings-stop-all-title", sessions = sessions)))
            .description(SharedString::from(t!("settings-stop-all-body", agents = working)))
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("stop-all-cancel")
                            .label(t!("dialog-cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(Button::new("stop-all-confirm").label(t!("settings-stop-all-confirm")).danger().on_click(
                        |_, window, cx| {
                            window.close_dialog(cx);
                            with_shell(cx, |shell, cx| shell.stop_all(cx));
                        },
                    )),
            )
    });
}

/// A shell's name, without its folder.
fn shell_name(path: &str) -> String {
    std::path::Path::new(path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or(path.into())
}
