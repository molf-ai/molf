//! The agents' accounts of a host, at the foot of the session list (D295,
//! D373, D376): which Claude Code and which Codex account new runs start
//! on, how much of its limits is used, and a menu to choose another or add
//! one.
//!
//! One provider at a time, as a page: with accounts of both on the host, a
//! segmented control above names the two — a click on a name, or a
//! sideways swipe over the zone, turns to the other, the pages sliding the
//! way the fingers went and following them while they are down — and the
//! page looked at last is kept with the layout. Both pages are laid out
//! side by side in a strip the zone shows one of, so the zone is as tall
//! as the taller page whichever is shown: the control and the line above
//! the zone stay where they are when the page turns. With one provider
//! only there is nothing to turn, and the zone looks as it did before
//! Codex had accounts.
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
mod pager;
pub(in crate::gui) mod project;
mod swipe;

use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, Theme,
    button::{Button, ButtonCustomVariant, ButtonVariants as _},
    h_flex,
    popover::Popover,
    v_flex,
};
use gpui_kit::{
    AnyElement, App, Bounds, Context, IntoElement, ParentElement as _, Pixels, Render, ScrollWheelEvent, SharedString,
    Styled as _, Subscription, WeakEntity, Window, canvas, div, prelude::*, px, relative,
};
use molf_core::accounts::{Level, label, level, rounded, short_label, suggestion};
use molf_layout::{Place, WindowId};
use molf_proto::{Account, Accounts, Call, CallResult, Limit, Provider, SessionId, WirePath};

use super::{
    look,
    scale::rems_from_px,
    settings,
    shell::{self, Shell},
    table::{HostId, key},
};
use crate::t;

/// How long a gesture may say nothing before the pager takes it as over:
/// GPUI says a cancelled one as a move (`swipe`), and the pages would
/// stay where the fingers left them.
const QUIET: Duration = Duration::from_millis(500);

