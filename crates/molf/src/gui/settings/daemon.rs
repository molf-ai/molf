//! The daemon's pages that are its own configuration: Sessions, Agents and
//! each agent, Background (C13). Values come from the daemon and edits go
//! to it; nothing here reads `daemon.json` itself.

use gpui_kit::component::{
    Disableable as _, Sizable as _, WindowExt as _,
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
use molf_proto::{AgentHooks, AgentState, Call, CallResult, InstalledAgent, SettingEdit};
use molf_settings::{Edit, daemon::TrayKey};
use serde_json::Value;

use super::{
    Agent, Section, SettingsView, daemon_set, mono,
    widgets::{
        Colors, card, choice, danger_button, letter, note, row, section, select, stacked_row, switch, tag, text_row,
    },
    with_shell,
};
use crate::gui::scale::rems_from_px;
use crate::gui::{assets::Glyph, shell};
use crate::t;

pub struct State {
    scrollback: Entity<InputState>,
    idle: Entity<InputState>,
    /// A shell by path, for "Other…".
    other_shell: Entity<InputState>,
    other: bool,
    /// The agents as the daemon last said; `None` until it has.
    agents: Option<Vec<InstalledAgent>>,
    rescanning: bool,
    /// What starts each agent for the person (D318, D445): `agent.command`
    /// and `agent.codex_command` of the window's own `settings.json`, on the
    /// agent's page beside what the daemon found of it.
    claude_line: Entity<InputState>,
    codex_line: Entity<InputState>,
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
        let claude_line = cx.new(|cx| InputState::new(window, cx));
        let codex_line = cx.new(|cx| InputState::new(window, cx));
        subscriptions.push(commit(&claude_line, |view, _, cx| view.commit_line(Agent::Claude, cx))(cx, window));
        subscriptions.push(commit(&codex_line, |view, _, cx| view.commit_line(Agent::Codex, cx))(cx, window));
        Self { scrollback, idle, other_shell, other: false, agents: None, rescanning: false, claude_line, codex_line }
    }

    /// The field of `agent`'s command line, and its key in `settings.json`.
    fn line(&self, agent: Agent) -> (&Entity<InputState>, &'static str) {
        match agent {
            Agent::Claude => (&self.claude_line, "command"),
            Agent::Codex => (&self.codex_line, "codex_command"),
        }
    }

    pub fn ask_agents(&mut self, rescan: bool, cx: &mut Context<SettingsView>) {
        let view = cx.weak_entity();
        self.rescanning = rescan;
        shell::later(cx, move |shell, _| {
            shell.request(shell.settings_host(), Call::Agents { rescan }, move |_, result, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.daemon.rescanning = false;
                    if let CallResult::Agents { agents } = result {
                        view.daemon.agents = Some(agents);
                    }
                    cx.notify();
                });
            });
        });
    }
}

/// A whole number from a field, or `None` for anything else.
fn number(input: &Entity<InputState>, cx: &App) -> Option<u64> {
    input.read(cx).value().trim().parse().ok()
}

