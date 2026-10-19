//! The accounts at the foot of the list (D295, D373): shown as their daemon
//! says, chosen by one call, offered when the one in use is full — a page
//! per provider when the host has Claude Code's and Codex's, turned by a
//! click or a swipe and remembered — and a new one added by a name (D372).

use gpui_kit::{Modifiers, ScrollDelta, ScrollWheelEvent, TestAppContext, TouchPhase, VisualTestContext, point, px};
use molf_proto::{Account, Accounts, Limit, Provider, Usage, UsageReport, WirePath};

use super::*;

fn account(dir: &str, email: &str, five: f32, week: f32) -> Account {
    let limit = |percent| Some(Limit { percent, resets_at: Some(4_000_000_000) });
    Account {
        dir: WirePath::from(dir),
        email: Some(email.into()),
        plan: None,
        default: dir.ends_with(".claude") || dir.ends_with(".codex"),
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

fn claude_accounts(main_week: f32) -> Accounts {
    Accounts {
        automatic: None,
        auto_switch_blocked: None,
        list: vec![
            account("/home/u/.claude", "main@example.com", 37.0, main_week),
            account("/home/u/.claude-secondary", "second@example.com", 3.0, 12.0),
        ],
        active: WirePath::from("/home/u/.claude"),
        moves: Vec::new(),
    }
}

fn codex_accounts(main_five: f32) -> Accounts {
    let mut work = account("/home/u/.codex-work", "work@example.com", 8.0, 20.0);
    work.plan = Some("pro".into());
    Accounts {
        automatic: None,
        auto_switch_blocked: None,
        list: vec![account("/home/u/.codex", "me@example.com", main_five, 50.0), work],
        active: WirePath::from("/home/u/.codex"),
        moves: Vec::new(),
    }
}

fn daemon_with(main_week: f32) -> Daemon {
    let daemon = Daemon::default();
    *daemon.0.accounts.borrow_mut() = Some(claude_accounts(main_week));
    daemon
}

fn daemon_with_both(codex_five: f32) -> Daemon {
    let daemon = daemon_with(40.0);
    *daemon.0.codex_accounts.borrow_mut() = Some(codex_accounts(codex_five));
    daemon
}

fn active(cx: &mut TestAppContext, provider: Provider) -> Option<WirePath> {
    cx.update(|cx| {
        shell::shell(cx).read(cx).accounts_of(super::super::table::LOCAL, provider).map(|a| a.active.clone())
    })
}

fn page(cx: &mut TestAppContext) -> Option<Provider> {
    cx.update(|cx| shell::shell(cx).read(cx).accounts_page(super::super::table::LOCAL))
}

fn chosen(daemon: &Daemon) -> Vec<(Provider, WirePath)> {
    daemon
        .0
        .calls
        .borrow()
        .iter()
        .filter_map(|c| match c {
            Call::SetAccount { dir, provider } => Some((*provider, dir.clone())),
            _ => None,
        })
        .collect()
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
    assert!(!has(cx, window, "accounts-page-codex"), "one provider: no pages to turn");

    press(cx, window, "accounts-trigger");
    assert!(daemon.0.calls.borrow().iter().any(|c| matches!(c, Call::RefreshUsage)), "the menu asks for the usage");
    press(cx, window, "account-1");
    assert_eq!(chosen(&daemon), [(Provider::Claude, WirePath::from("/home/u/.claude-secondary"))]);
    // The window holds what the daemon said back, nothing of its own.
    assert_eq!(active(cx, Provider::Claude), Some(WirePath::from("/home/u/.claude-secondary")));
}

#[gpui_kit::test]
fn a_full_account_offers_the_other_and_waits_for_the_click(cx: &mut TestAppContext) {
    let daemon = daemon_with(96.0);
    let window = start_with(cx, 1, daemon.clone());
    assert!(has(cx, window, "accounts-suggest"));
    assert!(chosen(&daemon).is_empty(), "never switched alone");
    press(cx, window, "accounts-suggest");
    assert_eq!(active(cx, Provider::Claude), Some(WirePath::from("/home/u/.claude-secondary")));
    assert!(!has(cx, window, "accounts-suggest"), "the one in use has room now");
}

/// D373: Claude Code's page first; Codex's a click away, where a choice is
/// Codex's — and the menu says it moves no session.
#[gpui_kit::test]
fn both_providers_are_a_page_each_and_a_choice_is_the_pages(cx: &mut TestAppContext) {
    let daemon = daemon_with_both(30.0);
    let window = start_with(cx, 1, daemon.clone());
    assert!(has(cx, window, "accounts-page-claude") && has(cx, window, "accounts-page-codex"));
    assert_eq!(page(cx), Some(Provider::Claude));

    press(cx, window, "accounts-page-codex");
    assert_eq!(page(cx), Some(Provider::Codex));
    press(cx, window, "accounts-trigger");
    press(cx, window, "account-1");
    assert_eq!(chosen(&daemon), [(Provider::Codex, WirePath::from("/home/u/.codex-work"))]);
    assert_eq!(active(cx, Provider::Codex), Some(WirePath::from("/home/u/.codex-work")));
    assert_eq!(active(cx, Provider::Claude), Some(WirePath::from("/home/u/.claude")), "Claude Code's stays");

    press(cx, window, "accounts-page-claude");
    assert_eq!(page(cx), Some(Provider::Claude));
}

/// The Codex page offers another Codex account when its own is all but
/// spent, as Claude Code's does.
#[gpui_kit::test]
fn a_full_codex_account_offers_another_codex_account(cx: &mut TestAppContext) {
    let daemon = daemon_with_both(96.0);
    let window = start_with(cx, 1, daemon.clone());
    assert!(!has(cx, window, "accounts-suggest"), "Claude Code's page: room left");
    press(cx, window, "accounts-page-codex");
    assert!(has(cx, window, "accounts-suggest"));
    press(cx, window, "accounts-suggest");
    assert_eq!(chosen(&daemon), [(Provider::Codex, WirePath::from("/home/u/.codex-work"))]);
}

/// A two-finger swipe over the zone turns the page once, however long its
/// momentum runs after the fingers are lifted.
#[gpui_kit::test]
fn a_sideways_swipe_turns_the_page_once(cx: &mut TestAppContext) {
    let window = start_with(cx, 1, daemon_with_both(30.0));
    let mut vcx = VisualTestContext::from_window(window, cx);
    let at = center(&mut vcx, "accounts-trigger");
    let scroll = |phase, x: f32| ScrollWheelEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(x), px(0.0))),
        modifiers: Modifiers::default(),
        touch_phase: phase,
    };
    for (phase, x) in [
        (TouchPhase::Started, 0.0),
        (TouchPhase::Moved, -30.0),
        (TouchPhase::Moved, -40.0),
        (TouchPhase::Ended, 0.0),
        (TouchPhase::Moved, -60.0),
        (TouchPhase::Moved, -20.0),
    ] {
        vcx.simulate_event(scroll(phase, x));
    }
    cx.run_until_parked();
    assert_eq!(page(cx), Some(Provider::Codex));

    let mut vcx = VisualTestContext::from_window(window, cx);
    for (phase, x) in [(TouchPhase::Started, 0.0), (TouchPhase::Moved, 70.0), (TouchPhase::Ended, 0.0)] {
        vcx.simulate_event(scroll(phase, x));
    }
    cx.run_until_parked();
    assert_eq!(page(cx), Some(Provider::Claude), "and back");
}

