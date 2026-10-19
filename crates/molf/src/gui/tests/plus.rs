//! What a "+" starts (D445): the tab bar's and a project head's open a
//! menu — Claude Code, Codex, Terminal, each with its key — whose item
//! types its command line into a new terminal, against the stand-in daemon.
//! That the agents' shims know a line typed this way is `molf-agents`'s:
//! the shell finds `codex` on its `PATH` as for one typed by hand.

use molf_layout::Space;
use molf_proto::{Repo, WirePath};

use super::*;

const SETTINGS: &str = r#"{
  "projects": [ { "name": "app", "path": "/g/app" }, { "name": "api", "path": "/g/api" } ]
}"#;

/// The shipped command lines: nothing in `SETTINGS` names them.
const CLAUDE: &str = "claude --dangerously-skip-permissions";
const CODEX: &str = "codex --dangerously-bypass-approvals-and-sandbox";

/// The items' keys on the test's platform, as the menu says them.
const CLAUDE_KEY: &str = "kbd:ctrl-alt-t";
const CODEX_KEY: &str = "kbd:ctrl-alt-shift-t";
const TERMINAL_KEY: &str = "kbd:ctrl-shift-t";

/// A window with one terminal, working in `/g/app/src` of the project.
fn start_in_app(cx: &mut TestAppContext, daemon: Daemon, settings: &str) -> AnyWindowHandle {
    launch_with_settings(cx, daemon, Some(settings));
    change(cx, 1, |info| {
        info.cwd = WirePath::from("/g/app/src");
        info.repo = Some(Box::new(Repo {
            root: WirePath::from("/g/app"),
            worktree: WirePath::from("/g/app"),
            branch: Some("main".into()),
        }));
    });
    cx.windows()[0]
}

fn spawned_in(daemon: &Daemon) -> Vec<String> {
    let calls = daemon.0.calls.borrow();
    calls
        .iter()
        .filter_map(|call| match call {
            Call::Spawn(spawn) => Some(spawn.cwd.display()),
            _ => None,
        })
        .collect()
}

fn submitted(daemon: &Daemon) -> Vec<(u64, String)> {
    let calls = daemon.0.calls.borrow();
    calls
        .iter()
        .filter_map(|call| match call {
            Call::Submit { session, text, .. } => Some((session.0, text.clone())),
            _ => None,
        })
        .collect()
}

fn menu_open(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
    [CLAUDE_KEY, CODEX_KEY, TERMINAL_KEY].into_iter().all(|key| has(cx, window, key))
}

/// The pointer over a project's head, then on its "+", which it presses.
fn press_head_plus(cx: &mut TestAppContext, window: AnyWindowHandle, group: usize) {
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::default());
    let head = center(&mut vcx, leak(format!("project-{group}")));
    vcx.simulate_mouse_move(head, None, Modifiers::default());
    let plus = center(&mut vcx, leak(format!("project-new-{group}")));
    vcx.simulate_mouse_move(plus, None, Modifiers::default());
    vcx.simulate_click(plus, Modifiers::default());
    cx.run_until_parked();
}

/// D445: the tab bar's "+" offers Claude Code, Codex and a terminal, each
/// with its key; the arrows and Enter choose, as a click does, and each
/// item is its command — where the key would start it.
#[gpui_kit::test]
fn the_tab_bar_plus_offers_claude_codex_and_a_terminal(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_in_app(cx, daemon.clone(), SETTINGS);
    let before = spawned_in(&daemon).len();
    press(cx, window, "tab-plus");
    assert!(menu_open(cx, window), "three items, each with its key");
    assert_eq!(spawned_in(&daemon).len(), before, "a menu, nothing started yet");

    cx.simulate_keystrokes(window, "down down enter");
    cx.run_until_parked();
    assert!(!has(cx, window, CODEX_KEY), "the menu goes with the choice");
    assert_eq!(spawned_in(&daemon).last().map(String::as_str), Some("/g/app"), "the worktree's top, as the key");
    assert_eq!(submitted(&daemon), [(2, CODEX.to_string())]);

    press(cx, window, "tab-plus");
    press(cx, window, CLAUDE_KEY);
    assert_eq!(submitted(&daemon).last(), Some(&(3, CLAUDE.to_string())));

    let typed = submitted(&daemon).len();
    press(cx, window, "tab-plus");
    press(cx, window, TERMINAL_KEY);
    assert_eq!(spawned_in(&daemon).len(), before + 3);
    assert_eq!(submitted(&daemon).len(), typed, "a plain shell: nothing typed into it");
    let front = cx.update(|cx| {
        let shell = shell::shell(cx).read(cx);
        shell.model().selected_session(shell.model().windows()[0].id)
    });
    assert_eq!(front.map(|s| s.id), Some(4), "shown where the person is");
}

