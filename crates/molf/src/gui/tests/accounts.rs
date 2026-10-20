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
        folders: Default::default(),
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
        folders: Default::default(),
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

fn calls(daemon: &Daemon) -> Vec<Call> {
    daemon.0.calls.borrow().clone()
}

fn project_account_menu(cx: &mut TestAppContext, window: AnyWindowHandle) {
    let mut vcx = VisualTestContext::from_window(window, cx);
    let head = center(&mut vcx, "project-0");
    vcx.simulate_mouse_down(head, gpui_kit::MouseButton::Right, Modifiers::default());
    vcx.simulate_mouse_up(head, gpui_kit::MouseButton::Right, Modifiers::default());
    cx.run_until_parked();
    cx.simulate_keystrokes(window, "down right");
    cx.run_until_parked();
}

#[gpui_kit::test]
fn the_project_submenu_sets_clears_and_shows_its_account_on_hover(cx: &mut TestAppContext) {
    let daemon = daemon_with(40.0);
    launch_with_settings(cx, daemon.clone(), Some(r#"{"projects":[{"name":"app","path":"/app"}]}"#));
    let window = cx.windows()[0];
    project_account_menu(cx, window);
    cx.simulate_keystrokes(window, "down down enter");
    cx.run_until_parked();
    let chosen = molf_proto::ProjectAccount { folder: "/app".into(), account: "/home/u/.claude-secondary".into() };
    let requests = || {
        calls(&daemon)
            .into_iter()
            .filter_map(|call| match call {
                Call::SetProjectAccount { provider, folder, account } => Some((provider, folder, account)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(requests(), vec![(Provider::Claude, chosen.folder.clone(), Some(chosen.account.clone()))]);
    assert_eq!(daemon.0.accounts.borrow().as_ref().unwrap().folders.projects.as_slice(), std::slice::from_ref(&chosen));
    assert!(
        !calls(&daemon).iter().any(|call| matches!(call, Call::SetAccount { .. })),
        "the host default was not chosen"
    );
    cx.update(|cx| {
        assert_eq!(
            shell::shell(cx).read(cx).project_account_about(0, PathBuf::from("/app").as_path()),
            ["Claude: second"]
        )
    });

    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::default());
    vcx.run_until_parked();
    let head = center(&mut vcx, "project-0");
    vcx.simulate_mouse_move(head, None, Modifiers::default());
    vcx.executor().advance_clock(std::time::Duration::from_secs(2));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("project-account-about").is_some(), "the account is in the head's tooltip");
    vcx.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::default());
    cx.run_until_parked();
    press(cx, window, "accounts-trigger");
    assert!(has(cx, window, "accounts-project-override"), "the default's popover explains the exception");
    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();
    project_account_menu(cx, window);
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert_eq!(requests().last(), Some(&(Provider::Claude, chosen.folder, None)));
    assert!(daemon.0.accounts.borrow().as_ref().unwrap().folders.projects.is_empty());
    cx.update(|cx| {
        assert!(shell::shell(cx).read(cx).project_account_about(0, PathBuf::from("/app").as_path()).is_empty())
    });
}

#[gpui_kit::test]
fn a_remote_project_account_uses_the_remote_folder_and_daemon(cx: &mut TestAppContext) {
    let local = daemon_with(40.0);
    launch_with_settings(
        cx,
        local.clone(),
        Some(r#"{"hosts":["devbox"],"projects":[{"name":"remote app","path":"/srv/app","host":"devbox"}]}"#),
    );
    let remote = Others::get(cx, "devbox");
    *remote.0.accounts.borrow_mut() = Some(claude_accounts(40.0));
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.on_update(
                1,
                Update::StateChanged(molf_proto::StateChange::of_accounts(Provider::Claude, claude_accounts(40.0))),
                cx,
            )
        })
    });
    cx.run_until_parked();
    let window = cx.windows()[0];
    project_account_menu(cx, window);
    cx.simulate_keystrokes(window, "down down enter");
    cx.run_until_parked();
    assert!(calls(&remote).iter().any(|call| matches!(call, Call::SetProjectAccount { folder, account: Some(_), .. } if folder.display() == "/srv/app")));
    assert!(!calls(&local).iter().any(|call| matches!(call, Call::SetProjectAccount { .. })));
}

