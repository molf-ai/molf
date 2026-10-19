//! The agents' accounts of a host, at the foot of the session list (D295,
//! D373): which Claude Code and which Codex account new runs start on, how
//! much of its limits is used, and a menu to choose another or add one.
//!
//! One provider at a time, as a page: with accounts of both on the host, a
//! line above names the two — a click on a name, or a sideways swipe over
//! the zone, turns to the other — and the page looked at last is kept with
//! the layout. With one provider only there is nothing to turn, and the
//! zone looks as it did before Codex had accounts.
//!
//! Everything here is what the host's daemon said: its accounts, their
//! usage and the sessions still moving. A choice is one call to that
//! daemon, which does the rest — writes the choice down, moves Claude
//! Code's sessions, tells every window and phone. Nothing about accounts is
//! kept in the window, so nothing can disagree with the host.
//!
//! The host is the one of the session in front in this window; with
//! nothing in front, the first host that has accounts.

mod add;
mod menu;
mod swipe;

use std::time::Instant;

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, Theme,
    button::{Button, ButtonCustomVariant, ButtonVariants as _},
    h_flex,
    popover::Popover,
    v_flex,
};
use gpui_kit::{
    AnyElement, Context, IntoElement, ParentElement as _, Render, ScrollWheelEvent, SharedString, Styled as _,
    Subscription, Window, div, prelude::*, px,
};
use molf_core::accounts::{Level, label, level, rounded, suggestion};
use molf_layout::{Place, WindowId};
use molf_proto::{Account, Accounts, Call, CallResult, Limit, Provider, SessionId, WirePath};

use super::{
    look,
    scale::rems_from_px,
    shell::{self, Shell},
    table::{HostId, key},
};
use crate::t;

impl Shell {
    /// The host whose accounts this window shows: the one of the session
    /// in front, else the first host that has any.
    pub(in crate::gui) fn accounts_host(&self, window: WindowId) -> Option<HostId> {
        let has = |host: HostId| !self.account_pages(host).is_empty();
        // An empty window names the host its next terminal opens on (flof):
        // with a remote host that is where the agents run.
        let front = self.model().selected_session(window).map(|session| session.host);
        let next = self.new_terminal_at(window, None).0;
        front
            .filter(|host| has(*host))
            .or_else(|| has(next).then_some(next))
            .or_else(|| self.hosts().into_iter().find(|host| has(*host)))
    }

    /// The providers `host` has accounts of, in their order: the pages.
    pub(in crate::gui) fn account_pages(&self, host: HostId) -> Vec<Provider> {
        Provider::ALL
            .into_iter()
            .filter(|provider| self.accounts_of(host, *provider).is_some_and(|accounts| !accounts.list.is_empty()))
            .collect()
    }

    /// A host's accounts of one provider as its daemon last said.
    pub(in crate::gui) fn accounts_of(&self, host: HostId, provider: Provider) -> Option<&Accounts> {
        let link = self.links.get(&host)?;
        match provider {
            Provider::Claude => link.accounts.as_ref(),
            Provider::Codex => link.codex_accounts.as_ref(),
        }
    }

    /// The page shown on `host`: the one looked at last while the host has
    /// it, else the one it has.
    pub(in crate::gui) fn accounts_page(&self, host: HostId) -> Option<Provider> {
        let pages = self.account_pages(host);
        pages.iter().copied().find(|page| *page == self.layout.accounts_page).or_else(|| pages.first().copied())
    }

    /// The page looked at, kept with the layout (`windows.json`).
    pub(in crate::gui) fn show_accounts_page(&mut self, page: Provider, cx: &mut Context<Self>) {
        if self.layout.accounts_page != page {
            self.layout.accounts_page = page;
            self.save(cx);
            cx.notify();
        }
    }

    /// The other page of the host `window` shows, when it has two.
    pub(in crate::gui) fn turn_accounts_page(&mut self, window: WindowId, cx: &mut Context<Self>) {
        let Some(host) = self.accounts_host(window) else { return };
        let (pages, shown) = (self.account_pages(host), self.accounts_page(host));
        if let Some(other) = pages.into_iter().find(|page| Some(*page) != shown).filter(|_| shown.is_some()) {
            self.show_accounts_page(other, cx);
        }
    }

    /// New runs of `provider` on `host` go to `dir` — and Claude Code's
    /// running sessions with them: the daemon there does it, and says so.
    pub(in crate::gui) fn set_account(
        &mut self,
        host: HostId,
        provider: Provider,
        dir: WirePath,
        cx: &mut Context<Self>,
    ) {
        self.call(host, Call::SetAccount { dir, provider }, cx);
    }

