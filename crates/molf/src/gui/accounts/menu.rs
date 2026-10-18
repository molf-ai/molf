//! The menu behind the switcher: every account of the page's provider with
//! its usage, the one in use marked, Claude Code's moves under way, what a
//! switch does, and "Add account…".

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::{AnyElement, App, Context, IntoElement, ParentElement as _, SharedString, Styled as _, div, prelude::*};
use molf_core::accounts::{label, rounded, stale_minutes, switch_moves_sessions};
use molf_proto::{Account, Limit, MoveFailure, MoveState, Provider, UsageProblem};

use super::{AccountSwitcher, Shown, add, bar};
use crate::gui::{scale::rems_from_px, shell};
use crate::t;

/// What the menu holds; a click on another account chooses it.
pub(super) fn menu(
    shown: &Shown,
    switcher: gpui_kit::WeakEntity<AccountSwitcher>,
    cx: &mut Context<gpui_kit::component::popover::PopoverState>,
) -> AnyElement {
    let theme: &Theme = cx.theme();
    let (host, provider) = (shown.host, shown.provider);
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
                    shell::later(cx, move |shell, cx| shell.set_account(host, provider, dir, cx));
                }
            })
            .child(account_details(account, provider, active, shown.now, theme))
    });
    let moves = moves(shown, theme);
    let title = match provider {
        Provider::Claude => t!("accounts-title", host = shown.host_name.as_str()),
        Provider::Codex => t!("codex-accounts-title", host = shown.host_name.as_str()),
    };
    // What a switch does, from the rule the phone says it by too.
    let hint = match switch_moves_sessions(provider) {
        true => t!("accounts-switch-hint"),
        false => t!("codex-accounts-switch-hint"),
    };
    let adding = {
        let (shown, close) = (shown.clone(), close.clone());
        Button::new("accounts-add")
            .debug_selector(|| "accounts-add".into())
            .ghost()
            .small()
            .w_full()
            .icon(IconName::Plus)
            .label(t!("accounts-add"))
            .on_click(move |_, window, cx| {
                close(cx);
                add::open(&shown, window, cx);
            })
    };
    v_flex()
        .w(rems_from_px(300.))
        .gap_2()
        .child(
            div()
                .text_xs()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(theme.muted_foreground)
                .child(SharedString::from(title)),
        )
        .child(v_flex().gap_1().children(rows))
        .children(moves)
        .child(div().text_xs().text_color(theme.muted_foreground).child(SharedString::from(hint)))
        .child(div().border_t_1().border_color(theme.border).pt_1().child(adding))
        .into_any_element()
}

fn account_details(account: &Account, provider: Provider, active: bool, now: u64, theme: &Theme) -> AnyElement {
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
    let status = status(account, provider, now);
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
                // The plan as the service names it: data, not a label.
                .children(account.plan.as_ref().map(|plan| {
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(SharedString::from(plan.clone()))
                }))
                .when(active, |row| {
                    row.child(
                        h_flex()
                            .flex_none()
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

/// The moves under way, counted, and the ones that failed by name: Claude
/// Code's only — Codex's sessions are never moved (D371).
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
fn status(account: &Account, provider: Provider, now: u64) -> Option<(String, bool)> {
    let usage = &account.usage;
    match (&usage.problem, provider) {
        (Some(UsageProblem::NoCredentials), _) => return Some((t!("accounts-no-credentials"), false)),
        (Some(UsageProblem::Expired), Provider::Claude) => return Some((t!("accounts-expired"), false)),
        (Some(UsageProblem::Expired), Provider::Codex) => return Some((t!("codex-accounts-expired"), false)),
        (Some(UsageProblem::ApiKey), _) => return Some((t!("accounts-api-key"), false)),
        // A login the service no longer takes: Codex's own refresh did not
        // reach it, or it was signed out elsewhere.
        (Some(UsageProblem::Refused { status: 401 }), Provider::Codex) => {
            return Some((t!("codex-accounts-refused-login"), true));
        }
        (Some(UsageProblem::Refused { status }), _) => {
            return Some((t!("accounts-refused", status = u64::from(*status)), true));
        }
        (Some(UsageProblem::Unreachable { .. }), _) => return Some((t!("accounts-unreachable"), true)),
        (None, _) => {}
    }
    match &usage.report {
        None => Some((t!("accounts-checking"), false)),
        Some(report) => stale_minutes(report, now).map(|minutes| (t!("accounts-stale", minutes = minutes), false)),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reset_is_said_in_the_largest_units_that_fit() {
        assert_eq!(resets_in(0, 59), "resets in 1 min");
        assert_eq!(resets_in(0, 42 * 60), "resets in 42 min");
        assert_eq!(resets_in(0, 2 * 3600 + 13 * 60), "resets in 2 h 13 min");
        assert_eq!(resets_in(0, 3 * 86_400 + 5 * 3600), "resets in 3 d 5 h");
        assert_eq!(resets_in(100, 50), "resets in 1 min", "a reset in the past is a moment away");
    }
}
