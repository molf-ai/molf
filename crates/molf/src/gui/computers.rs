//! "Add a computer" (D221): a host, a name if the person wants one, and
//! Connect. The host joins `computers` only once it has answered: a typo is
//! said in the dialog with `ssh`'s own words and leaves nothing behind.
//!
//! The same dialog changes how an existing computer is reached: the new
//! host is tried the same way, and takes the old one's place only if it
//! answers.

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::{
    App, AppContext as _, Context, Entity, Focusable as _, IntoElement, ParentElement as _, SharedString, Styled as _,
    Subscription, Window, div, prelude::*,
};

use super::{
    link::{Failure, Refusal},
    picker,
    scale::{rems_from_px, scaled_px},
    shell::{self, LinkState},
    table::Computer,
};
use crate::t;

/// Where the dialog stands.
#[derive(Clone, PartialEq)]
enum Phase {
    Idle,
    /// The host is being tried, as this line.
    Trying(Computer),
    /// It did not answer: why — `ssh`'s words or molf's own — for which
    /// host.
    Failed {
        host: String,
        failure: Failure,
    },
    /// The window already has this host.
    Known(String),
}

pub struct AddComputer {
    host: Entity<InputState>,
    name: Entity<InputState>,
    /// The hosts `~/.ssh/config` names that the window does not have yet.
    known_hosts: Vec<String>,
    /// A new way to reach this computer, rather than a new computer.
    change: Option<Computer>,
    phase: Phase,
    _subscriptions: Vec<Subscription>,
}

/// "Add a computer…" — from the settings, the palette, "+ ▾" — or, with
/// `change`, a new host for that computer.
pub fn open_add(change: Option<Computer>, window: &mut Window, cx: &mut App) {
    let shell = shell::shell(cx);
    let had = shell.read(cx).settings().computers.clone();
    let config = std::env::var_os("HOME")
        .and_then(|home| std::fs::read_to_string(std::path::Path::new(&home).join(".ssh/config")).ok())
        .unwrap_or_default();
    let known_hosts: Vec<String> = picker::ssh_hosts(&config).into_iter().filter(|h| !had.contains(h)).collect();
    let current = change.map(|c| shell.read(cx).computer_key(c));
    let view = cx.new(|cx| {
        let host = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("user@address");
            if let Some(current) = &current {
                input.set_value(current.clone(), window, cx);
            }
            input
        });
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(t!("add-computer-name-placeholder")));
        let mut subscriptions =
            vec![cx.subscribe_in(&host, window, |this: &mut AddComputer, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.connect(window, cx),
                InputEvent::Change => {
                    if matches!(this.phase, Phase::Failed { .. } | Phase::Known(_)) {
                        this.phase = Phase::Idle;
                    }
                    cx.notify();
                }
                _ => {}
            })];
        subscriptions.push(cx.subscribe_in(&name, window, |this: &mut AddComputer, _, event, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.connect(window, cx);
            }
        }));
        subscriptions
            .push(cx.observe_in(&shell, window, |this: &mut AddComputer, _, window, cx| this.follow(window, cx)));
        AddComputer { host, name, known_hosts, change, phase: Phase::Idle, _subscriptions: subscriptions }
    });
    let focus = view.read(cx).host.read(cx).focus_handle(cx);
    let content = view.clone();
    window.open_dialog(cx, move |dialog, window, cx| {
        let view = content.clone();
        let title = match view.read(cx).change {
            Some(_) => t!("add-computer-change-title"),
            None => t!("add-computer-title"),
        };
        dialog
            .title(SharedString::from(title))
            .w(scaled_px(520., window))
            // Enter is the fields' own Connect; the dialog's confirm would
            // close it with the host still being tried.
            .on_ok(|_, _, _| false)
            .on_close({
                let view = view.clone();
                move |_, _, cx| view.update(cx, |view, cx| view.give_up(cx))
            })
            .content(move |content, _, _| content.child(view.clone()))
    });
    window.defer(cx, move |window, cx| window.focus(&focus, cx));
}