/// D445: a project head's "+" starts each in the project's folder on its
/// host, and the window goes over to the project, as its other buttons
/// do; the menu stays while the pointer goes onto it, though the head's
/// buttons are its own and come only under the pointer.
#[gpui_kit::test]
fn the_plus_of_a_project_starts_each_in_its_folder(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_in_app(cx, daemon.clone(), SETTINGS);
    press_head_plus(cx, window, 1);
    assert!(menu_open(cx, window));
    let mut vcx = VisualTestContext::from_window(window, cx);
    let codex = center(&mut vcx, CODEX_KEY);
    vcx.simulate_mouse_move(codex, None, Modifiers::default());
    vcx.run_until_parked();
    assert!(menu_open(cx, window), "still there with the pointer on it");
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.simulate_click(codex, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(spawned_in(&daemon).last().map(String::as_str), Some("/g/api"));
    assert_eq!(submitted(&daemon).last(), Some(&(2, CODEX.to_string())));
    let space = cx.update(|cx| shell::shell(cx).read(cx).model().windows()[0].space().cloned());
    assert_eq!(space, Some(Space { host: 0, root: Some("/g/api".into()) }), "the window went to the project");

    press_head_plus(cx, window, 1);
    cx.simulate_keystrokes(window, "down enter");
    cx.run_until_parked();
    assert_eq!(spawned_in(&daemon).last().map(String::as_str), Some("/g/api"));
    assert_eq!(submitted(&daemon).last(), Some(&(3, CLAUDE.to_string())));

    let typed = submitted(&daemon).len();
    press_head_plus(cx, window, 0);
    press(cx, window, TERMINAL_KEY);
    assert_eq!(spawned_in(&daemon).last().map(String::as_str), Some("/g/app"), "the project's folder, not its src");
    assert_eq!(submitted(&daemon).len(), typed, "a plain shell");
}

/// D445: an agent whose command line is empty is not offered; with both
/// empty there is nothing to choose, and "+" opens a terminal at once, as
/// it did before the menu.
#[gpui_kit::test]
fn an_empty_command_line_takes_its_agent_out_of_the_menu(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let settings = r#"{ "agent": { "command": "", "codex_command": "codex" },
                       "projects": [ { "name": "app", "path": "/g/app" } ] }"#;
    let window = start_in_app(cx, daemon.clone(), settings);
    press(cx, window, "tab-plus");
    assert!(has(cx, window, CODEX_KEY) && has(cx, window, TERMINAL_KEY));
    assert!(!has(cx, window, CLAUDE_KEY), "no agent line, no agent");
    cx.simulate_keystrokes(window, "down enter");
    cx.run_until_parked();
    assert_eq!(submitted(&daemon), [(2, "codex".to_string())]);

    let none = molf_settings::Edit::set(&["agent", "codex_command"], " ");
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.edit_settings(vec![none], cx)));
    cx.run_until_parked();
    let before = spawned_in(&daemon).len();
    press(cx, window, "tab-plus");
    assert!(!has(cx, window, TERMINAL_KEY), "no menu");
    assert_eq!(spawned_in(&daemon).len(), before + 1, "a terminal at once");
    assert_eq!(submitted(&daemon).len(), 1);
}

/// D445: `agent.plus_menu` off is the "+" from before the menu — the tab
/// bar's and a project head's open a terminal at once — with the command
/// lines untouched: the agent key still types its line. On again, the
/// menu is back without a restart.
#[gpui_kit::test]
fn the_plus_menu_turned_off_opens_a_terminal_at_once(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let settings = r#"{ "agent": { "plus_menu": false },
                       "projects": [ { "name": "app", "path": "/g/app" }, { "name": "api", "path": "/g/api" } ] }"#;
    let window = start_in_app(cx, daemon.clone(), settings);
    let before = spawned_in(&daemon).len();
    press(cx, window, "tab-plus");
    assert!(!has(cx, window, TERMINAL_KEY), "no menu");
    assert_eq!(spawned_in(&daemon).len(), before + 1, "a terminal at once");
    assert!(submitted(&daemon).is_empty(), "a plain shell: nothing typed into it");

    press_head_plus(cx, window, 1);
    assert!(!has(cx, window, TERMINAL_KEY), "no menu on the head either");
    assert_eq!(spawned_in(&daemon).len(), before + 2);
    assert_eq!(spawned_in(&daemon).last().map(String::as_str), Some("/g/api"), "in the project's folder");
    assert!(submitted(&daemon).is_empty());

    cx.simulate_keystrokes(window, "ctrl-alt-t");
    cx.run_until_parked();
    assert_eq!(submitted(&daemon).last().map(|(_, text)| text.as_str()), Some(CLAUDE), "the agent key keeps its line");

    let on = molf_settings::Edit::set(&["agent", "plus_menu"], true);
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.edit_settings(vec![on], cx)));
    cx.run_until_parked();
    let started = spawned_in(&daemon).len();
    press(cx, window, "tab-plus");
    assert!(menu_open(cx, window), "the menu back, read on the fly");
    assert_eq!(spawned_in(&daemon).len(), started, "nothing started yet");
}

/// D445: the Codex page shows the line "Codex" starts with, and what is
/// typed there is the window's `settings.json`, which the menu then types.
#[gpui_kit::test]
fn the_codex_page_edits_its_command_line(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_in_app(cx, daemon.clone(), SETTINGS);
    let settings = open_settings(cx, window, "nav-agents");
    press(cx, settings, "nav-agent-codex");
    let line = |cx: &mut TestAppContext| {
        let (_, view) = cx.update(|cx| shell::shell(cx).read(cx).settings_window()).expect("the settings window");
        cx.update(|cx| view.read(cx).line_for_tests(crate::gui::settings::Agent::Codex, cx))
    };
    assert_eq!(line(cx), CODEX, "the default, shown");
    press(cx, settings, "agent-line-codex");
    cx.simulate_keystrokes(settings, "ctrl-a");
    cx.simulate_input(settings, "codex -m gpt-5");
    cx.simulate_keystrokes(settings, "enter");
    cx.run_until_parked();
    let path = cx.update(|cx| shell::shell(cx).read(cx).dirs().settings_file());
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(text.contains(r#""codex_command": "codex -m gpt-5""#), "{text}");
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).codex_command()).as_deref(), Some("codex -m gpt-5"));
}