/// The page looked at last comes back with the layout (`windows.json`).
#[gpui_kit::test]
fn the_page_looked_at_last_is_kept_with_the_layout(cx: &mut TestAppContext) {
    let mut layout = molf_layout::Workspace::new();
    let window = layout.windows()[0].id;
    layout.open(SessionId::new(0, 1), Place::Window(window)).unwrap();
    layout.show_list(window, molf_layout::ListEdge::Left).unwrap();
    let windows = serde_json::json!({ "version": 1, "layout": layout, "accounts_page": "codex" }).to_string();
    launch_with_files(cx, daemon_with_both(30.0), None, Some(&windows));
    assert_eq!(page(cx), Some(Provider::Codex), "as the file says");

    let window = cx.windows()[0];
    press(cx, window, "accounts-page-claude");
    cx.update(|cx| shell::shell(cx).read(cx).flush_for_tests());
    let path = cx.update(|cx| shell::shell(cx).read(cx).dirs().windows_state_file());
    let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(saved["accounts_page"], "claude");
}

/// D372: "Add account…" asks for a name, checked as the daemon checks it,
/// and the daemon's terminal for the login is shown.
#[gpui_kit::test]
fn a_new_codex_account_is_asked_of_the_daemon_by_its_name(cx: &mut TestAppContext) {
    let daemon = daemon_with_both(30.0);
    let window = start_with(cx, 1, daemon.clone());
    press(cx, window, "accounts-page-codex");
    press(cx, window, "accounts-trigger");
    press(cx, window, "accounts-add");
    assert!(dialog_open(cx, window));
    let added = |daemon: &Daemon| {
        daemon
            .0
            .calls
            .borrow()
            .iter()
            .filter_map(|c| match c {
                Call::AddAccount { provider, name, .. } => Some((*provider, name.clone())),
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    // A backup's name, and one logged in already: said, and nothing sent.
    cx.simulate_input(window, "old.bak");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert!(has(cx, window, "accounts-add-wrong"));
    cx.simulate_keystrokes(window, &["backspace"; 12].join(" "));
    cx.simulate_input(window, "work");
    cx.run_until_parked();
    assert!(has(cx, window, "accounts-add-wrong"), "~/.codex-work is an account already");
    assert!(added(&daemon).is_empty());

    cx.simulate_keystrokes(window, &["backspace"; 12].join(" "));
    cx.simulate_input(window, "second");
    cx.run_until_parked();
    assert!(!has(cx, window, "accounts-add-wrong"));
    let before = sessions(cx).len();
    press(cx, window, "accounts-add-confirm");
    assert_eq!(added(&daemon), [(Provider::Codex, "second".to_string())]);
    assert!(!dialog_open(cx, window));
    assert_eq!(sessions(cx).len(), before + 1, "the login's terminal is shown");
}
