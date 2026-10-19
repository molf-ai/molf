//! "Add account…" (D372, D375): a short name, and the host's daemon does
//! the rest — makes `~/.claude-<name>` or `~/.codex-<name>`, opens a
//! terminal in home on that account with the CLI's login typed, and lists
//! the account once it is signed in.
//!
//! A dialog of its own rather than a field inside the menu: the menu is a
//! popover, which closes as soon as anything else takes the focus, and a
//! name half typed would go with it. The name is checked here by the rule
//! the daemon checks it by (`molf_proto::new_account_name_ok`), so a
//! refusal is said while typing, not after a round trip.
//!
//! The dialog says what will happen: the line the terminal runs, once a
//! name makes it, and — for Codex on another machine — that the browser's
//! sign-in comes back to port 1455 of the computer the browser is on, so
//! the port is forwarded first or the device code is used instead. Which
//! of the two molf should do by itself is the owner's to decide (D372).

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::{
    AppContext as _, Context, Entity, Focusable as _, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Subscription, Window, div, prelude::*,
};
use molf_core::accounts::{NEW_ACCOUNT_NAME_MAX, new_account_name_ok};
use molf_layout::{Place, WindowId};
use molf_proto::{Accounts, Provider, UsageProblem};

use super::Shown;
use crate::gui::{
    scale::{rems_from_px, scaled_px},
    shell,
    table::HostId,
};
use crate::t;

pub(super) struct AddAccount {
    host: HostId,
    host_name: String,
    remote: bool,
    provider: Provider,
    window: WindowId,
    /// The provider's accounts as the menu showed them: a name already
    /// logged in is said to be taken.
    accounts: Accounts,
    name: Entity<InputState>,
    _subscription: Subscription,
}

/// Why the typed name cannot be added, if it cannot.
enum Wrong {
    /// Nothing typed yet: nothing to say.
    Empty,
    Invalid,
    /// Logged in already: the folder, as the hint writes it.
    Taken(String),
}

/// The dialog, for the page the menu was opened on.
pub(super) fn open(shown: &Shown, window: &mut Window, cx: &mut gpui_kit::App) {
    let shown = shown.clone();
    let placeholder = placeholder(&shown.accounts, shown.provider);
    let view = cx.new(|cx| {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let subscription = cx.subscribe_in(&name, window, |this: &mut AddAccount, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => this.add(window, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        });
        AddAccount {
            host: shown.host,
            host_name: shown.host_name.clone(),
            remote: shown.remote,
            provider: shown.provider,
            window: shown.window,
            accounts: shown.accounts.clone(),
            name,
            _subscription: subscription,
        }
    });
    let focus = view.read(cx).name.read(cx).focus_handle(cx);
    let title = match shown.provider {
        Provider::Claude => t!("accounts-add-claude-title"),
        Provider::Codex => t!("accounts-add-codex-title"),
    };
    window.open_dialog(cx, move |dialog, window, _| {
        let view = view.clone();
        dialog
            .title(SharedString::from(title.clone()))
            .w(scaled_px(460., window))
            // Enter is the field's own Add.
            .on_ok(|_, _, _| false)
            .content(move |content, _, _| content.child(view.clone()))
    });
    window.defer(cx, move |window, cx| window.focus(&focus, cx));
}

/// The folder a name makes: `.codex-work`.
fn folder(provider: Provider, name: &str) -> String {
    format!("{}-{name}", provider.folder())
}

/// Whether `name` is an account of `accounts` already, as the daemon
/// judges it: listed and signed in in some way. One listed without a
/// login may be signed in again.
fn taken(accounts: &Accounts, provider: Provider, name: &str) -> bool {
    let folder = folder(provider, name);
    accounts.list.iter().any(|account| {
        account.dir.as_path().file_name().is_some_and(|f| f.to_str() == Some(folder.as_str()))
            && account.usage.problem != Some(UsageProblem::NoCredentials)
    })
}

/// The field's example: the first of the catalogue's that is not an
/// account here already — an example that is taken would be refused if
/// typed.
fn placeholder(accounts: &Accounts, provider: Provider) -> String {
    let examples =
        [t!("accounts-add-placeholder"), t!("accounts-add-placeholder-second"), t!("accounts-add-placeholder-third")];
    examples.iter().find(|example| !taken(accounts, provider, example)).unwrap_or(&examples[0]).clone()
}