impl Shell {
    pub(in crate::gui) fn take_accounts(
        &mut self,
        host: HostId,
        provider: Provider,
        accounts: Accounts,
        cx: &mut Context<Self>,
    ) {
        let index = match provider {
            Provider::Claude => 0,
            Provider::Codex => 1,
        };
        let link = self.link_mut(host);
        let event =
            accounts.automatic.as_ref().filter(|event| link.automatic_seen[index].as_ref() != Some(event)).cloned();
        let completed = completed_moves(event.as_ref(), link.automatic_seen[index].as_ref());
        if let Some(event) = &event {
            link.automatic_seen[index] = Some(event.clone());
        }
        let seen = &mut link.project_limits_seen[index];
        seen.retain(|event| {
            accounts.folders.projects.iter().any(|p| p.folder == event.folder && p.account == event.account)
        });
        let mut limits = Vec::new();
        for event in &accounts.folders.project_limits {
            let same_period = |old: &molf_proto::ProjectAccountLimit| {
                old.folder == event.folder
                    && old.account == event.account
                    && old.window == event.window
                    && old.resets_at == event.resets_at
            };
            if !seen.iter().any(same_period) {
                limits.push(event.clone());
                seen.retain(|old| {
                    old.folder != event.folder || old.account != event.account || old.window != event.window
                });
                seen.push(event.clone());
            }
        }
        let notices: Vec<_> = limits
            .into_iter()
            .map(|event| {
                let account = accounts
                    .list
                    .iter()
                    .find(|a| a.dir == event.account)
                    .map(short_label)
                    .unwrap_or_else(|| event.account.display());
                let project = self
                    .folder_at(host, event.folder.as_path())
                    .map(|f| f.name)
                    .unwrap_or_else(|| event.folder.display());
                t!(
                    "project-account-limit",
                    project = project,
                    account = account,
                    percent = rounded(event.percent),
                    host = self.host_name(host)
                )
            })
            .collect();
        let moved: Vec<_> = completed
            .into_iter()
            .map(|moved| {
                let project = self.folder_at(host, moved.folder.as_path()).map(|f| f.name).unwrap_or_else(|| {
                    moved
                        .folder
                        .as_path()
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| moved.folder.display())
                });
                let account = accounts
                    .list
                    .iter()
                    .find(|a| a.dir == accounts.active)
                    .map(short_label)
                    .unwrap_or_else(|| accounts.active.display());
                match (moved.continued == Some(true), self.far_name(host)) {
                    (true, None) => t!("accounts-moved-continued", project = project, account = account),
                    (false, None) => t!("accounts-moved-idle", project = project, account = account),
                    (true, Some(host)) => {
                        t!("accounts-moved-continued-on", project = project, account = account, host = host)
                    }
                    (false, Some(host)) => {
                        t!("accounts-moved-idle-on", project = project, account = account, host = host)
                    }
                }
            })
            .collect();
        let said = event.filter(|event| event.moves.is_empty()).map(|event| {
            let name = |dir: &molf_proto::WirePath| {
                accounts
                    .list
                    .iter()
                    .find(|account| &account.dir == dir)
                    .map(label)
                    .unwrap_or_else(|| dir.as_path().display().to_string())
            };
            let (old, new, percent) = (name(&event.from), name(&event.to), rounded(event.percent));
            match self.far_name(host) {
                None => t!("accounts-auto-switched", new = new, old = old, percent = percent),
                Some(host) => t!("accounts-auto-switched-on", new = new, old = old, percent = percent, host = host),
            }
        });
        match provider {
            Provider::Claude => self.link_mut(host).accounts = Some(accounts),
            Provider::Codex => self.link_mut(host).codex_accounts = Some(accounts),
        }
        if let Some(said) = said {
            self.inform(said, cx);
        }
        for notice in notices.into_iter().chain(moved) {
            self.inform(notice, cx);
        }
    }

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

    /// New runs of `provider` on `host` go to `dir` — and Claude Code's
    /// running sessions with them: the daemon there does it, and says so.
    /// The window says what changed once the daemon has it: the menu closes
    /// on the click, and the name at the foot changing is easy to miss.
    pub(in crate::gui) fn set_account(
        &mut self,
        host: HostId,
        provider: Provider,
        dir: WirePath,
        _: &mut Context<Self>,
    ) {
        if !self.connected_to(host) {
            return;
        }
        let account = self.accounts_of(host, provider).and_then(|a| a.list.iter().find(|a| a.dir == dir)).map(label);
        self.request(host, Call::SetAccount { dir, provider }, move |shell, result, cx| match result {
            CallResult::Error(error) => shell.fail(host, &error, cx),
            _ => {
                let Some(account) = account else { return };
                let (account, host) = (account.as_str(), shell.host_name(host));
                let said = match provider {
                    Provider::Claude => t!("accounts-switched", account = account, host = host.as_str()),
                    Provider::Codex => t!("codex-accounts-switched", account = account, host = host.as_str()),
                };
                shell.inform(said, cx);
            }
        });
    }

    /// The menu opened: the usage now, not at the daemon's next look.
    pub(in crate::gui) fn refresh_usage(&mut self, host: HostId, cx: &mut Context<Self>) {
        self.call(host, Call::RefreshUsage, cx);
    }

    /// "Add account…" (D372): the daemon on `host` makes the account's
    /// folder and opens a terminal on it with its login typed, called by
    /// what it is for — three logins are not three rows called `home`; the
    /// terminal is shown at `place`, and the account appears once it is
    /// signed in. The dialog does not offer it while the host is away.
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
        let title = match provider {
            Provider::Claude => t!("accounts-login-claude", name = name.as_str()),
            Provider::Codex => t!("accounts-login-codex", name = name.as_str()),
        };
        // 80×24 like every new terminal (`Shell::spawn`): the window sets
        // the size it shows the moment it attaches, before the shell's
        // prompt has settled for the login to be typed.
        let call = Call::AddAccount { provider, name, title: Some(title), cols: 80, rows: 24 };
        let place = self.spawn_place(place);
        self.request(host, call, move |shell, result, cx| match result {
            CallResult::Spawned { session } => shell.show_spawned(host, session, place, cx),
            CallResult::Error(error) => shell.fail(host, &error, cx),
            _ => {}
        });
    }
}

/// The switcher: the pages' names, a line with the active account and its
/// two bars, and the menu behind it.
pub struct AccountSwitcher {
    window: WindowId,
    open: bool,
    swipe: swipe::Swipe,
    pager: pager::Pager,
    /// The page drawn last: a page that is not it any more slides in from
    /// where the pages stood.
    drawn: Option<Drawn>,
    /// The zone as it was last laid out: its width turns the fingers'
    /// pixels into pages, its top is the room the menu has above it.
    zone: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Counts the fingers' moves, so a quiet moment is the last one's.
    moved: u64,
    _subscription: Subscription,
}

/// Which page of which pages, of which host, was drawn.
#[derive(Clone, PartialEq)]
struct Drawn {
    host: HostId,
    pages: Vec<Provider>,
    at: usize,
}