    /// The menu opened: the usage now, not at the daemon's next look.
    pub(in crate::gui) fn refresh_usage(&mut self, host: HostId, cx: &mut Context<Self>) {
        self.call(host, Call::RefreshUsage, cx);
    }

    /// "Add account…" (D372): the daemon on `host` makes the account's
    /// folder and opens a terminal with its login typed; the terminal is
    /// shown at `place`, and the account appears once it is signed in.
    pub(in crate::gui) fn add_account(
        &mut self,
        host: HostId,
        provider: Provider,
        name: String,
        place: Place,
        _: &mut Context<Self>,
    ) {
        if !self.connected_to(host) {
            return;
        }
        let call = Call::AddAccount { provider, name, cols: 80, rows: 24 };
        self.request(host, call, move |shell, result, cx| match result {
            CallResult::Spawned { session } => shell.show_spawned(host, session, place, cx),
            CallResult::Error(error) => shell.fail(host, &error, cx),
            _ => {}
        });
    }
}

/// The switcher: the page's names, a line with the active account and its
/// two bars, and the menu behind it.
pub struct AccountSwitcher {
    window: WindowId,
    open: bool,
    swipe: swipe::Swipe,
    _subscription: Subscription,
}

impl AccountSwitcher {
    pub fn new(window: WindowId, cx: &mut Context<Self>) -> Self {
        let shell = shell::shell(cx);
        Self {
            window,
            open: false,
            swipe: swipe::Swipe::default(),
            _subscription: cx.observe(&shell, |_, _, cx| cx.notify()),
        }
    }

    /// A scroll over the zone: a sideways swipe turns the page.
    fn scrolled(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        if self.swipe.feed(event.touch_phase, event.delta, Instant::now()) {
            self.open = false;
            let window = self.window;
            shell::later(cx, move |shell, cx| shell.turn_accounts_page(window, cx));
            cx.stop_propagation();
        }
    }
}

/// What the switcher shows, read out of the shell once per frame.
#[derive(Clone)]
struct Shown {
    host: HostId,
    host_name: String,
    window: WindowId,
    provider: Provider,
    /// Every provider with accounts here; two draw the page's names.
    pages: Vec<Provider>,
    accounts: Accounts,
    /// The sessions' names, for a move that failed.
    names: Vec<(SessionId, String)>,
    now: u64,
}

impl Render for AccountSwitcher {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let window = self.window;
        let shown = {
            let shell = shell::shell(cx);
            let shell = shell.read(cx);
            shell.accounts_host(window).and_then(|host| {
                let provider = shell.accounts_page(host)?;
                let accounts = shell.accounts_of(host, provider)?.clone();
                let names = accounts
                    .moves
                    .iter()
                    .filter_map(|m| Some((m.session, shell.session(key(host, m.session))?.name.clone())))
                    .collect();
                Some(Shown {
                    host,
                    host_name: shell.host_name(host),
                    window,
                    provider,
                    pages: shell.account_pages(host),
                    accounts,
                    names,
                    now: now(),
                })
            })
        };
        let Some(shown) = shown else { return div().into_any_element() };
        let Some(active) = shown.accounts.list.iter().find(|a| a.dir == shown.accounts.active).cloned() else {
            return div().into_any_element();
        };
        let theme: &Theme = cx.theme();
        let chrome = look::Chrome::of(theme);
        let (host, provider) = (shown.host, shown.provider);
        let name = label(&active);
        let accessible = match provider {
            Provider::Claude => t!("accounts-button", account = name.as_str()),
            Provider::Codex => t!("codex-accounts-button", account = name.as_str()),
        };
        // The list's own hover fill (D350, D425): the library's ghost one
        // is its accent, a shade stronger than every row above it.
        let fill = ButtonCustomVariant::new(cx).foreground(chrome.text).hover(chrome.hover()).active(chrome.hover());
        let trigger = Button::new("accounts-trigger")
            .debug_selector(|| "accounts-trigger".into())
            .accessibility_label(accessible)
            .custom(fill)
            .w_full()
            // As tall as its two lines: the library's fixed height cut the
            // bars off (flof).
            .h_auto()
            .py(rems_from_px(6.))
            .child(
                v_flex()
                    .w_full()
                    .gap(rems_from_px(5.))
                    .child(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .text_sm()
                            .text_color(chrome.text)
                            .child(Icon::new(IconName::CircleUser).xsmall().text_color(chrome.secondary))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .text_left()
                                    .child(SharedString::from(name.clone())),
                            )
                            .child(Icon::new(IconName::ChevronsUpDown).xsmall().text_color(theme.muted_foreground)),
                    )
                    .children(compact_bars(&active, theme)),
            );
        let switcher = cx.entity().downgrade();
        let menu_shown = shown.clone();
        let popover = Popover::new("accounts-popover")
            .anchor(gpui_kit::Anchor::BottomLeft)
            .trigger(trigger)
            .trigger_style(gpui_kit::StyleRefinement::default().w_full())
            .open(self.open)
            .on_open_change({
                let switcher = switcher.clone();
                move |open, _, cx| {
                    let open = *open;
                    if open {
                        shell::later(cx, move |shell, cx| shell.refresh_usage(host, cx));
                    }
                    let _ = switcher.update(cx, |this, cx| {
                        this.open = open;
                        cx.notify();
                    });
                }
            })
            .content(move |_, _, cx| menu::menu(&menu_shown, switcher.clone(), cx));
        let suggestion = suggestion(&shown.accounts).map(|(other, percent)| {
            let dir = other.dir.clone();
            Button::new("accounts-suggest")
                .debug_selector(|| "accounts-suggest".into())
                .label(t!("accounts-switch-to", account = label(other), percent = percent))
                .small()
                .warning()
                .w_full()
                .on_click(move |_, _, cx| {
                    let dir = dir.clone();
                    shell::later(cx, move |shell, cx| shell.set_account(host, provider, dir, cx));
                })
        });
        let turning = shown.pages.len() > 1;
        v_flex()
            .id("accounts")
            .debug_selector(|| "accounts".into())
            .flex_none()
            .p_1()
            .gap_1()
            .border_t_1()
            .border_color(theme.border)
            .when(turning, |zone| {
                zone.on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, _, cx| this.scrolled(event, cx)))
                    .child(pages(&shown, theme))
            })
            .child(popover)
            .children(suggestion)
            .into_any_element()
    }
}