#[gpui_kit::test]
fn a_project_limit_informs_once_without_choosing_an_account(cx: &mut TestAppContext) {
    let daemon = daemon_with(40.0);
    let mut accounts = claude_accounts(95.0);
    accounts
        .folders
        .projects
        .push(molf_proto::ProjectAccount { folder: "/app".into(), account: accounts.active.clone() });
    accounts.folders.project_limits.push(molf_proto::ProjectAccountLimit {
        folder: "/app".into(),
        account: accounts.active.clone(),
        window: molf_proto::UsageWindow::SevenDay,
        percent: 95.0,
        resets_at: Some(4_000_000_000),
    });
    *daemon.0.accounts.borrow_mut() = Some(accounts.clone());
    launch_with_settings(cx, daemon.clone(), Some(r#"{"projects":[{"name":"app","path":"/app"}]}"#));
    for percent in [95.0, 96.0, 99.0] {
        accounts.folders.project_limits[0].percent = percent;
        cx.update(|cx| {
            shell::shell(cx).update(cx, |shell, cx| {
                shell.on_update(
                    0,
                    Update::StateChanged(molf_proto::StateChange::of_accounts(Provider::Claude, accounts.clone())),
                    cx,
                )
            })
        });
        cx.run_until_parked();
    }
    let said = cx.update(|cx| shell::shell(cx).read(cx).informed.clone());
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("app") && said[0].contains("main's account is at 95% — switch it?"), "{said:?}");
    assert!(
        !calls(&daemon).iter().any(|call| matches!(call, Call::SetAccount { .. } | Call::SetProjectAccount { .. }))
    );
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

    // Nothing typed: the line it runs waits for a name (D375).
    assert!(!has(cx, window, "accounts-add-command"));
    assert!(has(cx, window, "accounts-add-after"));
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
    assert!(has(cx, window, "accounts-add-command"), "a name: the line it runs");
    let before = sessions(cx).len();
    press(cx, window, "accounts-add-confirm");
    assert_eq!(added(&daemon), [(Provider::Codex, "second".to_string())]);
    assert!(!dialog_open(cx, window));
    assert_eq!(sessions(cx).len(), before + 1, "the login's terminal is shown");
    // Called by what it is for, in the window's words: three logins are
    // not three rows called "home".
    let title = daemon.0.calls.borrow().iter().find_map(|c| match c {
        Call::AddAccount { title, .. } => title.clone(),
        _ => None,
    });
    assert_eq!(title.as_deref(), Some("Codex login: second"));
}

/// D375: on another machine, Codex's browser sign-in comes back to this
/// one — the dialog says what gets it through; here it is not said.
#[gpui_kit::test]
fn a_codex_login_on_another_host_says_what_its_browser_needs(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "hosts": ["devbox"] }"#));
    let devbox = Others::get(cx, "devbox");
    *devbox.0.machine.borrow_mut() = Some(super::super::host::driver::unknown("devbox"));
    *devbox.0.codex_accounts.borrow_mut() = Some(codex_accounts(30.0));
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_host(1, false, cx)));
    cx.run_until_parked();
    let window = cx.windows()[0];
    press(cx, window, "accounts-trigger");
    press(cx, window, "accounts-add");
    assert!(dialog_open(cx, window));
    assert!(has(cx, window, "accounts-add-remote"));
    assert!(!has(cx, window, "accounts-add-after"));
}

/// D376: the zone is as tall as its taller page, so the page names and
/// the line above the zone stay put when the page turns — here Codex's
/// page offers another account and Claude Code's does not.
#[gpui_kit::test]
fn the_names_of_the_pages_stay_put_when_the_page_turns(cx: &mut TestAppContext) {
    let window = start_with(cx, 1, daemon_with_both(96.0));
    let bounds = |cx: &mut TestAppContext, selector: &'static str| {
        let mut vcx = VisualTestContext::from_window(window, cx);
        vcx.run_until_parked();
        vcx.debug_bounds(selector).unwrap_or_else(|| panic!("no {selector}"))
    };
    let (zone, names) = (bounds(cx, "accounts"), bounds(cx, "accounts-page-claude"));
    assert!(!has(cx, window, "accounts-suggest"), "Claude Code's page: nothing offered");
    press(cx, window, "accounts-page-codex");
    assert!(has(cx, window, "accounts-suggest"));
    assert_eq!(bounds(cx, "accounts"), zone, "the zone did not change");
    assert_eq!(bounds(cx, "accounts-page-claude"), names, "the names did not move");
    press(cx, window, "accounts-page-claude");
    assert_eq!(page(cx), Some(Provider::Claude), "the name is where it was, and turns back");
}

