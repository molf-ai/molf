//! The daemon's pages that are its own configuration: Sessions, Agents,
//! Background (C13). Values come from the daemon and edits go
//! to it; nothing here reads `daemon.json` itself.

use gpui_kit::component::{
    Disableable as _, h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::{
    AnyElement, App, Context, Entity, Focusable as _, IntoElement, ParentElement as _, Styled as _, Subscription,
    Window, div, prelude::*,
};
use molf_proto::AgentState;

use crate::gui::problems::ConfigFile;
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
    /// `sessions.keep_output_lines`.
    kept_lines: Entity<InputState>,
    idle: Entity<InputState>,
    /// A shell by path, for "Other…".
    other_shell: Entity<InputState>,
    other: bool,
}

impl State {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsView>, subscriptions: &mut Vec<Subscription>) -> Self {
        let number = |window: &mut Window, cx: &mut Context<SettingsView>| cx.new(|cx| InputState::new(window, cx));
        let scrollback = number(window, cx);
        let kept_lines = number(window, cx);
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
        subscriptions.push(commit(&kept_lines, |view, _, cx| view.commit_kept_lines(cx))(cx, window));
        subscriptions.push(commit(&idle, |view, _, cx| view.commit_idle(cx))(cx, window));
        subscriptions.push(commit(&other_shell, |view, _, cx| view.commit_other_shell(cx))(cx, window));
        Self { scrollback, kept_lines, idle, other_shell, other: false }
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

