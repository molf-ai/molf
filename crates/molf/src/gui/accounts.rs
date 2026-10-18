//! The Claude Code account of a host, at the foot of the session list
//! (D295): which account new and running sessions are on, how much of its
//! limits is used, and a menu to choose another.
//!
//! Everything here is what the host's daemon said: its accounts, their
//! usage and the sessions still moving. A choice is one call to that
//! daemon, which does the rest — writes the choice down, moves the
//! sessions, tells every window and phone. Nothing about accounts is kept
//! in the window, so nothing can disagree with the host.
//!
//! The host is the one of the session in front in this window; with
//! nothing in front, the first host that has accounts.

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
    popover::Popover,
    v_flex,
};
use gpui_kit::{
    AnyElement, App, Context, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Subscription, Window,
    div, prelude::*, px,
};
use molf_layout::WindowId;
use molf_proto::{Accounts, Call, ClaudeAccount, Limit, MoveFailure, MoveState, UsageProblem, WirePath};

use super::{
    look,
    scale::rems_from_px,
    shell::{self, Shell},
    table::{HostId, key},
};
use crate::t;

/// From this much of a limit used on, the bar warns; from the next, it is
/// all but gone — and another account is offered.
const WARN: f32 = 70.0;
const FULL: f32 = 90.0;

/// An answer older than this is said to be from then.
const STALE_SECS: u64 = 10 * 60;

impl Shell {
    /// The host whose accounts this window shows: the one of the session
    /// in front, else the first host that has any.
    pub(in crate::gui) fn accounts_host(&self, window: WindowId) -> Option<HostId> {
        let has = |host: HostId| self.accounts_of(host).is_some_and(|accounts| !accounts.list.is_empty());
        // An empty window names the host its next terminal opens on (flof):
        // with a remote host that is where the agents run.
        let front = self.model().selected_session(window).map(|session| session.host);
        let next = self.new_terminal_at(window, None).0;
        front
            .filter(|host| has(*host))
            .or_else(|| has(next).then_some(next))
            .or_else(|| self.hosts().into_iter().find(|host| has(*host)))
    }

    /// A host's accounts as its daemon last said.
    pub(in crate::gui) fn accounts_of(&self, host: HostId) -> Option<&Accounts> {
        self.links.get(&host).and_then(|link| link.accounts.as_ref())
    }

    /// New and running Claude Code sessions on `host` go to `dir`: the
    /// daemon there does it, and says so.
    pub(in crate::gui) fn set_account(&mut self, host: HostId, dir: WirePath, cx: &mut Context<Self>) {
        self.call(host, Call::SetAccount { dir }, cx);
    }

    /// The menu opened: the usage now, not at the daemon's next look.
    pub(in crate::gui) fn refresh_usage(&mut self, host: HostId, cx: &mut Context<Self>) {
        self.call(host, Call::RefreshUsage, cx);
    }
}

/// The switcher: a line with the active account and its two bars, and the
/// menu behind it.
pub struct AccountSwitcher {
    window: WindowId,
    open: bool,
    _subscription: Subscription,
}

impl AccountSwitcher {
    pub fn new(window: WindowId, cx: &mut Context<Self>) -> Self {
        let shell = shell::shell(cx);
        Self { window, open: false, _subscription: cx.observe(&shell, |_, _, cx| cx.notify()) }
    }
}

/// What the switcher shows, read out of the shell once per frame.
#[derive(Clone)]
struct Shown {
    host: HostId,
    host_name: String,
    accounts: Accounts,
    /// The sessions' names, for a move that failed.
    names: Vec<(molf_proto::SessionId, String)>,
    now: u64,
}