impl AccountSwitcher {
    pub fn new(window: WindowId, cx: &mut Context<Self>) -> Self {
        let shell = shell::shell(cx);
        Self {
            window,
            open: false,
            swipe: swipe::Swipe::default(),
            pager: pager::Pager::default(),
            drawn: None,
            zone: Rc::new(Cell::new(None)),
            moved: 0,
            _subscription: cx.observe(&shell, |_, _, cx| cx.notify()),
        }
    }

    /// A scroll over the zone: a sideways swipe moves the pages with the
    /// fingers and turns them when the fingers lift.
    fn scrolled(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        match self.swipe.feed(event.touch_phase, event.delta, Instant::now()) {
            swipe::Swiped::Nothing => return,
            swipe::Swiped::Follow(dx) => {
                let width = self.zone.get().map_or(0.0, |zone| f32::from(zone.size.width));
                self.pager.follow(if width > 0.0 { -dx / width } else { 0.0 });
                self.open = false;
                self.moved += 1;
                let moved = self.moved;
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(QUIET).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.moved == moved && this.swipe.following() {
                            let lifted = this.swipe.lift();
                            this.swiped(lifted, cx);
                        }
                    });
                })
                .detach();
                cx.notify();
            }
            done => self.swiped(done, cx),
        }
        cx.stop_propagation();
    }

    /// The fingers lifted, or a wheel turned a notch.
    fn swiped(&mut self, swiped: swipe::Swiped, cx: &mut Context<Self>) {
        let Some(drawn) = self.drawn.clone() else { return };
        let now = Instant::now();
        let forward = match swiped {
            swipe::Swiped::Lifted(turn) => {
                // Back to the page shown from where the fingers left it; a
                // turn goes on from there once the page has changed.
                let from = self.pager.position(drawn.at, drawn.pages.len(), now);
                self.slide(from, now, cx);
                turn
            }
            swipe::Swiped::Notch { forward } => Some(forward),
            swipe::Swiped::Nothing | swipe::Swiped::Follow(_) => None,
        };
        if let Some(forward) = forward {
            self.open = false;
            let to = if forward { drawn.at.checked_add(1) } else { drawn.at.checked_sub(1) };
            match to.and_then(|to| drawn.pages.get(to).copied()) {
                Some(page) => shell::later(cx, move |shell, cx| shell.show_accounts_page(page, cx)),
                // Nothing that way: a fling there gives at the edge and
                // settles back already; a notch bounces.
                None if !self.pager.moving(now) && !cx.reduce_motion() => self.pager.bounce(forward, now),
                None => {}
            }
        }
        cx.notify();
    }

    fn slide(&mut self, from: f32, now: Instant, cx: &mut Context<Self>) {
        if cx.reduce_motion() {
            self.pager.rest();
        } else {
            self.pager.slide(from, now);
        }
    }
}

/// What the switcher shows of one provider, read out of the shell once
/// per frame: a page, its menu and its dialog.
#[derive(Clone)]
struct Shown {
    host: HostId,
    host_name: String,
    /// The host is another machine: a login there comes back to it.
    remote: bool,
    window: WindowId,
    provider: Provider,
    accounts: Accounts,
    /// The sessions' names, for a move that failed.
    names: Vec<(SessionId, String)>,
    now: u64,
}

impl Shown {
    fn read(shell: &Shell, host: HostId, provider: Provider, window: WindowId) -> Option<Shown> {
        let accounts = shell.accounts_of(host, provider)?.clone();
        let names = accounts
            .moves
            .iter()
            .filter_map(|m| Some((m.session, shell.session(key(host, m.session))?.name.clone())))
            .collect();
        Some(Shown {
            host,
            host_name: shell.host_name(host),
            remote: shell.far_name(host).is_some(),
            window,
            provider,
            accounts,
            names,
            now: now(),
        })
    }
}