/// D376: with motion on, the fingers move the pages and a turn slides the
/// new page in from the side they went to, into the place the old one had.
#[gpui_kit::test]
fn the_pages_follow_the_fingers_and_slide_into_place(cx: &mut TestAppContext) {
    let window = start_with(cx, 1, daemon_with_both(30.0));
    cx.update(|cx| cx.set_reduce_motion(false));
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.run_until_parked();
    let rest = vcx.debug_bounds("accounts-trigger").unwrap();
    let scroll = |phase, x: f32| ScrollWheelEvent {
        position: rest.center(),
        delta: ScrollDelta::Pixels(point(px(x), px(0.0))),
        modifiers: Modifiers::default(),
        touch_phase: phase,
    };
    vcx.simulate_event(scroll(TouchPhase::Started, 0.0));
    vcx.simulate_event(scroll(TouchPhase::Moved, -40.0));
    vcx.run_until_parked();
    let pulled = vcx.debug_bounds("accounts-trigger").unwrap();
    assert!(pulled.origin.x < rest.origin.x, "with the fingers: {pulled:?} from {rest:?}");
    assert_eq!(page(cx), Some(Provider::Claude), "not turned while the fingers are down");

    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.simulate_event(scroll(TouchPhase::Moved, -30.0));
    vcx.simulate_event(scroll(TouchPhase::Ended, 0.0));
    vcx.run_until_parked();
    assert_eq!(page(cx), Some(Provider::Codex));
    let coming = vcx.debug_bounds("accounts-trigger").unwrap();
    assert!(coming.origin.x > rest.origin.x, "Codex's page comes in from the right: {coming:?}");
    std::thread::sleep(std::time::Duration::from_millis(250));
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
    assert_eq!(vcx.debug_bounds("accounts-trigger").unwrap(), rest, "in place");
}

/// D376: past the last page there is nothing to turn to — the page stays.
#[gpui_kit::test]
fn a_swipe_past_the_last_page_turns_nothing(cx: &mut TestAppContext) {
    let window = start_with(cx, 1, daemon_with_both(30.0));
    press(cx, window, "accounts-page-codex");
    let mut vcx = VisualTestContext::from_window(window, cx);
    let at = center(&mut vcx, "accounts-trigger");
    for (phase, x) in [(TouchPhase::Started, 0.0), (TouchPhase::Moved, -90.0), (TouchPhase::Ended, 0.0)] {
        vcx.simulate_event(ScrollWheelEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(x), px(0.0))),
            modifiers: Modifiers::default(),
            touch_phase: phase,
        });
    }
    cx.run_until_parked();
    assert_eq!(page(cx), Some(Provider::Codex));
}

/// A choice is said once the host has it: the menu closes on the click,
/// and a name changing at the foot of the list is easy to miss.
#[gpui_kit::test]
fn a_choice_the_host_took_is_said(cx: &mut TestAppContext) {
    let daemon = daemon_with_both(30.0);
    let window = start_with(cx, 1, daemon.clone());
    let informed = |cx: &mut TestAppContext| cx.update(|cx| shell::shell(cx).read(cx).informed.clone());
    press(cx, window, "accounts-page-codex");
    press(cx, window, "accounts-trigger");
    press(cx, window, "account-1");
    assert_eq!(chosen(&daemon), [(Provider::Codex, WirePath::from("/home/u/.codex-work"))]);
    let said = informed(cx);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].starts_with("The default Codex account on ") && said[0].ends_with(" is now work@example.com."),
        "{said:?}"
    );
}

/// A page a newer build wrote is the first page here, and the layout in
/// the same file is read, not set aside.
#[gpui_kit::test]
fn a_page_this_build_does_not_know_keeps_the_layout(cx: &mut TestAppContext) {
    let mut layout = molf_layout::Workspace::new();
    let window = layout.windows()[0].id;
    layout.open(SessionId::new(0, 1), Place::Window(window)).unwrap();
    let windows = serde_json::json!({ "version": 1, "layout": layout, "accounts_page": "gemini" }).to_string();
    launch_with_files(cx, daemon_with_both(30.0), None, Some(&windows));
    assert_eq!(page(cx), Some(Provider::Claude));
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).said.clone()), Vec::<String>::new(), "nothing set aside");
}

fn automatic(accounts: &mut Accounts, at: u64) {
    let from = accounts.active.clone();
    let to = accounts.list.iter().find(|account| account.dir != from).unwrap().dir.clone();
    accounts.active = to.clone();
    accounts.automatic = Some(molf_proto::AutomaticSwitch {
        from,
        to,
        window: molf_proto::UsageWindow::SevenDay,
        percent: 95.0,
        at,
        moves: Box::default(),
    });
}