/// What starts `agent` for the person now, as `settings.json` says.
fn current_line(shell: &shell::Shell, agent: Agent) -> String {
    let settings = &shell.settings().agent;
    match agent {
        Agent::Claude => settings.command.trim().to_string(),
        Agent::Codex => settings.codex_command.trim().to_string(),
    }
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

    /// What the field of `agent`'s command line holds.
    #[cfg(test)]
    pub fn line_for_tests(&self, agent: Agent, cx: &App) -> String {
        self.daemon.line(agent).0.read(cx).value().to_string()
    }

    /// An agent's command line as typed, into the window's `settings.json`
    /// (D445): empty is the person's way to have that agent not offered.
    fn commit_line(&mut self, agent: Agent, cx: &mut Context<Self>) {
        let (input, key) = self.daemon.line(agent);
        let typed = input.read(cx).value().trim().to_string();
        if typed == current_line(shell::shell(cx).read(cx), agent) {
            return;
        }
        with_shell(cx, move |shell, cx| shell.edit_settings(vec![Edit::set(&["agent", key], typed)], cx));
    }

    fn commit_other_shell(&mut self, cx: &mut Context<Self>) {
        let path = self.daemon.other_shell.read(cx).value().trim().to_string();
        if !path.is_empty() {
            with_shell(cx, move |shell, cx| shell.edit_daemon(vec![daemon_set(&["terminal", "shell"], path)], cx));
        }
    }

    /// A page of the daemon's without the daemon's word yet.
    pub(super) fn waiting(&self, colors: Colors, cx: &App) -> AnyElement {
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
        let agents = daemon.settings.agents.clone();
        let every = card(
            colors,
            [
                row(
                    colors,
                    t!("settings-track"),
                    Some(t!("settings-track-about").into()),
                    switch("agents-track", t!("settings-track"), agents.track, |on, _, cx| {
                        with_shell(cx, move |shell, cx| {
                            shell.edit_daemon(vec![daemon_set(&["agents", "track"], on)], cx)
                        })
                    }),
                ),
                row(
                    colors,
                    t!("settings-names-from-prompt"),
                    Some(t!("settings-names-from-prompt-about").into()),
                    switch(
                        "names-from-prompt",
                        t!("settings-names-from-prompt"),
                        agents.names_from_prompt,
                        |on, _, cx| {
                            with_shell(cx, move |shell, cx| {
                                shell.edit_daemon(vec![daemon_set(&["agents", "names_from_prompt"], on)], cx)
                            })
                        },
                    ),
                ),
            ],
        );
        let font = mono(cx);
        let found = self.daemon.agents.clone().unwrap_or_default();
        let on_path = found.iter().filter(|agent| agent.path.is_some()).count();
        let view = cx.entity();
        let rows = Agent::ALL.into_iter().map(|agent| {
            let info = found.iter().find(|found| found.name == agent.command());
            let (state, warn) = self.agent_state(agent, info, cx);
            let view = view.clone();
            h_flex()
                .id(SharedString::from(format!("agent-row-{}", agent.command())))
                .debug_selector(move || format!("agent-row-{}", agent.command()))
                .min_h(rems_from_px(56.))
                .px_4()
                .py(rems_from_px(10.))
                .gap_3()
                .items_center()
                .cursor_pointer()
                .hover(|this| this.bg(colors.selected.opacity(0.5)))
                .on_click(move |_, _, cx| view.update(cx, |view, cx| view.go(Section::Agent(agent), cx)))
                .child(letter(colors, agent.letter(), 28.))
                .child(
                    v_flex()
                        .flex_1()
                        .gap(rems_from_px(2.))
                        .child(
                            h_flex().gap(rems_from_px(6.)).items_center().text_sm().child(agent.name()).child(
                                div()
                                    .font_family(font.clone())
                                    .text_xs()
                                    .text_color(colors.description)
                                    .child(agent.command()),
                            ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .line_height(rems_from_px(17.))
                                .text_color(if warn { colors.warning } else { colors.description })
                                .child(state),
                        ),
                )
                .child(gpui_kit::component::Icon::new(Glyph::ChevronRight).size_3p5().text_color(colors.description))
                .into_any_element()
        });
        let refresh = Button::new("agents-refresh")
            .label(t!("settings-refresh"))
            .small()
            .outline()
            .tooltip(t!("settings-refresh-about"))
            .loading(self.daemon.rescanning)
            .on_click(cx.listener(|view, _, _, cx| view.daemon.ask_agents(true, cx)));
        v_flex()
            .gap_6()
            .child(section(colors, t!("settings-every-agent"), every))
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .px_1()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .child(super::widgets::caption_text(colors, t!("settings-found", count = on_path))),
                            )
                            .child(refresh),
                    )
                    .child(card(colors, rows))
                    .child(note(colors, t!("settings-agents-note"))),
            )
            .into_any_element()
    }

    /// What an agent's row says about it, and whether it wants attention.
    fn agent_state(&self, agent: Agent, info: Option<&InstalledAgent>, cx: &App) -> (String, bool) {
        let shell = shell::shell(cx);
        let track =
            shell.read(cx).daemon_settings_of(self.about(cx)).is_some_and(|daemon| daemon.settings.agents.track);
        let now = shell
            .read(cx)
            .sessions_of(shell.read(cx).settings_host())
            .iter()
            .filter(|s| s.agent.as_ref().is_some_and(|a| a.name == agent.command()))
            .count();
        let Some(info) = info else { return (t!("settings-agent-checking"), false) };
        match &info.hooks {
            _ if !track => (t!("settings-agent-untracked"), false),
            AgentHooks::Checking => (t!("settings-agent-checking"), false),
            AgentHooks::Attached if info.path.is_none() => (t!("settings-agent-not-found"), false),
            AgentHooks::Attached => (t!("settings-agent-tracked", sessions = now), false),
            AgentHooks::TooOld { minimum } => (t!("settings-agent-too-old", minimum = minimum.as_str()), true),
            AgentHooks::Unreadable => (t!("settings-agent-unreadable"), true),
            AgentHooks::Failed { detail } => (t!("settings-agent-failed", detail = detail.as_str()), true),
        }
    }

    pub(super) fn agent_page(
        &mut self,
        agent: Agent,
        colors: Colors,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let shell = shell::shell(cx);
        let Some(daemon) = shell.read(cx).daemon_settings_of(self.about(cx)) else { return self.waiting(colors, cx) };
        let names_from_agent = daemon.settings.agents.names_from_agent;
        let font = mono(cx);
        let (input, _) = self.daemon.line(agent);
        let input = input.clone();
        show(&input, current_line(shell.read(cx), agent), window, cx);
        // The window's setting, not the host's: the same line on every
        // host, as the "+" menu types it (D445).
        let (line_about, selector) = match agent {
            Agent::Claude => (t!("settings-claude-line-about"), "agent-line-claude"),
            Agent::Codex => (t!("settings-codex-line-about"), "agent-line-codex"),
        };
        let line = stacked_row(
            colors,
            t!("settings-agent-line"),
            Some(line_about.into()),
            div().debug_selector(move || selector.into()).child(Input::new(&input).font_family(font.clone())),
        );
        let info =
            self.daemon.agents.as_ref().and_then(|found| found.iter().find(|f| f.name == agent.command()).cloned());
        let (state, warn) = self.agent_state(agent, info.as_ref(), cx);
        let path: AnyElement = match info.as_ref().and_then(|info| info.path.as_ref()) {
            Some(path) => div()
                .max_w(rems_from_px(300.))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .font_family(font.clone())
                .text_size(rems_from_px(13.))
                .child(path.display_from(shell.read(cx).home_of(self.about(cx))))
                .into_any_element(),
            None => div()
                .text_xs()
                .text_color(colors.description)
                .child(t!("settings-agent-not-on-path"))
                .into_any_element(),
        };
        let version = info.as_ref().and_then(|info| info.version.clone());
        let program = card(
            colors,
            [
                row(
                    colors,
                    t!("settings-agent-command"),
                    Some(t!("settings-agent-command-about", command = agent.command()).into()),
                    path,
                ),
                line,
                h_flex()
                    .min_h(rems_from_px(48.))
                    .px_4()
                    .py(rems_from_px(10.))
                    .gap_4()
                    .items_center()
                    .child(div().flex_1().text_sm().child(t!("settings-agent-state")))
                    .children(
                        version
                            .map(|v| div().font_family(font.clone()).text_xs().text_color(colors.description).child(v)),
                    )
                    .child(
                        div()
                            .text_size(rems_from_px(13.))
                            .text_color(if warn { colors.warning } else { colors.description })
                            .child(state),
                    )
                    .into_any_element(),
            ],
        );
        let names = match agent {
            Agent::Claude => row(
                colors,
                t!("settings-follow-title"),
                Some(t!("settings-follow-title-about").into()),
                switch("names-from-agent", t!("settings-follow-title"), names_from_agent, |on, _, cx| {
                    with_shell(cx, move |shell, cx| {
                        shell.edit_daemon(vec![daemon_set(&["agents", "names_from_agent"], on)], cx)
                    })
                }),
            ),
            Agent::Codex => text_row(colors, t!("settings-codex-names"), Some(t!("settings-codex-names-about").into())),
        };
        v_flex()
            .gap_6()
            .child(section(colors, t!("settings-program"), program))
            .child(section(colors, t!("settings-names"), card(colors, [names])))
            .child(note(colors, t!("settings-agent-note")))
            .into_any_element()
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
        let overridden = daemon.overridden.clone();
        show(&self.daemon.idle, idle.to_string(), window, cx);
        let font = mono(cx);
        let about = if remote { t!("settings-idle-net") } else { t!("settings-idle-about") };
        // The tray is this machine's: another host's daemon has no
        // desktop to put an icon on (spec/remote.md RM13).
        let here = shell.read(cx).settings_host() == crate::gui::table::LOCAL;
        // "Hide from menu bar" in the tray's menu turns the first off, and
        // this is where it comes back (D413). The counts are drawn on the
        // macOS bar alone.
        let tray_edit = move |key: TrayKey, on: bool| {
            let (path, value) = tray.edit(&overridden, key, on);
            SettingEdit { path, value: Some(value) }
        };
        let (tray_label, tray_about) = if cfg!(target_os = "macos") {
            (t!("settings-tray-menu-bar"), t!("settings-tray-menu-bar-about"))
        } else {
            (t!("settings-tray"), t!("settings-tray-about"))
        };
        let visible_edit = tray_edit.clone();
        let tray_row = here.then(|| {
            row(
                colors,
                tray_label.clone(),
                Some(tray_about.into()),
                switch("tray", tray_label, tray.visible(), move |on, _, cx| {
                    let edit = visible_edit(TrayKey::Visible, on);
                    with_shell(cx, move |shell, cx| shell.edit_daemon(vec![edit], cx))
                }),
            )
        });
        let counts_row = (here && cfg!(target_os = "macos") && tray.visible()).then(|| {
            row(
                colors,
                t!("settings-tray-counts"),
                Some(t!("settings-tray-counts-about").into()),
                switch("tray-counts", t!("settings-tray-counts"), tray.counts(), move |on, _, cx| {
                    let edit = tray_edit(TrayKey::Counts, on);
                    with_shell(cx, move |shell, cx| shell.edit_daemon(vec![edit], cx))
                }),
            )
        });
        v_flex()
            .gap_6()
            .child(card(
                colors,
                tray_row.into_iter().chain(counts_row).chain([row(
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