impl Render for AccountSwitcher {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = {
            let shell = shell::shell(cx);
            let shell = shell.read(cx);
            shell.accounts_host(self.window).and_then(|host| {
                let accounts = shell.accounts_of(host)?.clone();
                let names = accounts
                    .moves
                    .iter()
                    .filter_map(|m| Some((m.session, shell.session(key(host, m.session))?.name.clone())))
                    .collect();
                Some(Shown { host, host_name: shell.host_name(host), accounts, names, now: now() })
            })
        };
        let Some(shown) = shown else { return div().into_any_element() };
        let Some(active) = shown.accounts.list.iter().find(|a| a.dir == shown.accounts.active).cloned() else {
            return div().into_any_element();
        };
        let theme: &Theme = cx.theme();
        let host = shown.host;
        let name = label(&active);
        let trigger = Button::new("accounts-trigger")
            .debug_selector(|| "accounts-trigger".into())
            .accessibility_label(t!("accounts-button", account = name.as_str()))
            .ghost()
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
                            .text_color(look::Chrome::of(theme).text)
                            .child(
                                Icon::new(IconName::CircleUser).xsmall().text_color(look::Chrome::of(theme).secondary),
                            )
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
        let open = self.open;
        let switcher = cx.entity().downgrade();
        let menu_shown = shown.clone();
        let popover = Popover::new("accounts-popover")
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
            .content(move |_, _, cx| menu(&menu_shown, switcher.clone(), cx));
        let suggestion = suggestion(&shown.accounts).map(|(other, percent)| {
            let dir = other.dir.clone();
            Button::new("accounts-suggest")
                .debug_selector(|| "accounts-suggest".into())
                .label(t!("accounts-switch-to", account = label(&other), percent = percent))
                .small()
                .warning()
                .w_full()
                .on_click(move |_, _, cx| {
                    let dir = dir.clone();
                    shell::later(cx, move |shell, cx| shell.set_account(host, dir, cx));
                })
        });
        v_flex()
            .id("accounts")
            .debug_selector(|| "accounts".into())
            .flex_none()
            .p_1()
            .gap_1()
            .border_t_1()
            .border_color(theme.border)
            .child(popover)
            .children(suggestion)
            .into_any_element()
    }
}

/// What the menu holds: every account with its usage, the one in use
/// marked, the moves under way; a click on another account chooses it.
fn menu(
    shown: &Shown,
    switcher: gpui_kit::WeakEntity<AccountSwitcher>,
    cx: &mut Context<gpui_kit::component::popover::PopoverState>,
) -> AnyElement {
    let theme: &Theme = cx.theme();
    let host = shown.host;
    let close = move |cx: &mut App| {
        let _ = switcher.update(cx, |this, cx| {
            this.open = false;
            cx.notify();
        });
    };
    let rows = shown.accounts.list.iter().enumerate().map(|(i, account)| {
        let active = account.dir == shown.accounts.active;
        let dir = account.dir.clone();
        let close = close.clone();
        let id = format!("account-{i}");
        let selector = id.clone();
        Button::new(SharedString::from(id))
            .debug_selector(move || selector.clone())
            .ghost()
            .w_full()
            // As tall as the account's lines (flof): the library's fixed
            // height stacked them on top of each other.
            .h_auto()
            .py(rems_from_px(4.))
            .toggled(active)
            .on_click(move |_, _, cx| {
                close(cx);
                if !active {
                    let dir = dir.clone();
                    shell::later(cx, move |shell, cx| shell.set_account(host, dir, cx));
                }
            })
            .child(account_details(account, active, shown.now, theme))
    });
    let moves = moves(shown, theme);
    v_flex()
        .w(rems_from_px(300.))
        .gap_2()
        .child(
            div()
                .text_xs()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(theme.muted_foreground)
                .child(SharedString::from(t!("accounts-title", host = shown.host_name.as_str()))),
        )
        .child(v_flex().gap_1().children(rows))
        .children(moves)
        .child(div().text_xs().text_color(theme.muted_foreground).child(SharedString::from(t!("accounts-switch-hint"))))
        .into_any_element()
}

fn account_details(account: &ClaudeAccount, active: bool, now: u64, theme: &Theme) -> AnyElement {
    let report = account.usage.report.as_ref();
    let mut windows: Vec<(String, Limit)> = Vec::new();
    if let Some(limit) = report.and_then(|r| r.five_hour) {
        windows.push((t!("accounts-five-hour"), limit));
    }
    if let Some(limit) = report.and_then(|r| r.seven_day) {
        windows.push((t!("accounts-week"), limit));
    }
    for scoped in report.map(|r| r.scoped.as_slice()).unwrap_or_default() {
        windows.push((t!("accounts-scoped-week", model = scoped.name.as_str()), scoped.limit));
    }
    let status = status(account, now);
    v_flex()
        .w_full()
        .gap_1()
        .py_1()
        .child(
            h_flex()
                .w_full()
                .gap_2()
                .text_sm()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_left()
                        .child(SharedString::from(label(account))),
                )
                .when(active, |row| {
                    row.child(
                        h_flex()
                            .gap_1()
                            .text_xs()
                            .text_color(theme.success)
                            .child(Icon::new(IconName::Check).xsmall())
                            .child(SharedString::from(t!("accounts-active"))),
                    )
                }),
        )
        .children(windows.into_iter().map(|(name, limit)| {
            v_flex()
                .w_full()
                .gap(rems_from_px(2.))
                .child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(div().flex_1().text_left().child(SharedString::from(name)))
                        .child(SharedString::from(t!("accounts-used", percent = rounded(limit.percent))))
                        .children(limit.resets_at.map(|at| SharedString::from(resets_in(now, at)))),
                )
                .child(bar(limit.percent, theme))
        }))
        .children(status.map(|(text, warn)| {
            div()
                .text_xs()
                .text_left()
                .text_color(if warn { theme.warning } else { theme.muted_foreground })
                .child(SharedString::from(text))
        }))
        .into_any_element()
}