/// The page's names above the trigger — the one shown in the text's
/// colour, the other muted and a click away — and a dot for each, as a
/// pager draws them: what says the zone can be swiped.
fn pages(shown: &Shown, theme: &Theme) -> AnyElement {
    let chrome = look::Chrome::of(theme);
    let tab = |page: Provider| {
        let current = page == shown.provider;
        let (id, text) = match page {
            Provider::Claude => ("accounts-page-claude", t!("accounts-page-claude")),
            Provider::Codex => ("accounts-page-codex", t!("accounts-page-codex")),
        };
        div()
            .id(id)
            .debug_selector(move || id.into())
            .px_1()
            .rounded(rems_from_px(4.))
            .cursor_pointer()
            .text_color(if current { chrome.text } else { chrome.muted })
            .when(current, |tab| tab.font_weight(gpui_kit::FontWeight::SEMIBOLD))
            .when(!current, |tab| tab.hover(|tab| tab.text_color(chrome.secondary)))
            .on_click(move |_, _, cx| shell::later(cx, move |shell, cx| shell.show_accounts_page(page, cx)))
            .child(SharedString::from(text))
    };
    let dot = |page: Provider| {
        div().size(px(5.)).rounded_full().bg(if page == shown.provider { chrome.text } else { chrome.muted })
    };
    h_flex()
        .w_full()
        .px_1()
        .gap_1()
        .items_center()
        .text_xs()
        .children(shown.pages.iter().map(|page| tab(*page)))
        .child(div().flex_1())
        .child(h_flex().gap_1().pr_1().children(shown.pages.iter().map(|page| dot(*page))))
        .into_any_element()
}

/// The two bars under the trigger's name: the five hours and the week,
/// each with its number.
fn compact_bars(account: &Account, theme: &Theme) -> Option<AnyElement> {
    let report = account.usage.report.as_ref()?;
    let half = |text: String, limit: Limit| {
        v_flex()
            .flex_1()
            .min_w_0()
            .gap(rems_from_px(2.))
            .child(
                div()
                    .text_xs()
                    .text_left()
                    .text_color(look::Chrome::of(theme).secondary)
                    .child(SharedString::from(text)),
            )
            .child(bar(limit.percent, theme))
    };
    let five = report.five_hour.map(|l| half(t!("accounts-five-hour-short", percent = rounded(l.percent)), l));
    let week = report.seven_day.map(|l| half(t!("accounts-week-short", percent = rounded(l.percent)), l));
    if five.is_none() && week.is_none() {
        return None;
    }
    Some(h_flex().w_full().gap_2().children(five).children(week).into_any_element())
}

fn bar(percent: f32, theme: &Theme) -> impl IntoElement {
    let colour = match level(percent) {
        Level::Full => theme.danger,
        Level::Warn => theme.warning,
        Level::Fine => theme.primary,
    };
    div()
        .w_full()
        .h(px(4.))
        .rounded_full()
        .bg(look::Chrome::of(theme).raised)
        .child(div().h_full().rounded_full().bg(colour).w(gpui_kit::relative(percent.clamp(0.0, 100.0) / 100.0)))
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}