#[gpui_kit::test]
fn automatic_account_changes_are_toasted_once_per_provider_and_event(cx: &mut TestAppContext) {
    let daemon = daemon_with_both(30.0);
    let _window = start_with(cx, 1, daemon);
    let publish = |cx: &mut TestAppContext, provider, accounts| {
        cx.update(|cx| {
            shell::shell(cx).update(cx, |shell, cx| {
                shell.on_update(0, Update::StateChanged(molf_proto::StateChange::of_accounts(provider, accounts)), cx);
            })
        });
        cx.run_until_parked();
    };
    let mut claude = claude_accounts(95.0);
    automatic(&mut claude, 100);
    publish(cx, Provider::Claude, claude.clone());
    publish(cx, Provider::Claude, claude.clone());
    let mut codex = codex_accounts(95.0);
    automatic(&mut codex, 100);
    publish(cx, Provider::Codex, codex.clone());
    publish(cx, Provider::Codex, codex);
    let said = cx.update(|cx| shell::shell(cx).read(cx).informed.clone());
    assert_eq!(said.len(), 2, "usage refreshes must stay quiet: {said:?}");
    assert_eq!(said[0], "Switched to second@example.com: main@example.com reached 95%");
    assert_eq!(said[1], "Switched to work@example.com: me@example.com reached 95%");
    automatic(&mut claude, 101);
    publish(cx, Provider::Claude, claude);
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).informed.len()), 3);
}

#[gpui_kit::test]
fn historical_automatic_account_changes_stay_quiet_on_connection(cx: &mut TestAppContext) {
    let daemon = daemon_with_both(95.0);
    automatic(daemon.0.accounts.borrow_mut().as_mut().unwrap(), 99);
    start_with(cx, 1, daemon.clone());
    let informed = |cx: &mut TestAppContext| cx.update(|cx| shell::shell(cx).read(cx).informed.clone());
    assert!(informed(cx).is_empty());
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.on_update(
                0,
                Update::StateChanged(molf_proto::StateChange::of_accounts(
                    Provider::Claude,
                    daemon.0.accounts.borrow().clone().unwrap(),
                )),
                cx,
            );
        })
    });
    cx.run_until_parked();
    assert!(informed(cx).is_empty(), "the initial snapshot and its repeat are history");
}

#[gpui_kit::test]
fn account_settings_edit_each_daemon_threshold_and_allow_turning_it_off(cx: &mut TestAppContext) {
    let daemon = daemon_with_both(30.0);
    let window = start_with(cx, 1, daemon.clone());
    let settings = open_settings(cx, window, "nav-accounts");
    let value = |key: &str| daemon.0.daemon_settings().values["accounts"][key].clone();
    assert_eq!(value("auto_switch_at"), 95);
    assert_eq!(value("codex_auto_switch_at"), 95);
    for (selector, key, number) in [
        ("account-threshold-claude", "auto_switch_at", "50"),
        ("account-threshold-codex", "codex_auto_switch_at", "100"),
    ] {
        press(cx, settings, selector);
        cx.simulate_keystrokes(settings, "ctrl-a");
        cx.simulate_input(settings, number);
        cx.simulate_keystrokes(settings, "enter");
        cx.run_until_parked();
        assert_eq!(value(key), number.parse::<u32>().unwrap());
    }
    press(cx, settings, "account-threshold-claude");
    cx.simulate_keystrokes(settings, "ctrl-a");
    cx.simulate_input(settings, "49");
    cx.simulate_keystrokes(settings, "enter");
    cx.run_until_parked();
    assert_eq!(value("auto_switch_at"), 50, "out of range is not written");
    press(cx, settings, "account-auto-claude");
    assert_eq!(value("auto_switch_at"), 0);
    assert_eq!(value("codex_auto_switch_at"), 100);
    press(cx, settings, "account-auto-claude");
    assert_eq!(value("auto_switch_at"), 95, "re-enabling restores the default");
}

