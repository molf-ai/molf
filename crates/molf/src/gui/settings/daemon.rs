//! The daemon's pages that are its own configuration: Sessions, Agents and
//! each agent, Background (C13). Values come from the daemon and edits go
//! to it; nothing here reads `daemon.json` itself.

use gpui::{
    AnyElement, App, Context, Entity, Focusable as _, IntoElement, ParentElement as _, SharedString, Styled as _,
    Subscription, Window, div, prelude::*,
};
use gpui_component::{
    Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::DialogFooter,
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use molf_proto::{AgentHooks, AgentState, Call, CallResult, InstalledAgent};
use serde_json::Value;

use super::{
    Agent, Section, SettingsView, daemon_set, mono,
    widgets::{Colors, card, choice, danger_button, letter, note, row, section, select, switch, tag, text_row},
    with_shell,
};
use crate::gui::scale::rems_from_px;
use crate::{assets::Glyph, gui::shell, t};

pub struct State {
    scrollback: Entity<InputState>,
    idle: Entity<InputState>,
    /// A shell by path, for "Other…".
    other_shell: Entity<InputState>,
    other: bool,
    /// The agents as the daemon last said; `None` until it has.
    agents: Option<Vec<InstalledAgent>>,
    rescanning: bool,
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
        Self { scrollback, idle, other_shell, other: false, agents: None, rescanning: false }
    }

    pub fn ask_agents(&mut self, rescan: bool, cx: &mut Context<SettingsView>) {
        let view = cx.weak_entity();
        self.rescanning = rescan;
        shell::later(cx, move |shell, _| {
            shell.request(Call::Agents { rescan }, move |_, result, cx| {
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
        let text = if shell::shell(cx).read(cx).connected() {
            t!("settings-daemon-asking")
        } else {
            t!("settings-daemon-away")
        };
        div().text_sm().text_color(colors.description).child(text).into_any_element()
    }

    pub(super) fn sessions_page(&mut self, colors: Colors, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let shell = shell::shell(cx);
        let Some(daemon) = shell.read(cx).daemon_settings() else { return self.waiting(colors, cx) };
        let terminal = daemon.settings.terminal.clone();
        let font = mono(cx);
        show(&self.daemon.scrollback, terminal.scrollback.to_string(), window, cx);

        let login = login_shell();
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
        let shells = listed_shells();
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

        let sessions = shell.read(cx).sessions();
        let count = sessions.len();
        let working =
            sessions.iter().filter(|s| s.agent.as_ref().is_some_and(|a| a.state == AgentState::Working)).count();
        let restart = danger_button(colors, "restart-daemon", t!("settings-restart-button"))
            .on_click(move |_, window, cx| confirm_restart(count, working, window, cx));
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
                            row(colors, t!("settings-restart"), Some(t!("settings-restart-about").into()), restart),
                            row(colors, t!("settings-stop-all"), Some(t!("settings-stop-all-about").into()), stop),
                        ],
                    ))
                    .child(note(colors, t!("settings-both-ask"))),
            )
            .into_any_element()
    }

    pub(super) fn agents_page(&mut self, colors: Colors, cx: &mut Context<Self>) -> AnyElement {
        let shell = shell::shell(cx);
        let Some(daemon) = shell.read(cx).daemon_settings() else { return self.waiting(colors, cx) };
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
                .child(gpui_component::Icon::new(Glyph::ChevronRight).size_3p5().text_color(colors.description))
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
        let track = shell.read(cx).daemon_settings().is_some_and(|daemon| daemon.settings.agents.track);
        let now = shell
            .read(cx)
            .sessions()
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

    pub(super) fn agent_page(&mut self, agent: Agent, colors: Colors, cx: &mut Context<Self>) -> AnyElement {
        let shell = shell::shell(cx);
        let Some(daemon) = shell.read(cx).daemon_settings() else { return self.waiting(colors, cx) };
        let names_from_agent = daemon.settings.agents.names_from_agent;
        let chat_on = daemon.settings.agents.chat;
        let font = mono(cx);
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
                .child(path.display_from(shell.read(cx).dirs().home.as_deref()))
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
        // The chat view is Claude Code's alone: only its plugin reports (D161).
        let chat = (agent == Agent::Claude).then(|| {
            section(
                colors,
                t!("settings-chat-section"),
                card(
                    colors,
                    [row(
                        colors,
                        t!("settings-chat"),
                        Some(t!("settings-chat-about").into()),
                        switch("chat-view", t!("settings-chat"), chat_on, |on, _, cx| {
                            with_shell(cx, move |shell, cx| {
                                shell.edit_daemon(vec![daemon_set(&["agents", "chat"], on)], cx)
                            })
                        }),
                    )],
                ),
            )
        });
        v_flex()
            .gap_6()
            .child(section(colors, t!("settings-program"), program))
            .child(section(colors, t!("settings-names"), card(colors, [names])))
            .children(chat)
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
        let Some(daemon) = shell.read(cx).daemon_settings() else { return self.waiting(colors, cx) };
        let (tray, idle, remote) =
            (daemon.settings.tray, daemon.settings.idle_exit_seconds, daemon.settings.remote.enabled);
        show(&self.daemon.idle, idle.to_string(), window, cx);
        let font = mono(cx);
        let about = if remote { t!("settings-idle-remote") } else { t!("settings-idle-about") };
        v_flex()
            .gap_6()
            .child(card(
                colors,
                [
                    row(
                        colors,
                        t!("settings-tray"),
                        Some(t!("settings-tray-about").into()),
                        switch("tray", t!("settings-tray"), tray, |on, _, cx| {
                            with_shell(cx, move |shell, cx| shell.edit_daemon(vec![daemon_set(&["tray"], on)], cx))
                        }),
                    ),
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
                ],
            ))
            .into_any_element()
    }
}

fn confirm_restart(sessions: usize, working: usize, window: &mut Window, cx: &mut App) {
    window.open_alert_dialog(cx, move |alert, _, _| {
        alert
            .title(SharedString::from(t!("settings-restart-title")))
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

/// The person's login shell by name, as the daemon would start it.
fn login_shell() -> String {
    let path = molf_session::login_shell();
    std::path::Path::new(&path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or(path)
}

/// `/etc/shells`, the list a person's system says it has. The daemon runs
/// on this computer, so the window can read it here.
fn listed_shells() -> Vec<String> {
    let text = std::fs::read_to_string("/etc/shells").unwrap_or_default();
    distinct_shells(&text, |path| std::fs::canonicalize(path).ok())
}

/// The listed shells, one entry per program. NixOS lists every shell twice,
/// once under `/run/current-system` and once by its store path, and the
/// store paths are too long for the menu. Two entries are one program when
/// they lead to the same file under the same name: the name counts because
/// `sh` and `bash` are one binary that behaves differently by `argv[0]`.
/// The shortest path of a program wins, whatever the order of the file: it
/// fits the menu, and on NixOS it is the one that outlives a garbage
/// collection. Programs keep the order of their first line.
fn distinct_shells(text: &str, resolve: impl Fn(&str) -> Option<std::path::PathBuf>) -> Vec<String> {
    let mut programs: Vec<((std::path::PathBuf, std::ffi::OsString), &str)> = Vec::new();
    for line in text.lines().map(str::trim).filter(|line| line.starts_with('/')) {
        let Some(target) = resolve(line) else { continue };
        let Some(name) = std::path::Path::new(line).file_name() else { continue };
        let key = (target, name.to_os_string());
        match programs.iter_mut().find(|(seen, _)| *seen == key) {
            Some((_, path)) if line.len() < path.len() => *path = line,
            Some(_) => {}
            None => programs.push((key, line)),
        }
    }
    programs.into_iter().map(|(_, path)| path.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn resolve(path: &str) -> Option<PathBuf> {
        match path {
            "/gone/fish" => None,
            p if p.ends_with("zsh") => Some("/nix/store/npyxhaz89j3cj2lqnh01c36m1i3amahp-zsh-5.9.1/bin/zsh".into()),
            _ => Some("/nix/store/bp3vb652rrh4jnxpnzy33pgwhv6ihr7i-bash-interactive-5.3p9/bin/bash".into()),
        }
    }

    #[test]
    fn a_shell_listed_twice_under_two_paths_is_offered_once() {
        let text = "\
# comment
/run/current-system/sw/bin/zsh
/nix/store/npyxhaz89j3cj2lqnh01c36m1i3amahp-zsh-5.9.1/bin/zsh
/run/current-system/sw/bin/bash
/run/current-system/sw/bin/sh
/nix/store/bp3vb652rrh4jnxpnzy33pgwhv6ihr7i-bash-interactive-5.3p9/bin/bash
/nix/store/bp3vb652rrh4jnxpnzy33pgwhv6ihr7i-bash-interactive-5.3p9/bin/sh
/bin/sh
/gone/fish
";
        assert_eq!(
            distinct_shells(text, resolve),
            ["/run/current-system/sw/bin/zsh", "/run/current-system/sw/bin/bash", "/bin/sh"],
        );
    }

    #[test]
    fn the_short_path_wins_even_when_the_store_path_comes_first() {
        let text = "/nix/store/npyxhaz89j3cj2lqnh01c36m1i3amahp-zsh-5.9.1/bin/zsh\n/run/current-system/sw/bin/zsh\n";
        assert_eq!(distinct_shells(text, resolve), ["/run/current-system/sw/bin/zsh"]);
    }
}