/// The two bars under the trigger's name: the five hours and the week,
/// each with its number.
fn compact_bars(account: &ClaudeAccount, theme: &Theme) -> Option<AnyElement> {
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
    let colour = match percent {
        p if p >= FULL => theme.danger,
        p if p >= WARN => theme.warning,
        _ => theme.primary,
    };
    div()
        .w_full()
        .h(px(4.))
        .rounded_full()
        .bg(look::Chrome::of(theme).raised)
        .child(div().h_full().rounded_full().bg(colour).w(gpui_kit::relative(percent.clamp(0.0, 100.0) / 100.0)))
}

/// The moves under way, counted, and the ones that failed by name.
fn moves(shown: &Shown, theme: &Theme) -> Option<AnyElement> {
    let moves = &shown.accounts.moves;
    if moves.is_empty() {
        return None;
    }
    let count = |want: fn(&MoveState) -> bool| moves.iter().filter(|m| want(&m.state)).count() as u64;
    let after = count(|s| matches!(s, MoveState::AfterTurn));
    let moving = count(|s| matches!(s, MoveState::Moving));
    let failed: Vec<String> = moves
        .iter()
        .filter_map(|m| match &m.state {
            MoveState::Failed { why } => {
                let name = shown.names.iter().find(|(id, _)| *id == m.session).map_or("", |(_, name)| name.as_str());
                Some(failure(name, why))
            }
            _ => None,
        })
        .collect();
    let mut lines = Vec::new();
    if after > 0 {
        lines.push((t!("accounts-moves-after-turn", count = after), false));
    }
    if moving > 0 {
        lines.push((t!("accounts-moves-moving", count = moving), false));
    }
    lines.extend(failed.into_iter().map(|line| (line, true)));
    Some(
        v_flex()
            .gap_1()
            .children(lines.into_iter().map(|(text, warn)| {
                div()
                    .text_xs()
                    .text_color(if warn { theme.warning } else { theme.muted_foreground })
                    .child(SharedString::from(text))
            }))
            .into_any_element(),
    )
}

fn failure(session: &str, why: &MoveFailure) -> String {
    match why {
        MoveFailure::NoShell => t!("accounts-failed-no-shell", session = session),
        MoveFailure::NotInteractive => t!("accounts-failed-print", session = session),
        MoveFailure::NoTranscript => t!("accounts-failed-no-transcript", session = session),
        MoveFailure::DidNotStop => t!("accounts-failed-did-not-stop", session = session),
        MoveFailure::Copy { .. } => t!("accounts-failed-copy", session = session),
    }
}

/// What is wrong with an account's usage, or how old it is; `true` when
/// it is worth a warning colour.
fn status(account: &ClaudeAccount, now: u64) -> Option<(String, bool)> {
    let usage = &account.usage;
    match &usage.problem {
        Some(UsageProblem::NoCredentials) => return Some((t!("accounts-no-credentials"), false)),
        Some(UsageProblem::Expired) => return Some((t!("accounts-expired"), false)),
        Some(UsageProblem::Refused { status }) => {
            return Some((t!("accounts-refused", status = u64::from(*status)), true));
        }
        Some(UsageProblem::Unreachable { .. }) => return Some((t!("accounts-unreachable"), true)),
        None => {}
    }
    match &usage.report {
        None => Some((t!("accounts-checking"), false)),
        Some(report) if now.saturating_sub(report.at) >= STALE_SECS => {
            let minutes: u64 = now.saturating_sub(report.at) / 60;
            Some((t!("accounts-stale", minutes = minutes), false))
        }
        Some(_) => None,
    }
}

/// What an account is called: its address, else its directory's name.
fn label(account: &ClaudeAccount) -> String {
    account.email.clone().unwrap_or_else(|| {
        account.dir.as_path().file_name().map_or_else(|| account.dir.display(), |n| n.to_string_lossy().into_owned())
    })
}