impl AddAccount {
    fn wrong(&self, name: &str) -> Option<Wrong> {
        if name.is_empty() {
            return Some(Wrong::Empty);
        }
        if !new_account_name_ok(name) {
            return Some(Wrong::Invalid);
        }
        taken(&self.accounts, self.provider, name).then(|| Wrong::Taken(format!("~/{}", folder(self.provider, name))))
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_string();
        if self.wrong(&name).is_some() || !shell::shell(cx).read(cx).connected_to(self.host) {
            return;
        }
        let (host, provider, place) = (self.host, self.provider, Place::Window(self.window));
        shell::later(cx, move |shell, cx| shell.add_account(host, provider, name, place, cx));
        window.close_dialog(cx);
    }

    /// The line the terminal runs, as a person would type it: a command,
    /// not words, and so not in the catalogue.
    fn command(&self, name: &str) -> String {
        let folder = folder(self.provider, name);
        match self.provider {
            Provider::Claude => format!("CLAUDE_CONFIG_DIR=~/{folder} claude"),
            Provider::Codex => format!("CODEX_HOME=~/{folder} codex login"),
        }
    }
}

impl Render for AddAccount {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger, border, raised) = (theme.muted_foreground, theme.danger, theme.border, theme.secondary);
        let mono = theme.mono_font_family.clone();
        let connected = shell::shell(cx).read(cx).connected_to(self.host);
        let name = self.name.read(cx).value().trim().to_string();
        let wrong = self.wrong(&name);
        let host = self.host_name.as_str();
        let said = match &wrong {
            Some(Wrong::Invalid) => Some(t!("accounts-add-invalid", max = (NEW_ACCOUNT_NAME_MAX as u64))),
            Some(Wrong::Taken(folder)) => Some(t!("accounts-add-taken", folder = folder.as_str())),
            Some(Wrong::Empty) | None => None,
        };
        // The line itself only once a name makes one: before that there is
        // no folder to name.
        let command = wrong.is_none().then(|| self.command(&name));
        let after = match (self.provider, self.remote) {
            (Provider::Claude, _) => t!("accounts-add-claude-after"),
            (Provider::Codex, false) => t!("accounts-add-codex-after"),
            (Provider::Codex, true) => t!("accounts-add-codex-after-remote"),
        };
        let after_selector =
            if self.remote && self.provider == Provider::Codex { "accounts-add-remote" } else { "accounts-add-after" };
        let line = |text: String| div().text_xs().text_color(muted).child(SharedString::from(text));
        v_flex()
            .gap_3()
            .child(
                v_flex()
                    .gap_2()
                    .child(div().text_sm().child(t!("accounts-add-name")))
                    .child(div().debug_selector(|| "accounts-add-name".into()).child(Input::new(&self.name)))
                    .children(said.map(|said| {
                        div()
                            .debug_selector(|| "accounts-add-wrong".into())
                            .text_xs()
                            .text_color(danger)
                            .child(SharedString::from(said))
                    })),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(line(match command {
                        Some(_) => t!("accounts-add-opens", host = host),
                        None => t!("accounts-add-opens-unnamed", host = host),
                    }))
                    .children(command.map(|command| {
                        div()
                            .debug_selector(|| "accounts-add-command".into())
                            .w_full()
                            .px(rems_from_px(6.))
                            .py(rems_from_px(3.))
                            .rounded(rems_from_px(4.))
                            .border_1()
                            .border_color(border)
                            .bg(raised)
                            .font_family(mono.clone())
                            .text_xs()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(SharedString::from(command))
                    }))
                    .child(line(after).debug_selector(move || after_selector.into())),
            )
            .when(!connected, |content| {
                content.child(
                    div()
                        .debug_selector(|| "accounts-add-offline".into())
                        .text_xs()
                        .text_color(danger)
                        .child(SharedString::from(t!("accounts-add-offline", host = host))),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("accounts-add-cancel")
                            .label(t!("dialog-cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        div().debug_selector(|| "accounts-add-confirm".into()).child(
                            Button::new("accounts-add-confirm")
                                .label(t!("accounts-add-confirm"))
                                .primary()
                                .disabled(wrong.is_some() || !connected)
                                .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                        ),
                    ),
            )
    }
}
