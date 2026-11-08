//! "Add a host" (D221): a destination, a name if the person wants one, and
//! Connect. The destination joins `hosts` only once it has answered: a typo is
//! said in the dialog with `ssh`'s own words and leaves nothing behind.
//!
//! The same dialog changes how an existing host is reached: the new
//! destination is tried the same way, and takes the old one's place only if it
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
    driver::{Failure, Refusal},
    link::LinkState,
    status::Describe as _,
};
use crate::gui::{
    scale::{rems_from_px, scaled_px},
    shell,
    table::HostId,
};
use crate::t;

/// Where the dialog stands.
#[derive(Clone, PartialEq)]
enum Phase {
    Idle,
    /// Connect was pressed; the shell has not yet said which link tries
    /// it — it says so from outside this view's update (W6).
    Asking,
    /// The destination is being tried, as this link.
    Trying(HostId),
    /// It did not answer: why — `ssh`'s words or molf's own — for which
    /// destination.
    Failed {
        destination: String,
        failure: Failure,
    },
    /// The window already has this destination.
    Known(String),
}

pub struct AddHost {
    destination: Entity<InputState>,
    name: Entity<InputState>,
    /// The destinations `~/.ssh/config` names that the window does not have yet;
    /// empty until the file is read, off the window's thread.
    known_destinations: Vec<String>,
    /// A new way to reach this host, rather than a new host.
    change: Option<HostId>,
    phase: Phase,
    _subscriptions: Vec<Subscription>,
}

/// "Add a host…" — from the settings, the palette, "+ ▾" — or, with
/// `change`, a new destination for that host.
pub fn open_add(change: Option<HostId>, window: &mut Window, cx: &mut App) {
    let shell = shell::shell(cx);
    let had = shell.read(cx).settings().hosts.clone();
    // The home `Dirs` found, as everything else of molf's: a file on a
    // slow or network home must not hold up the window.
    let config = shell.read(cx).dirs().home.as_ref().map(|home| home.join(".ssh/config"));
    let current = change.map(|c| shell.read(cx).host_key(c));
    let view = cx.new(|cx| {
        let destination = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder(t!("add-host-destination-placeholder"));
            if let Some(current) = &current {
                input.set_value(current.clone(), window, cx);
            }
            input
        });
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(t!("add-host-name-placeholder")));
        let mut subscriptions =
            vec![cx.subscribe_in(&destination, window, |this: &mut AddHost, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.connect(window, cx),
                InputEvent::Change => {
                    if matches!(this.phase, Phase::Failed { .. } | Phase::Known(_)) {
                        this.phase = Phase::Idle;
                    }
                    cx.notify();
                }
                _ => {}
            })];
        subscriptions.push(cx.subscribe_in(&name, window, |this: &mut AddHost, _, event, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.connect(window, cx);
            }
        }));
        subscriptions.push(cx.observe_in(&shell, window, |this: &mut AddHost, _, window, cx| this.follow(window, cx)));
        if let Some(config) = config {
            let read =
                cx.background_executor().spawn(async move { std::fs::read_to_string(config).unwrap_or_default() });
            cx.spawn(async move |this, cx| {
                let text = read.await;
                let _ = this.update(cx, |this: &mut AddHost, cx| {
                    this.known_destinations =
                        config_destinations(&text).into_iter().filter(|h| !had.contains(h)).collect();
                    cx.notify();
                });
            })
            .detach();
        }
        AddHost {
            destination,
            name,
            known_destinations: Vec::new(),
            change,
            phase: Phase::Idle,
            _subscriptions: subscriptions,
        }
    });
    let focus = view.read(cx).destination.read(cx).focus_handle(cx);
    let content = view.clone();
    window.open_dialog(cx, move |dialog, window, cx| {
        let view = content.clone();
        let title = match view.read(cx).change {
            Some(_) => t!("add-host-change-title"),
            None => t!("add-host-title"),
        };
        dialog
            .title(SharedString::from(title))
            .w(scaled_px(520., window))
            // Enter is the fields' own Connect; the dialog's confirm would
            // close it with the destination still being tried.
            .on_ok(|_, _, _| false)
            .on_close({
                let view = view.clone();
                move |_, _, cx| view.update(cx, |view, cx| view.leave(cx))
            })
            .content(move |content, _, _| content.child(view.clone()))
    });
    window.defer(cx, move |window, cx| window.focus(&focus, cx));
}

