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
    line::LinkState,
    link::{Failure, Refusal},
    status::Describe as _,
};
use crate::gui::{
    scale::{rems_from_px, scaled_px},
    shell,
    table::Computer,
};
use crate::t;

/// Where the dialog stands.
#[derive(Clone, PartialEq)]
enum Phase {
    Idle,
    /// Connect was pressed; the shell has not yet said which line tries
    /// it — it says so from outside this view's update (W6).
    Asking,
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
    /// The hosts `~/.ssh/config` names that the window does not have yet;
    /// empty until the file is read, off the window's thread.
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
    // The home `Dirs` found, as everything else of molf's: a file on a
    // slow or network home must not hold up the window.
    let config = shell.read(cx).dirs().home.as_ref().map(|home| home.join(".ssh/config"));
    let current = change.map(|c| shell.read(cx).computer_key(c));
    let view = cx.new(|cx| {
        let host = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder(t!("add-computer-host-placeholder"));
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
        if let Some(config) = config {
            let read =
                cx.background_executor().spawn(async move { std::fs::read_to_string(config).unwrap_or_default() });
            cx.spawn(async move |this, cx| {
                let text = read.await;
                let _ = this.update(cx, |this: &mut AddComputer, cx| {
                    this.known_hosts = ssh_hosts(&text).into_iter().filter(|h| !had.contains(h)).collect();
                    cx.notify();
                });
            })
            .detach();
        }
        AddComputer { host, name, known_hosts: Vec::new(), change, phase: Phase::Idle, _subscriptions: subscriptions }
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
        if matches!(self.phase, Phase::Asking | Phase::Trying(_)) {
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
        self.phase = Phase::Asking;
        cx.notify();
        let view = cx.weak_entity();
        shell::later(cx, move |shell, cx| {
            let tried = shell.try_computer(host.clone(), cx);
            // Cancelled meanwhile, or the dialog gone: the line tried is
            // nobody's, and goes.
            let taken = view
                .update(cx, |view, cx| {
                    if view.phase != Phase::Asking {
                        return false;
                    }
                    view.phase = match tried {
                        Some(computer) => Phase::Trying(computer),
                        None => Phase::Known(host),
                    };
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if let (false, Some(computer)) = (taken, tried) {
                shell.drop_trial(computer, cx);
            }
        });
    }

    /// Cancel, Escape, the close button: a line being tried goes.
    fn give_up(&mut self, cx: &mut Context<Self>) {
        match self.phase {
            Phase::Trying(computer) => shell::later(cx, move |shell, cx| shell.drop_trial(computer, cx)),
            // The answer finds the dialog not asking any more, and drops
            // the line itself.
            Phase::Asking => {}
            _ => return,
        }
        self.phase = Phase::Idle;
    }

    /// The line being tried moved: in, out, or on to the next step.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Phase::Trying(computer) = self.phase else { return };
        let shell = shell::shell(cx);
        let Some(outcome) = shell.read(cx).trial_outcome(computer) else { return };
        let host = shell.read(cx).computer_key(computer);
        if outcome.is_ok() {
            let name = self.name.read(cx).value().trim().to_string();
            let name = (self.change.is_none() && !name.is_empty()).then_some(name);
            let change = self.change;
            self.phase = Phase::Idle;
            shell::later(cx, move |shell, cx| shell.adopt_trial(computer, name, change, cx));
            window.close_dialog(cx);
        } else if let Err(failure) = outcome {
            self.phase = Phase::Failed { host, failure };
            shell::later(cx, move |shell, cx| shell.drop_trial(computer, cx));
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
        let trying = matches!(self.phase, Phase::Asking | Phase::Trying(_));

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
            Phase::Asking => None,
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

/// The hosts `~/.ssh/config` names, one by one, wildcards and negations
/// left out: what a person reaches with `ssh NAME`. `Include` is not
/// followed — the common case is one file.
fn ssh_hosts(config: &str) -> Vec<String> {
    let mut hosts = Vec::new();
    for line in config.lines() {
        let line = line.trim();
        let Some((keyword, rest)) = line.split_once(|c: char| c.is_whitespace() || c == '=') else { continue };
        if !keyword.eq_ignore_ascii_case("host") {
            continue;
        }
        for host in rest.split_whitespace() {
            if !host.contains(['*', '?', '!']) && !hosts.iter().any(|h| h == host) {
                hosts.push(host.to_string());
            }
        }
    }
    hosts
}

#[cfg(test)]
mod tests {
    use super::ssh_hosts;

    #[test]
    fn the_hosts_of_an_ssh_config_without_patterns() {
        let config = "# mine\nHost devbox gpu-01\n  HostName 10.0.0.2\nHost *.internal !bad\nHost=jump\nhost devbox\nMatch all\n";
        assert_eq!(ssh_hosts(config), ["devbox", "gpu-01", "jump"]);
    }
}