#[gpui_kit::test]
fn account_threshold_edits_go_to_the_selected_host(cx: &mut TestAppContext) {
    let local = Daemon::default();
    launch_with_settings(cx, local.clone(), Some(r#"{"hosts":["devbox"]}"#));
    let remote = Others::get(cx, "devbox");
    cx.update(|cx| crate::gui::settings::open_on(Some(crate::gui::settings::Section::Accounts), Some(1), cx));
    cx.run_until_parked();
    let settings = settings_window(cx);
    press(cx, settings, "account-auto-codex");
    assert_eq!(remote.0.daemon_settings().values["accounts"]["codex_auto_switch_at"], 0);
    assert_eq!(local.0.daemon_settings().values["accounts"]["codex_auto_switch_at"], 95);
}

/// A call about a session that has ended says nothing: every view still
/// holding the session asked, and the owner's window stacked four "That
/// session no longer exists." toasts. Another refusal is still said.
#[gpui_kit::test]
fn a_session_gone_under_a_call_is_not_said(cx: &mut TestAppContext) {
    let _window = start(cx, 1);
    let gone = molf_proto::CallError::new(molf_proto::ErrorCode::NoSuchSession);
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.fail(crate::gui::table::LOCAL, &gone, cx)));
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).said.clone()), Vec::<String>::new());
    let refused = molf_proto::CallError::new(molf_proto::ErrorCode::Failed);
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.fail(crate::gui::table::LOCAL, &refused, cx)));
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).said.len()), 1, "another refusal is said");
}

#[gpui_kit::test]
fn an_automatic_move_is_toasted_once_after_its_continuation(cx: &mut TestAppContext) {
    let daemon = daemon_with_both(30.0);
    start_with(cx, 1, daemon);
    let publish = |cx: &mut TestAppContext, accounts| {
        cx.update(|cx| {
            shell::shell(cx).update(cx, |shell, cx| {
                shell.on_update(
                    0,
                    Update::StateChanged(molf_proto::StateChange::of_accounts(Provider::Claude, accounts)),
                    cx,
                );
            })
        });
        cx.run_until_parked();
    };
    let mut accounts = claude_accounts(95.0);
    automatic(&mut accounts, 100);
    accounts.automatic.as_mut().unwrap().moves = vec![molf_proto::AutomaticMove {
        session: molf_proto::SessionId(1),
        folder: "/work/project".into(),
        continued: None,
    }]
    .into();
    let second = molf_proto::AutomaticMove {
        session: molf_proto::SessionId(2),
        folder: "/work/project".into(),
        continued: None,
    };
    accounts.automatic.as_mut().unwrap().moves =
        vec![accounts.automatic.as_ref().unwrap().moves[0].clone(), second].into();
    publish(cx, accounts.clone());
    assert!(cx.update(|cx| shell::shell(cx).read(cx).informed.is_empty()), "the choice is not yet a completed move");
    accounts.automatic.as_mut().unwrap().moves[0].continued = Some(true);
    publish(cx, accounts.clone());
    assert!(cx.update(|cx| shell::shell(cx).read(cx).informed.is_empty()), "the other session still needs startup");
    accounts.automatic.as_mut().unwrap().moves[1].continued = Some(false);
    publish(cx, accounts.clone());
    publish(cx, accounts);
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).informed.clone()), ["project: moved to second and continued"]);
}

#[gpui_kit::test]
fn a_restored_continuation_is_toasted_once_even_if_it_precedes_the_window(cx: &mut TestAppContext) {
    let daemon = daemon_with_both(30.0);
    let event =
        molf_proto::RestartedSession { event: 10, session: molf_proto::SessionId(1), folder: "/work/project".into() };
    *daemon.0.restarted.borrow_mut() = vec![event.clone()];
    start_with(cx, 1, daemon.clone());
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).informed.clone()), ["project: restarted and continued"]);
    let publish = |cx: &mut TestAppContext, events| {
        cx.update(|cx| {
            shell::shell(cx).update(cx, |shell, cx| {
                shell.on_update(
                    0,
                    Update::StateChanged(molf_proto::StateChange { restarted: Some(events), ..Default::default() }),
                    cx,
                );
            })
        });
        cx.run_until_parked();
    };
    publish(cx, vec![event.clone()]);
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).informed.len()), 1);
    let events = daemon.0.events.borrow().clone().unwrap();
    events.send(DriverEvent::Closed { intended: false });
    events.send(DriverEvent::Connected(None, Box::new(daemon.machine())));
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).informed.len()), 1, "the reconnect snapshot repeats no toast");
    // The same session after another daemon restart is a new event.
    publish(cx, vec![molf_proto::RestartedSession { event: 11, ..event }]);
    assert_eq!(
        cx.update(|cx| shell::shell(cx).read(cx).informed.clone()),
        ["project: restarted and continued", "project: restarted and continued"]
    );
}