impl AddComputer {
    fn connect(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.phase, Phase::Trying(_)) {
            return;
        }
        let host = self.host.read(cx).value().trim().to_string();
        if host.is_empty() || host.contains(char::is_whitespace) {
            return;
        }
        let shell = shell::shell(cx);
        // The same host again, for a change: nothing to try.
        if self.change.is_some_and(|c| shell.read(cx).computer_key(c) == host) {
            return;
        }
        let tried = shell.update(cx, |shell, cx| shell.try_computer(host.clone(), cx));
        self.phase = match tried {
            Some(computer) => Phase::Trying(computer),
            None => Phase::Known(host),
        };
        cx.notify();
    }

    /// Cancel, Escape, the close button: a line being tried goes.
    fn give_up(&mut self, cx: &mut Context<Self>) {
        if let Phase::Trying(computer) = self.phase {
            self.phase = Phase::Idle;
            shell::later(cx, move |shell, cx| shell.drop_trial(computer, cx));
        }
    }

    /// The line being tried moved: in, out, or on to the next step.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Phase::Trying(computer) = self.phase else { return };
        let shell = shell::shell(cx);
        let Some(state) = shell.read(cx).trial_state(computer).cloned() else { return };
        let host = shell.read(cx).computer_key(computer);
        // In once the daemon there has answered — or once ssh has let molf
        // in and only molf itself is missing or of another build, which the
        // session list's foot then says how to settle.
        let reached = matches!(state, LinkState::Connected | LinkState::Refused(_));
        let failed = match &state {
            LinkState::Failed(failure) | LinkState::SignInFailed(failure) => Some(failure.clone()),
            _ => None,
        };
        if reached {
            let name = self.name.read(cx).value().trim().to_string();
            let name = (self.change.is_none() && !name.is_empty()).then_some(name);
            let change = self.change;
            self.phase = Phase::Idle;
            shell.update(cx, |shell, cx| shell.adopt_trial(computer, name, change, cx));
            window.close_dialog(cx);
        } else if let Some(failure) = failed {
            self.phase = Phase::Failed { host, failure };
            shell.update(cx, |shell, cx| shell.drop_trial(computer, cx));
        }
        cx.notify();
    }

    /// What is happening now, in a line.
    fn step(&self, cx: &App) -> Option<String> {
        let Phase::Trying(computer) = self.phase else { return None };
        let shell = shell::shell(cx).read(cx);
        let host = shell.computer_key(computer);
        Some(match shell.trial_state(computer)? {
            LinkState::Installing { done, .. } => t!("add-computer-installing", percent = u32::from(*done)),
            LinkState::Refused(Refusal::ServerMissing { .. }) => t!("add-computer-installing", percent = 0),
            _ => t!("add-computer-signing-in", host = host.as_str()),
        })
    }

    fn suggestions(&self, cx: &App) -> Vec<String> {
        if self.phase != Phase::Idle {
            return Vec::new();
        }
        let typed = self.host.read(cx).value().trim().to_lowercase();
        if typed.is_empty() {
            return Vec::new();
        }
        self.known_hosts
            .iter()
            .filter(|host| host.to_lowercase().contains(&typed) && host.to_lowercase() != typed)
            .take(5)
            .cloned()
            .collect()
    }
}