    fn commit_kept_lines(&mut self, cx: &mut Context<Self>) {
        if let Some(lines) = number(&self.daemon.kept_lines, cx) {
            with_shell(cx, move |shell, cx| {
                shell.edit_daemon(vec![daemon_set(&["sessions", "keep_output_lines"], lines)], cx)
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
        let kept = daemon.settings.sessions.clone();
        let font = mono(cx);
        show(&self.daemon.scrollback, terminal.scrollback.to_string(), window, cx);
        show(&self.daemon.kept_lines, kept.keep_output_lines.to_string(), window, cx);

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
        let mut shell_rows = vec![self.keyed(
            ConfigFile::Daemon,
            &["terminal", "shell"],
            row(
                colors,
                h_flex().gap_2().child(t!("settings-shell")).child(tag(colors, t!("settings-new-sessions"))),
                Some(t!("settings-shell-about").into()),
                shell_select,
            ),
            colors,
            cx,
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
        shell_rows.push(
            self.keyed(
                ConfigFile::Daemon,
                &["terminal", "scrollback"],
                row(
                    colors,
                    t!("settings-scrollback"),
                    Some(t!("settings-scrollback-about").into()),
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .w(rems_from_px(110.))
                                .child(Input::new(&self.daemon.scrollback).font_family(font.clone())),
                        )
                        .child(div().text_xs().text_color(colors.description).child(t!("settings-lines"))),
                ),
                colors,
                cx,
            ),
        );

        let restart_rows = self.after_restart(colors, &kept, font.clone(), cx);

        let host = shell.read(cx).settings_host();
        let sessions = shell.read(cx).sessions_of(host);
        let count = sessions.len();
        let working =
            sessions.iter().filter(|s| s.agent.as_ref().is_some_and(|a| a.state == AgentState::Working)).count();
        // The one Shut down daemon of the tray and the palette (D302,
        // D336): this machine's — another host's daemon is not this
        // window's to stop, so its page has none. What it says comes back
        // is what the question will promise (`Shell::returns`): the
        // settings above and whether the keyring keeps output now, each
        // case its own sentence.
        let about = match shell.read(cx).returns() {
            crate::gui::shell::Returns::Nothing => t!("settings-shut-down-about-gone"),
            crate::gui::shell::Returns::Tabs => t!("settings-shut-down-about-tabs"),
            crate::gui::shell::Returns::Output => t!("settings-shut-down-about"),
        };
        let stop = (host == crate::gui::table::LOCAL).then(|| {
            let stop = div().debug_selector(|| "shut-down".into()).child(
                danger_button(colors, "shut-down", t!("settings-shut-down-button")).disabled(count == 0).on_click(
                    |_, window, cx| {
                        let asks = window.window_handle();
                        with_shell(cx, move |shell, cx| shell.shut_down_daemon(Some(asks), cx));
                    },
                ),
            );
            card(colors, [row(colors, t!("settings-shut-down"), Some(about.into()), stop)])
        });

        v_flex()
            .gap_6()
            .child(card(colors, shell_rows))
            .child(note(colors, t!("settings-shell-integration-note")))
            .child(
                v_flex()
                    .gap_2()
                    .child(super::widgets::caption_text(colors, t!("settings-after-restart")))
                    .child(card(colors, restart_rows)),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(super::widgets::caption_text(
                        colors,
                        t!("settings-running-now", sessions = count, agents = working),
                    ))
                    .children(stop),
            )
            .into_any_element()
    }

    /// The group "After a restart" (D329): what comes back, each row keyed
    /// so that what the daemon says of the keyring stands under Keep recent
    /// output (D330).
    fn after_restart(
        &self,
        colors: Colors,
        kept: &molf_settings::daemon::Sessions,
        font: gpui_kit::SharedString,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let restore_on = kept.restore;
        vec![
            self.keyed(
                ConfigFile::Daemon,
                &["sessions", "restore"],
                row(
                    colors,
                    t!("settings-restore"),
                    Some(t!("settings-restore-about").into()),
                    switch("restore", t!("settings-restore"), kept.restore, |on, _, cx| {
                        with_shell(cx, move |shell, cx| {
                            shell.edit_daemon(vec![daemon_set(&["sessions", "restore"], on)], cx)
                        })
                    }),
                ),
                colors,
                cx,
            ),
            self.keyed(
                ConfigFile::Daemon,
                &["sessions", "keep_output"],
                row(
                    colors,
                    div().when(!restore_on, |this| this.text_color(colors.faint)).child(t!("settings-keep-output")),
                    Some(t!("settings-keep-output-about").into()),
                    switch("keep-output", t!("settings-keep-output"), kept.keep_output, |on, _, cx| {
                        with_shell(cx, move |shell, cx| {
                            shell.edit_daemon(vec![daemon_set(&["sessions", "keep_output"], on)], cx)
                        })
                    }),
                ),
                colors,
                cx,
            ),
            self.keyed(
                ConfigFile::Daemon,
                &["sessions", "keep_output_lines"],
                row(
                    colors,
                    div()
                        .when(!(restore_on && kept.keep_output), |this| this.text_color(colors.faint))
                        .child(t!("settings-keep-output-lines")),
                    Some(t!("settings-keep-output-lines-about").into()),
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div().w(rems_from_px(110.)).child(
                                Input::new(&self.daemon.kept_lines)
                                    .font_family(font.clone())
                                    .disabled(!(restore_on && kept.keep_output)),
                            ),
                        )
                        .child(div().text_xs().text_color(colors.description).child(t!("settings-lines"))),
                ),
                colors,
                cx,
            ),
        ]
    }

    pub(super) fn agents_page(&mut self, colors: Colors, cx: &mut Context<Self>) -> AnyElement {
        let shell = shell::shell(cx);
        let Some(daemon) = shell.read(cx).daemon_settings_of(self.about(cx)) else { return self.waiting(colors, cx) };
        let names_from_agent = daemon.settings.agents.names_from_agent;
        let names = self.keyed(
            ConfigFile::Daemon,
            &["agents", "names_from_agent"],
            row(
                colors,
                t!("settings-follow-title"),
                Some(t!("settings-follow-title-about").into()),
                switch("names-from-agent", t!("settings-follow-title"), names_from_agent, |on, _, cx| {
                    with_shell(cx, move |shell, cx| {
                        shell.edit_daemon(vec![daemon_set(&["agents", "names_from_agent"], on)], cx)
                    })
                }),
            ),
            colors,
            cx,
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
            self.keyed(
                ConfigFile::Daemon,
                &["tray"],
                row(
                    colors,
                    t!("settings-tray"),
                    Some(t!("settings-tray-about").into()),
                    switch("tray", t!("settings-tray"), tray, |on, _, cx| {
                        with_shell(cx, move |shell, cx| shell.edit_daemon(vec![daemon_set(&["tray"], on)], cx))
                    }),
                ),
                colors,
                cx,
            )
        });
        v_flex()
            .gap_6()
            .child(card(
                colors,
                tray_row.into_iter().chain([self.keyed(
                    ConfigFile::Daemon,
                    &["idle_exit_seconds"],
                    row(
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
                    ),
                    colors,
                    cx,
                )]),
            ))
            .into_any_element()
    }
}

/// A shell's name, without its folder.
fn shell_name(path: &str) -> String {
    std::path::Path::new(path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or(path.into())
}
