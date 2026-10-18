//! "Add account…" (D372): a short name, and the host's daemon does the rest
//! — makes `~/.claude-<name>` or `~/.codex-<name>`, opens a terminal in home
//! with the CLI's login typed, and lists the account once it is signed in.
//!
//! A dialog of its own rather than a field inside the menu: the menu is a
//! popover, which closes as soon as anything else takes the focus, and a
//! name half typed would go with it. The name is checked here by the rule
//! the daemon checks it by (`molf_proto::new_account_name_ok`), so a
//! refusal is said while typing, not after a round trip.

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
use molf_core::accounts::new_account_name_ok;
use molf_layout::{Place, WindowId};
use molf_proto::{Accounts, Provider, UsageProblem};

use super::Shown;
use crate::gui::{scale::scaled_px, shell, table::HostId};
use crate::t;

pub(super) struct AddAccount {
    host: HostId,
    host_name: String,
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
    Taken(String),
}

/// The dialog, for the page the menu was opened on.
pub(super) fn open(shown: &Shown, window: &mut Window, cx: &mut gpui_kit::App) {
    let shown = shown.clone();
    let view = cx.new(|cx| {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(t!("accounts-add-placeholder")));
        let subscription = cx.subscribe_in(&name, window, |this: &mut AddAccount, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => this.add(window, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        });
        AddAccount {
            host: shown.host,
            host_name: shown.host_name.clone(),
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

impl AddAccount {
    /// The folder the name makes: `.codex-work`.
    fn folder(&self, name: &str) -> String {
        format!("{}-{name}", self.provider.folder())
    }

    fn wrong(&self, name: &str) -> Option<Wrong> {
        if name.is_empty() {
            return Some(Wrong::Empty);
        }
        if !new_account_name_ok(name) {
            return Some(Wrong::Invalid);
        }
        // As the daemon judges it: listed and signed in in some way. One
        // listed without a login may be signed in again.
        let folder = self.folder(name);
        let taken = self.accounts.list.iter().any(|account| {
            account.dir.as_path().file_name().is_some_and(|f| f.to_str() == Some(folder.as_str()))
                && account.usage.problem != Some(UsageProblem::NoCredentials)
        });
        taken.then_some(Wrong::Taken(folder))
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_string();
        if self.wrong(&name).is_some() {
            return;
        }
        let (host, provider, place) = (self.host, self.provider, Place::Window(self.window));
        shell::later(cx, move |shell, cx| shell.add_account(host, provider, name, place, cx));
        window.close_dialog(cx);
    }
}

impl Render for AddAccount {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let name = self.name.read(cx).value().trim().to_string();
        let wrong = self.wrong(&name);
        // What will happen, with the folder as it will be called — as the
        // placeholder's name would make it, until one is typed.
        let placeholder = t!("accounts-add-placeholder");
        let folder = format!("~/{}", self.folder(if name.is_empty() { &placeholder } else { &name }));
        let host = self.host_name.as_str();
        let about = match self.provider {
            Provider::Claude => t!("accounts-add-claude-hint", host = host, folder = folder.as_str()),
            Provider::Codex => t!("accounts-add-codex-hint", host = host, folder = folder.as_str()),
        };
        let said = match &wrong {
            Some(Wrong::Invalid) => Some(t!("accounts-add-invalid")),
            Some(Wrong::Taken(folder)) => Some(t!("accounts-add-taken", folder = folder.as_str())),
            Some(Wrong::Empty) | None => None,
        };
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
            .child(div().text_xs().text_color(muted).child(SharedString::from(about)))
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
                                .disabled(wrong.is_some())
                                .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                        ),
                    ),
            )
    }
}