impl AddHost {
    fn connect(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.phase, Phase::Asking | Phase::Trying(_)) {
            return;
        }
        let destination = self.destination.read(cx).value().trim().to_string();
        if destination.is_empty() || destination.contains(char::is_whitespace) {
            return;
        }
        let shell = shell::shell(cx);
        // The same destination again, for a change: nothing to try.
        if self.change.is_some_and(|c| shell.read(cx).host_key(c) == destination) {
            return;
        }
        self.phase = Phase::Asking;
        cx.notify();
        let view = cx.weak_entity();
        shell::later(cx, move |shell, cx| {
            let tried = shell.try_host(destination.clone(), cx);
            // Cancelled meanwhile, or the dialog gone: the link tried is
            // nobody's, and goes.
            let taken = view
                .update(cx, |view, cx| {
                    if view.phase != Phase::Asking {
                        return false;
                    }
                    view.phase = match tried {
                        Some(host) => Phase::Trying(host),
                        None => Phase::Known(destination),
                    };
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if let (false, Some(host)) = (taken, tried) {
                shell.drop_trial(host, cx);
            }
        });
    }

    /// Cancel, Escape, the close button: a link being tried goes.
    fn give_up(&mut self, cx: &mut Context<Self>) {
        match self.phase {
            Phase::Trying(host) => shell::later(cx, move |shell, cx| shell.drop_trial(host, cx)),
            // The answer finds the dialog not asking any more, and drops
            // the link itself.
            Phase::Asking => {}
            _ => return,
        }
        self.phase = Phase::Idle;
    }

    /// The dialog closed other than by its Cancel. The copy of the server
    /// goes on: `ssh` let molf in, so the destination has answered (D221),
    /// and minutes of copying should not hold a dialog open (D345). The
    /// host's Activity entry has it from here, with Stop.
    fn leave(&mut self, cx: &mut Context<Self>) {
        match self.phase {
            Phase::Trying(host) if self.installing_now(cx) => self.adopt(host, cx),
            _ => self.give_up(cx),
        }
    }

    /// The host tried is one of the window's.
    fn adopt(&mut self, host: HostId, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_string();
        let name = (self.change.is_none() && !name.is_empty()).then_some(name);
        let change = self.change;
        self.phase = Phase::Idle;
        shell::later(cx, move |shell, cx| shell.adopt_trial(host, name, change, cx));
    }

    fn installing_now(&self, cx: &App) -> bool {
        let Phase::Trying(host) = self.phase else { return false };
        matches!(shell::shell(cx).read(cx).trial_state(host), Some(LinkState::Installing { .. }))
    }

    /// The link being tried moved: in, out, or on to the next step.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Phase::Trying(host) = self.phase else { return };
        let shell = shell::shell(cx);
        let Some(outcome) = shell.read(cx).trial_outcome(host) else { return };
        let destination = shell.read(cx).host_key(host);
        if outcome.is_ok() {
            self.adopt(host, cx);
            window.close_dialog(cx);
        } else if let Err(failure) = outcome {
            self.phase = Phase::Failed { destination, failure };
            shell::later(cx, move |shell, cx| shell.drop_trial(host, cx));
        }
        cx.notify();
    }

    /// What is happening now, in a line.
    fn step(&self, cx: &App) -> Option<String> {
        let Phase::Trying(host) = self.phase else { return None };
        let shell = shell::shell(cx).read(cx);
        let destination = shell.host_key(host);
        Some(match shell.trial_state(host)? {
            LinkState::Installing { sent, size, .. } => {
                t!("add-host-installing", percent = ((sent * 100 / (*size).max(1)).min(100) as u32))
            }
            LinkState::Refused(Refusal::ServerMissing { .. }) => t!("add-host-installing", percent = 0),
            _ => t!("add-host-signing-in", destination = destination.as_str()),
        })
    }

    /// How far the copy of the server has come, while it goes.
    fn installing(&self, cx: &App) -> Option<f32> {
        let Phase::Trying(host) = self.phase else { return None };
        match shell::shell(cx).read(cx).trial_state(host)? {
            LinkState::Installing { sent, size, .. } if *size > 0 => Some(*sent as f32 / *size as f32),
            _ => None,
        }
    }

    fn suggestions(&self, cx: &App) -> Vec<String> {
        if self.phase != Phase::Idle {
            return Vec::new();
        }
        let typed = self.destination.read(cx).value().trim().to_lowercase();
        if typed.is_empty() {
            return Vec::new();
        }
        self.known_destinations
            .iter()
            .filter(|destination| destination.to_lowercase().contains(&typed) && destination.to_lowercase() != typed)
            .take(5)
            .cloned()
            .collect()
    }
}