/// The most used of an account's limits, in percent; `None` without an
/// answer.
fn most_used(account: &ClaudeAccount) -> Option<f32> {
    let report = account.usage.report.as_ref()?;
    report
        .five_hour
        .iter()
        .chain(report.seven_day.iter())
        .chain(report.scoped.iter().map(|s| &s.limit))
        .map(|l| l.percent)
        .reduce(f32::max)
}

/// Another account to offer when the active one is all but used up: the
/// least used of those known to have room, with how much of it is used.
/// Offered, never taken: the person clicks.
fn suggestion(accounts: &Accounts) -> Option<(ClaudeAccount, u64)> {
    let active = accounts.list.iter().find(|a| a.dir == accounts.active)?;
    if most_used(active)? < FULL {
        return None;
    }
    accounts
        .list
        .iter()
        .filter(|a| a.dir != accounts.active)
        .filter_map(|a| Some((a, most_used(a)?)))
        .filter(|(_, used)| *used < FULL)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(a, used)| (a.clone(), rounded(used)))
}

fn rounded(percent: f32) -> u64 {
    percent.max(0.0).round() as u64
}

/// When a window starts over, from `now`, in the largest units that say
/// it: minutes under an hour, hours and minutes under a day, then days and
/// hours.
fn resets_in(now: u64, at: u64) -> String {
    let left = at.saturating_sub(now);
    let (days, hours, minutes) = (left / 86_400, left % 86_400 / 3600, left % 3600 / 60);
    match (days, hours) {
        (0, 0) => t!("accounts-resets-minutes", minutes = minutes.max(1)),
        (0, _) => t!("accounts-resets-hours", hours = hours, minutes = minutes),
        _ => t!("accounts-resets-days", days = days, hours = hours),
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use molf_proto::{Usage, UsageReport};

    use super::*;

    fn account(dir: &str, five: Option<f32>, week: Option<f32>) -> ClaudeAccount {
        let limit = |percent| Limit { percent, resets_at: None };
        ClaudeAccount {
            dir: WirePath::from(dir),
            email: None,
            default: dir.ends_with(".claude"),
            usage: Usage {
                report: (five.is_some() || week.is_some()).then(|| UsageReport {
                    at: 0,
                    five_hour: five.map(limit),
                    seven_day: week.map(limit),
                    scoped: Vec::new(),
                }),
                problem: None,
            },
        }
    }

    fn accounts(active: &str, list: Vec<ClaudeAccount>) -> Accounts {
        Accounts { list, active: WirePath::from(active), moves: Vec::new() }
    }

    #[test]
    fn another_account_is_offered_only_when_this_one_is_all_but_used() {
        let list = vec![account("/h/.claude", Some(40.0), Some(95.0)), account("/h/.claude-b", Some(12.0), Some(30.4))];
        let (other, used) = suggestion(&accounts("/h/.claude", list.clone())).unwrap();
        assert_eq!((other.dir.0.to_str(), used), (Some("/h/.claude-b"), 30));
        // Room left: nothing offered.
        assert!(suggestion(&accounts("/h/.claude-b", list)).is_none());
        // Every other one full or unknown: nothing offered either.
        let list = vec![account("/h/.claude", Some(100.0), None), account("/h/.claude-b", None, Some(99.0))];
        assert!(suggestion(&accounts("/h/.claude", list)).is_none());
        let list = vec![account("/h/.claude", Some(100.0), None), account("/h/.claude-c", None, None)];
        assert!(suggestion(&accounts("/h/.claude", list)).is_none());
    }

    #[test]
    fn an_account_is_its_address_else_its_folder() {
        let mut named = account("/h/.claude-secondary", None, None);
        assert_eq!(label(&named), ".claude-secondary");
        named.email = Some("me@example.com".into());
        assert_eq!(label(&named), "me@example.com");
    }

    #[test]
    fn a_reset_is_said_in_the_largest_units_that_fit() {
        assert_eq!(resets_in(0, 59), "resets in 1 min");
        assert_eq!(resets_in(0, 42 * 60), "resets in 42 min");
        assert_eq!(resets_in(0, 2 * 3600 + 13 * 60), "resets in 2 h 13 min");
        assert_eq!(resets_in(0, 3 * 86_400 + 5 * 3600), "resets in 3 d 5 h");
        assert_eq!(resets_in(100, 50), "resets in 1 min", "a reset in the past is a moment away");
    }
}