impl Render for AccountSwitcher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = {
            let shell = shell::shell(cx);
            let shell = shell.read(cx);
            shell.accounts_host(self.window).and_then(|host| {
                let current = shell.accounts_page(host)?;
                let pages: Vec<Shown> = shell
                    .account_pages(host)
                    .into_iter()
                    .filter_map(|provider| Shown::read(shell, host, provider, self.window))
                    .collect();
                let at = pages.iter().position(|page| page.provider == current)?;
                Some((pages, at))
            })
        };
        let Some((pages, at)) = shown else {
            self.drawn = None;
            self.pager.rest();
            return div().into_any_element();
        };
        let now = Instant::now();
        let drawn = Drawn { host: pages[at].host, pages: pages.iter().map(|page| page.provider).collect(), at };
        if self.drawn.as_ref() != Some(&drawn) {
            // Another page of the same pages: it slides in from where the
            // pages stood — whoever turned it, this window or another. A
            // host or a set of pages of its own starts at rest.
            match self.drawn.as_ref().filter(|before| before.host == drawn.host && before.pages == drawn.pages) {
                Some(before) => {
                    let from = self.pager.position(before.at, before.pages.len(), now);
                    self.slide(from, now, cx);
                }
                None => self.pager.rest(),
            }
            // A menu open on the page that went is not the new page's.
            self.open = false;
            self.drawn = Some(drawn);
        }
        let count = pages.len();
        let position = self.pager.position(at, count, now);
        if self.pager.moving(now) {
            window.request_animation_frame();
        }

        let theme: &Theme = cx.theme();
        let switcher = cx.entity().downgrade();
        let strip = div().flex().flex_row().relative().w(relative(count as f32)).left(relative(-position)).children(
            pages.iter().enumerate().map(|(i, shown)| {
                let open = self.open && i == at;
                div().flex_none().w(relative(1.0 / count as f32)).child(page(
                    shown,
                    i == at,
                    open,
                    switcher.clone(),
                    self.zone.clone(),
                    cx,
                ))
            }),
        );
        let measured = self.zone.clone();
        let turning = count > 1;
        v_flex()
            .id("accounts")
            .debug_selector(|| "accounts".into())
            .relative()
            .flex_none()
            .p_1()
            .gap_1()
            .border_t_1()
            .border_color(theme.border)
            .child(canvas(move |bounds, _, _| measured.set(Some(bounds)), |_, _, _, _| {}).absolute().inset_0())
            .when(turning, |zone| {
                zone.on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, _, cx| this.scrolled(event, cx)))
                    .child(segments(&pages, at, position, theme))
            })
            .child(div().w_full().overflow_hidden().child(strip))
            .into_any_element()
    }
}

/// One provider's page: the active account with its bars and the menu
/// behind it, and another account offered when this one is all but spent.
/// Only the page shown answers to a test's selectors: the other is laid
/// out beside it, out of sight.
fn page(
    shown: &Shown,
    current: bool,
    open: bool,
    switcher: WeakEntity<AccountSwitcher>,
    zone: Rc<Cell<Option<Bounds<Pixels>>>>,
    cx: &App,
) -> AnyElement {
    let Some(active) = shown.accounts.list.iter().find(|a| a.dir == shown.accounts.active).cloned() else {
        return div().into_any_element();
    };
    let theme = cx.theme();
    let chrome = look::Chrome::of(theme);
    let (host, provider) = (shown.host, shown.provider);
    let name = label(&active);
    let (accessible, which) = match provider {
        Provider::Claude => (t!("accounts-button", account = name.as_str()), "claude"),
        Provider::Codex => (t!("codex-accounts-button", account = name.as_str()), "codex"),
    };
    // The list's own hover fill (D350, D425): the library's ghost one
    // is its accent, a shade stronger than every row above it.
    let fill = ButtonCustomVariant::new(cx).foreground(chrome.text).hover(chrome.hover()).active(chrome.hover());
    let trigger = Button::new(SharedString::from(format!("accounts-trigger-{which}")))
        .when(current, |button| button.debug_selector(|| "accounts-trigger".into()))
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
                        .child(mark(provider, theme))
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
    let menu_shown = shown.clone();
    let popover = Popover::new(SharedString::from(format!("accounts-popover-{which}")))
        .anchor(gpui_kit::Anchor::BottomLeft)
        .trigger(trigger)
        .trigger_style(gpui_kit::StyleRefinement::default().w_full())
        .open(open)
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
        .content(move |_, window, cx| {
            let room = zone.get().map(|zone| menu::room_above(zone.origin.y, window));
            menu::menu(&menu_shown, switcher.clone(), room, cx)
        });
    let suggestion = suggestion(&shown.accounts).map(|(other, percent)| {
        let dir = other.dir.clone();
        // Quiet and short: the account's own name and how much of it is
        // used are what to read in a narrow list, not the words around
        // them; the whole sentence is what a screen reader says.
        Button::new(SharedString::from(format!("accounts-suggest-{which}")))
            .when(current, |button| button.debug_selector(|| "accounts-suggest".into()))
            .accessibility_label(t!("accounts-switch-to", account = label(other), percent = percent))
            .ghost()
            .small()
            .w_full()
            .child(
                h_flex()
                    .w_full()
                    .gap_1()
                    .text_xs()
                    .text_color(chrome.needs_you)
                    .child(Icon::new(IconName::ArrowRight).xsmall())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_left()
                            .child(SharedString::from(t!("accounts-switch-short", account = short_label(other)))),
                    )
                    .child(div().flex_none().child(SharedString::from(t!("accounts-percent", percent = percent)))),
            )
            .on_click(move |_, _, cx| {
                let dir = dir.clone();
                shell::later(cx, move |shell, cx| shell.set_account(host, provider, dir, cx));
            })
    });
    v_flex().w_full().gap_1().child(popover).children(suggestion).into_any_element()
}