impl Render for AddHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger, border, secondary) = (theme.muted_foreground, theme.danger, theme.border, theme.secondary);
        let mono = theme.mono_font_family.clone();
        let label = |text: String| div().text_sm().child(text);
        let hint = |text: String| div().text_xs().text_color(muted).child(text);
        let trying = matches!(self.phase, Phase::Asking | Phase::Trying(_));

        let suggestions = self.suggestions(cx);
        let host_input = self.destination.clone();
        let suggest = (!suggestions.is_empty()).then(|| {
            v_flex()
                .gap_1()
                .p_1()
                .rounded(rems_from_px(6.))
                .border_1()
                .border_color(border)
                .child(div().px_2().pt_1().text_xs().text_color(muted).child(t!("add-host-from-config")))
                .children(suggestions.into_iter().enumerate().map(|(index, destination)| {
                    let input = host_input.clone();
                    let shown = SharedString::from(destination.clone());
                    div()
                        .id(("suggestion", index))
                        .debug_selector(move || format!("add-host-suggestion-{index}"))
                        .px_2()
                        .py_1()
                        .rounded(rems_from_px(4.))
                        .cursor_pointer()
                        .hover(|this| this.bg(secondary))
                        .text_sm()
                        .font_family(mono.clone())
                        .on_click(move |_, window, cx| {
                            let destination = destination.clone();
                            input.update(cx, |input, cx| input.set_value(destination, window, cx));
                        })
                        .child(shown)
                }))
        });

        let outcome = match &self.phase {
            Phase::Failed { destination, failure } => Some(
                v_flex()
                    .debug_selector(|| "add-host-failed".into())
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .text_color(danger)
                            .child(t!("add-host-failed", destination = destination.as_str())),
                    )
                    // `ssh`'s words as a terminal shows them; molf's own
                    // reason as a sentence.
                    .child(match failure.said() {
                        Some(said) => div()
                            .debug_selector(|| "add-host-said".into())
                            .p_2()
                            .rounded(rems_from_px(6.))
                            .bg(secondary)
                            .font_family(mono.clone())
                            .text_xs()
                            .child(SharedString::from(said.to_string())),
                        None => div().text_sm().child(SharedString::from(failure.describe())),
                    })
                    .child(hint(t!("add-host-nothing-added")))
                    .into_any_element(),
            ),
            Phase::Known(destination) => Some(
                div()
                    .text_sm()
                    .text_color(danger)
                    .child(t!("add-host-known", destination = destination.as_str()))
                    .into_any_element(),
            ),
            Phase::Trying(_) => self.step(cx).map(|step| {
                // The copy of the server as the bar every task has (D342).
                let share = self.installing(cx);
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .debug_selector(|| "add-host-step".into())
                            .gap_2()
                            .items_center()
                            .text_sm()
                            .child(div().size(rems_from_px(6.)).rounded_full().bg(cx.theme().primary))
                            .child(step),
                    )
                    .children(share.map(|share| crate::gui::activity::row::bar(share, cx)))
                    .when(self.installing_now(cx), |this| this.child(hint(t!("add-host-installing-goes-on"))))
                    .into_any_element()
            }),
            Phase::Asking => None,
            Phase::Idle => Some(hint(t!("add-host-about")).into_any_element()),
        };

        let cta = match self.phase {
            Phase::Failed { .. } => t!("host-retry"),
            _ if self.change.is_some() => t!("add-host-change"),
            _ => t!("add-host-connect"),
        };
        let _ = window;
        v_flex()
            .gap_4()
            .child(
                v_flex()
                    .gap_2()
                    .child(label(t!("add-host-destination")))
                    .child(
                        div()
                            .debug_selector(|| "add-host-destination".into())
                            .child(Input::new(&self.destination).font_family(mono.clone()).disabled(trying)),
                    )
                    .child(hint(t!("add-host-destination-about")))
                    .children(suggest),
            )
            .when(self.change.is_none(), |this| {
                this.child(
                    v_flex().gap_2().child(label(t!("add-host-name"))).child(Input::new(&self.name).disabled(trying)),
                )
            })
            .children(outcome)
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(Button::new("add-host-cancel").label(t!("dialog-cancel")).on_click(cx.listener(
                        |this, _, window, cx| {
                            this.give_up(cx);
                            window.close_dialog(cx);
                        },
                    )))
                    .child(
                        div().debug_selector(|| "add-host-connect".into()).child(
                            Button::new("add-host-connect")
                                .label(cta)
                                .primary()
                                .disabled(trying)
                                .on_click(cx.listener(|this, _, window, cx| this.connect(window, cx))),
                        ),
                    ),
            )
    }
}

/// The destinations `~/.ssh/config` names, one by one, wildcards and negations
/// left out: what a person reaches with `ssh NAME`. `Include` is not
/// followed — the common case is one file.
fn config_destinations(config: &str) -> Vec<String> {
    let mut destinations = Vec::new();
    for line in config.lines() {
        let line = line.trim();
        let Some((keyword, rest)) = line.split_once(|c: char| c.is_whitespace() || c == '=') else { continue };
        if !keyword.eq_ignore_ascii_case("host") {
            continue;
        }
        for destination in rest.split_whitespace() {
            if !destination.contains(['*', '?', '!']) && !destinations.iter().any(|h| h == destination) {
                destinations.push(destination.to_string());
            }
        }
    }
    destinations
}

#[cfg(test)]
mod tests {
    use super::config_destinations;

    #[test]
    fn the_hosts_of_an_ssh_config_without_patterns() {
        let config = "# mine\nHost devbox gpu-01\n  HostName 10.0.0.2\nHost *.internal !bad\nHost=jump\nhost devbox\nMatch all\n";
        assert_eq!(config_destinations(config), ["devbox", "gpu-01", "jump"]);
    }
}
