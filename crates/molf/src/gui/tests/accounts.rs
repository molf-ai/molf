//! The Claude Code account at the foot of the list (D295): shown as its
//! daemon says, chosen by one call, offered when the one in use is full.

use gpui_kit::TestAppContext;
use molf_proto::{Accounts, ClaudeAccount, Limit, Usage, UsageReport, WirePath};

use super::*;

fn account(dir: &str, email: &str, five: f32, week: f32) -> ClaudeAccount {
    let limit = |percent| Some(Limit { percent, resets_at: Some(4_000_000_000) });
    ClaudeAccount {
        dir: WirePath::from(dir),
        email: Some(email.into()),
        default: dir.ends_with(".claude"),
        usage: Usage {
            report: Some(UsageReport {
                at: 4_000_000_000,
                five_hour: limit(five),
                seven_day: limit(week),
                scoped: Vec::new(),
            }),
            problem: None,
        },
    }
}

fn daemon_with(main_week: f32) -> Daemon {
    let daemon = Daemon::default();
    *daemon.0.accounts.borrow_mut() = Some(Accounts {
        list: vec![
            account("/home/u/.claude", "main@example.com", 37.0, main_week),
            account("/home/u/.claude-secondary", "second@example.com", 3.0, 12.0),
        ],
        active: WirePath::from("/home/u/.claude"),
        moves: Vec::new(),
    });
    daemon
}

fn active(cx: &mut TestAppContext) -> Option<WirePath> {
    cx.update(|cx| shell::shell(cx).read(cx).accounts_of(super::super::table::LOCAL).map(|a| a.active.clone()))
}

#[gpui_kit::test]
fn a_host_without_accounts_shows_no_switcher(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    assert!(!has(cx, window, "accounts-trigger"));
}

#[gpui_kit::test]
fn an_account_is_chosen_by_one_call_and_shown_as_the_daemon_says(cx: &mut TestAppContext) {
    let daemon = daemon_with(81.0);
    let window = start_with(cx, 1, daemon.clone());
    assert!(has(cx, window, "accounts-trigger"));
    assert!(!has(cx, window, "accounts-suggest"), "room left: nothing offered");

    press(cx, window, "accounts-trigger");
    assert!(daemon.0.calls.borrow().iter().any(|c| matches!(c, Call::RefreshUsage)), "the menu asks for the usage");
    press(cx, window, "account-1");
    let chosen = daemon.0.calls.borrow().iter().find_map(|c| match c {
        Call::SetAccount { dir } => Some(dir.clone()),
        _ => None,
    });
    assert_eq!(chosen, Some(WirePath::from("/home/u/.claude-secondary")));
    // The window holds what the daemon said back, nothing of its own.
    assert_eq!(active(cx), Some(WirePath::from("/home/u/.claude-secondary")));
}

#[gpui_kit::test]
fn a_full_account_offers_the_other_and_waits_for_the_click(cx: &mut TestAppContext) {
    let daemon = daemon_with(96.0);
    let window = start_with(cx, 1, daemon.clone());
    assert!(has(cx, window, "accounts-suggest"));
    assert!(!daemon.0.calls.borrow().iter().any(|c| matches!(c, Call::SetAccount { .. })), "never switched alone");
    press(cx, window, "accounts-suggest");
    assert_eq!(active(cx), Some(WirePath::from("/home/u/.claude-secondary")));
    assert!(!has(cx, window, "accounts-suggest"), "the one in use has room now");
}