/// Whose account, at a glance: the letter the agent's settings page shows
/// on its tile (`settings::Agent::letter`), small.
fn mark(provider: Provider, theme: &Theme) -> impl IntoElement {
    let chrome = look::Chrome::of(theme);
    let agent = match provider {
        Provider::Claude => settings::Agent::Claude,
        Provider::Codex => settings::Agent::Codex,
    };
    div()
        .size(rems_from_px(15.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(rems_from_px(4.))
        .bg(chrome.raised)
        .text_size(rems_from_px(9.))
        .font_weight(gpui_kit::FontWeight::BOLD)
        .text_color(chrome.secondary)
        .child(agent.letter())
}

/// The pages' names above the account, as a segmented control: the
/// marker under the name shown moves with the pages — while the fingers
/// pull them, and as they slide — so the control shows the swipe as much
/// as the pages do. Both names keep one weight: the one shown is told by
/// its colour and the marker, and nothing beside it shifts on a turn.
fn segments(pages: &[Shown], at: usize, position: f32, theme: &Theme) -> AnyElement {
    let chrome = look::Chrome::of(theme);
    let count = pages.len() as f32;
    let marker = div()
        .absolute()
        .top_0()
        .bottom_0()
        .w(relative(1.0 / count))
        .left(relative(position.clamp(0.0, count - 1.0) / count))
        .rounded(rems_from_px(5.))
        .bg(chrome.raised)
        .border_1()
        .border_color(chrome.edge);
    let segment = |i: usize, shown: &Shown| {
        let page = shown.provider;
        let (id, text) = match page {
            Provider::Claude => ("accounts-page-claude", t!("accounts-page-claude")),
            Provider::Codex => ("accounts-page-codex", t!("accounts-page-codex")),
        };
        let current = i == at;
        div()
            .id(id)
            .debug_selector(move || id.into())
            .flex_1()
            .min_w_0()
            .py(rems_from_px(2.))
            .flex()
            .justify_center()
            .overflow_hidden()
            .whitespace_nowrap()
            .cursor_pointer()
            .text_color(if current { chrome.text } else { chrome.muted })
            .when(!current, |tab| tab.hover(|tab| tab.text_color(chrome.secondary)))
            .on_click(move |_, _, cx| shell::later(cx, move |shell, cx| shell.show_accounts_page(page, cx)))
            .child(SharedString::from(text))
    };
    h_flex()
        .relative()
        .w_full()
        .rounded(rems_from_px(6.))
        .bg(chrome.hover())
        .text_xs()
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .child(marker)
        .children(pages.iter().enumerate().map(|(i, shown)| segment(i, shown)))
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
        .child(div().h_full().rounded_full().bg(colour).w(relative(percent.clamp(0.0, 100.0) / 100.0)))
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// One result per project, after all its enrolled sessions finished. A
/// pending or failed sibling must not be announced as successfully moved.
fn completed_moves(
    event: Option<&molf_proto::AutomaticSwitch>,
    seen: Option<&molf_proto::AutomaticSwitch>,
) -> Vec<molf_proto::AutomaticMove> {
    let Some(event) = event else { return Vec::new() };
    let seen = seen.filter(|old| old.at == event.at && old.from == event.from && old.to == event.to);
    let mut completed = Vec::new();
    for (index, moved) in event.moves.iter().enumerate() {
        if event.moves[..index].iter().any(|m| m.folder == moved.folder) {
            continue;
        }
        let siblings: Vec<_> = event.moves.iter().filter(|m| m.folder == moved.folder).collect();
        if siblings.iter().any(|m| m.continued.is_none()) {
            continue;
        }
        if seen.is_some_and(|old| {
            siblings.iter().all(|m| old.moves.iter().any(|was| was.session == m.session && was.continued.is_some()))
        }) {
            continue;
        }
        let mut result = moved.clone();
        result.continued = Some(siblings.iter().any(|m| m.continued == Some(true)));
        completed.push(result);
    }
    completed
}