impl Render for AddComputer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger, border, secondary) = (theme.muted_foreground, theme.danger, theme.border, theme.secondary);
        let mono = theme.mono_font_family.clone();
        let label = |text: String| div().text_sm().child(text);
        let hint = |text: String| div().text_xs().text_color(muted).child(text);
        let trying = matches!(self.phase, Phase::Trying(_));

        let suggestions = self.suggestions(cx);
        let host_input = self.host.clone();
        let suggest = (!suggestions.is_empty()).then(|| {
            v_flex()
                .gap_1()
                .p_1()
                .rounded(rems_from_px(6.))
                .border_1()
                .border_color(border)
                .child(div().px_2().pt_1().text_xs().text_color(muted).child(t!("add-computer-from-config")))
                .children(suggestions.into_iter().enumerate().map(|(index, host)| {
                    let input = host_input.clone();
                    let shown = SharedString::from(host.clone());
                    div()
                        .id(("suggestion", index))
                        .debug_selector(move || format!("add-computer-suggestion-{index}"))
                        .px_2()
                        .py_1()
                        .rounded(rems_from_px(4.))
                        .cursor_pointer()
                        .hover(|this| this.bg(secondary))
                        .text_sm()
                        .font_family(mono.clone())
                        .on_click(move |_, window, cx| {
                            let host = host.clone();
                            input.update(cx, |input, cx| input.set_value(host, window, cx));
                        })
                        .child(shown)
                }))
        });

        let outcome = match &self.phase {
            Phase::Failed { host, failure } => Some(
                v_flex()
                    .debug_selector(|| "add-computer-failed".into())
                    .gap_2()
                    .child(div().text_sm().text_color(danger).child(t!("add-computer-failed", host = host.as_str())))
                    // `ssh`'s words as a terminal shows them; molf's own
                    // reason as a sentence.
                    .child(match failure.said() {
                        Some(said) => div()
                            .debug_selector(|| "add-computer-said".into())
                            .p_2()
                            .rounded(rems_from_px(6.))
                            .bg(secondary)
                            .font_family(mono.clone())
                            .text_xs()
                            .child(SharedString::from(said.to_string())),
                        None => div().text_sm().child(SharedString::from(failure.describe())),
                    })
                    .child(hint(t!("add-computer-nothing-added")))
                    .into_any_element(),
            ),
            Phase::Known(host) => Some(
                div()
                    .text_sm()
                    .text_color(danger)
                    .child(t!("add-computer-known", host = host.as_str()))
                    .into_any_element(),
            ),
            Phase::Trying(_) => self.step(cx).map(|step| {
                h_flex()
                    .debug_selector(|| "add-computer-step".into())
                    .gap_2()
                    .items_center()
                    .text_sm()
                    .child(div().size(rems_from_px(6.)).rounded_full().bg(cx.theme().primary))
                    .child(step)
                    .into_any_element()
            }),
            Phase::Idle => Some(hint(t!("add-computer-about")).into_any_element()),
        };

        let cta = match self.phase {
            Phase::Failed { .. } => t!("computer-retry"),
            _ if self.change.is_some() => t!("add-computer-change"),
            _ => t!("add-computer-connect"),
        };
        let _ = window;
        v_flex()
            .gap_4()
            .child(
                v_flex()
                    .gap_2()
                    .child(label(t!("add-computer-host")))
                    .child(
                        div()
                            .debug_selector(|| "add-computer-host".into())
                            .child(Input::new(&self.host).font_family(mono.clone()).disabled(trying)),
                    )
                    .child(hint(t!("add-computer-host-about")))
                    .children(suggest),
            )
            .when(self.change.is_none(), |this| {
                this.child(
                    v_flex()
                        .gap_2()
                        .child(label(t!("add-computer-name")))
                        .child(Input::new(&self.name).disabled(trying)),
                )
            })
            .children(outcome)
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(Button::new("add-computer-cancel").label(t!("dialog-cancel")).on_click(cx.listener(
                        |this, _, window, cx| {
                            this.give_up(cx);
                            window.close_dialog(cx);
                        },
                    )))
                    .child(
                        div().debug_selector(|| "add-computer-connect".into()).child(
                            Button::new("add-computer-connect")
                                .label(cta)
                                .primary()
                                .disabled(trying)
                                .on_click(cx.listener(|this, _, window, cx| this.connect(window, cx))),
                        ),
                    ),
            )
    }
}
