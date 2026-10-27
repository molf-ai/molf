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

/// A fake OpenRouter key: the stand-in speaks no HTTP.
const KEY: &str = "sk-or-v1-test";

/// Every `SpawnOpenRouter` the daemon heard: where, the model, the small
/// one and the flags.
fn openrouter_spawns(daemon: &Daemon) -> Vec<(String, String, String, Vec<String>)> {
    let calls = daemon.0.calls.borrow();
    calls
        .iter()
        .filter_map(|call| match call {
            Call::SpawnOpenRouter { cwd, model, small_model, flags, .. } => {
                Some((cwd.display(), model.clone(), small_model.clone(), flags.clone()))
            }
            _ => None,
        })
        .collect()
}

/// A daemon whose host has OpenRouter's key connected already.
fn with_openrouter() -> Daemon {
    let daemon = Daemon::default();
    *daemon.0.openrouter.borrow_mut() = Some(molf_proto::IntegrationInfo {
        id: molf_proto::OPENROUTER.into(),
        connected: true,
        account: Some("tester".into()),
        base_url: Some("https://openrouter.ai/api".into()),
        unverified: false,
        problem: None,
    });
    daemon
}

/// D459: DeepSeek is in the "+" menu only on a host whose OpenRouter key
/// is connected — without it the third item is Terminal — and connected
/// from the settings page it is there, between Codex and Terminal: a model
/// picked asks the daemon for Claude Code on it, with the small model and
/// the flags of the Claude Code line, in the folder the agent key uses.
#[gpui_kit::test]
fn deepseek_is_offered_only_where_the_host_has_the_openrouter_key(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_in_app(cx, daemon.clone(), SETTINGS);
    let before = spawned_in(&daemon).len();
    press(cx, window, "tab-plus");
    cx.simulate_keystrokes(window, "down down down enter");
    cx.run_until_parked();
    assert_eq!(spawned_in(&daemon).len(), before + 1, "the third item is Terminal");
    assert!(openrouter_spawns(&daemon).is_empty());

    let settings = open_settings(cx, window, "nav-integrations");
    assert!(has(cx, settings, "integration-connect-openrouter") && has(cx, settings, "integration-connect-pastedev"));
    press(cx, settings, "integration-connect-openrouter");
    cx.simulate_input(settings, KEY);
    press(cx, settings, "integration-confirm");
    let connected = daemon.0.calls.borrow().iter().any(|call| {
        matches!(call, Call::ConnectIntegration { id, token, base_url: None }
            if id == molf_proto::OPENROUTER && token.expose() == KEY)
    });
    assert!(connected, "the key went to the daemon, with OpenRouter's usual address left to it");
    assert!(has(cx, settings, "integration-disconnect-openrouter"));
    assert!(has(cx, settings, "integration-connect-pastedev"), "paste.dev.su untouched");
    assert!(!settings_text(cx).contains(KEY), "the key is in no file of the window's");

    let typed = submitted(&daemon).len();
    press(cx, window, "tab-plus");
    assert!(menu_open(cx, window), "the keyed items are all still there");
    cx.simulate_keystrokes(window, "down down down right");
    cx.run_until_parked();
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    // Where the agent key would start: the terminal in front's folder, the
    // one just opened in `/g/app/src`, which says no repository.
    assert_eq!(
        openrouter_spawns(&daemon),
        [(
            "/g/app/src".to_string(),
            "~deepseek/deepseek-flash-latest".to_string(),
            "~deepseek/deepseek-flash-latest".to_string(),
            vec!["--dangerously-skip-permissions".to_string()]
        )]
    );
    assert_eq!(submitted(&daemon).len(), typed, "the daemon types its line itself");
    let front = cx.update(|cx| {
        let shell = shell::shell(cx).read(cx);
        shell.model().selected_session(shell.model().windows()[0].id)
    });
    assert_eq!(front.map(|s| s.id), Some(3), "shown where the person is");
}

/// D459: a project head's "+" starts Claude Code on OpenRouter in the
/// project's folder on its host, the window gone over to the project; a
/// model further down the list is that one; and an agent line that is not
/// Claude Code's gives it no flags.
#[gpui_kit::test]
fn deepseek_of_a_project_starts_in_its_folder(cx: &mut TestAppContext) {
    let daemon = with_openrouter();
    let settings = r#"{ "agent": { "command": "my-agent --fast" },
                       "openrouter": { "small_model": "not an id" },
                       "projects": [ { "name": "app", "path": "/g/app" }, { "name": "api", "path": "/g/api" } ] }"#;
    let window = start_in_app(cx, daemon.clone(), settings);
    press_head_plus(cx, window, 1);
    cx.simulate_keystrokes(window, "down down down right");
    cx.run_until_parked();
    cx.simulate_keystrokes(window, "down down enter");
    cx.run_until_parked();
    let model = "deepseek/deepseek-v4.1-flash-1017".to_string();
    assert_eq!(
        openrouter_spawns(&daemon),
        [("/g/api".to_string(), model.clone(), model, vec![])],
        "the third model; no small model that is an id: the model itself; another agent's flags are not Claude Code's"
    );
    let space = cx.update(|cx| shell::shell(cx).read(cx).model().windows()[0].space().cloned());
    assert_eq!(space, Some(Space { host: 0, root: Some("/g/api".into()) }));
}

/// D459: a word of the Claude Code line that Claude Code on OpenRouter is
/// not started with is said by name, and nothing is asked of the daemon —
/// whose refusal would say only that it does not do that; the line's own
/// `--model` is left out, the model picked being the one.
#[gpui_kit::test]
fn a_word_of_the_claude_line_deepseek_cannot_take_is_said_by_name(cx: &mut TestAppContext) {
    let daemon = with_openrouter();
    let settings = r#"{ "agent": { "command": "claude --dangerously-skip-permissions --add-dir ~/x" },
                       "projects": [ { "name": "app", "path": "/g/app" } ] }"#;
    let window = start_in_app(cx, daemon.clone(), settings);
    let pick_the_first_model = |cx: &mut TestAppContext| {
        press(cx, window, "tab-plus");
        cx.simulate_keystrokes(window, "down down down right");
        cx.run_until_parked();
        cx.simulate_keystrokes(window, "enter");
        cx.run_until_parked();
    };
    let before = spawned_in(&daemon).len();
    pick_the_first_model(cx);
    assert!(openrouter_spawns(&daemon).is_empty(), "nothing asked of the daemon");
    assert_eq!(spawned_in(&daemon).len(), before, "nor a terminal opened");
    let said = cx.update(|cx| shell::shell(cx).read(cx).said.clone());
    assert!(said.last().is_some_and(|text| text.contains("“~/x”")), "the word, by name: {said:?}");

    let line = molf_settings::Edit::set(&["agent", "command"], "claude --model opus --dangerously-skip-permissions");
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.edit_settings(vec![line], cx)));
    cx.run_until_parked();
    pick_the_first_model(cx);
    let asked: Vec<(String, Vec<String>)> =
        openrouter_spawns(&daemon).into_iter().map(|(_, model, _, flags)| (model, flags)).collect();
    assert_eq!(
        asked,
        [("~deepseek/deepseek-flash-latest".to_string(), vec!["--dangerously-skip-permissions".to_string()])],
        "Claude's opus is no flag of DeepSeek's"
    );
}

/// D459: with the key but an empty list there is no DeepSeek; the
/// person's own programs come after it, each a terminal with its command
/// typed — and they alone are reason enough for a menu.
#[gpui_kit::test]
fn the_persons_programs_start_a_terminal_and_type_their_command(cx: &mut TestAppContext) {
    let daemon = with_openrouter();
    let settings = r#"{ "agent": { "command": "", "codex_command": "",
                                   "programs": [ { "label": "fleffy-agent", "command": "fleffy-agent --fast" },
                                                 { "label": "  ", "command": "nameless" } ] },
                       "openrouter": { "models": [] },
                       "projects": [ { "name": "app", "path": "/g/app" } ] }"#;
    let window = start_in_app(cx, daemon.clone(), settings);
    let before = spawned_in(&daemon).len();
    press(cx, window, "tab-plus");
    assert!(has(cx, window, TERMINAL_KEY), "a menu: the program and Terminal");
    assert_eq!(spawned_in(&daemon).len(), before, "nothing started yet");
    cx.simulate_keystrokes(window, "down enter");
    cx.run_until_parked();
    assert_eq!(spawned_in(&daemon).last().map(String::as_str), Some("/g/app"));
    assert_eq!(submitted(&daemon), [(2, "fleffy-agent --fast".to_string())]);
    assert!(openrouter_spawns(&daemon).is_empty());

    press(cx, window, "tab-plus");
    cx.simulate_keystrokes(window, "down down enter");
    cx.run_until_parked();
    assert_eq!(spawned_in(&daemon).len(), before + 2, "the second item is Terminal: no nameless program");
    assert_eq!(submitted(&daemon).len(), 1);
}

/// The settings page scrolled to its end, under the pointer.
fn to_the_end_of_the_page(cx: &mut TestAppContext, settings: AnyWindowHandle) {
    use gpui_kit::{ScrollDelta, ScrollWheelEvent, TouchPhase};
    let mut vcx = VisualTestContext::from_window(settings, cx);
    let at = center(&mut vcx, "integration-connect-pastedev");
    vcx.simulate_mouse_move(at, None, Modifiers::default());
    vcx.simulate_event(ScrollWheelEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(0.), px(-3000.))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
    });
    vcx.run_until_parked();
}

fn models(cx: &mut TestAppContext) -> Vec<String> {
    cx.update(|cx| shell::shell(cx).read(cx).settings().openrouter.models.clone())
}

/// D459: the integrations page lists the models DeepSeek offers — the
/// window's own `settings.json` — adds one typed, refuses what is no
/// model's id, and changes the small model.
#[gpui_kit::test]
fn the_integrations_page_edits_the_models_deepseek_offers(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_in_app(cx, daemon.clone(), SETTINGS);
    let settings = open_settings(cx, window, "nav-integrations");
    to_the_end_of_the_page(cx, settings);
    press(cx, settings, "openrouter-model-add");
    cx.simulate_input(settings, "qwen/qwen3-coder");
    cx.simulate_keystrokes(settings, "enter");
    cx.run_until_parked();
    let list = models(cx);
    assert_eq!(list.len(), 6, "{list:?}");
    assert_eq!(list.last().map(String::as_str), Some("qwen/qwen3-coder"));
    assert!(settings_text(cx).contains("qwen/qwen3-coder"));

    cx.simulate_input(settings, "rm -rf ~");
    cx.simulate_keystrokes(settings, "enter");
    cx.run_until_parked();
    assert!(has(cx, settings, "openrouter-model-wrong"), "said, not written");
    assert!(!has(cx, settings, "openrouter-small-wrong"), "under the models, not the small one");
    assert_eq!(models(cx).len(), 6);

    let small =
        |cx: &mut TestAppContext| cx.update(|cx| shell::shell(cx).read(cx).settings().openrouter.small_model.clone());
    press(cx, settings, "openrouter-small-model");
    cx.simulate_keystrokes(settings, "ctrl-a");
    cx.simulate_input(settings, "deepseek v3");
    cx.simulate_keystrokes(settings, "enter");
    cx.run_until_parked();
    assert!(has(cx, settings, "openrouter-small-wrong"), "said under its own field");
    assert_eq!(small(cx), "~deepseek/deepseek-flash-latest", "and not written");

    cx.simulate_keystrokes(settings, "ctrl-a");
    cx.simulate_input(settings, "deepseek/deepseek-v3.2");
    cx.simulate_keystrokes(settings, "enter");
    cx.run_until_parked();
    assert_eq!(small(cx), "deepseek/deepseek-v3.2");
    assert!(!has(cx, settings, "openrouter-small-wrong"), "a good one clears what was said of it");
    assert!(has(cx, settings, "openrouter-model-wrong"), "and only of it");

    // A refused one left: the field shows the one in use again, and what
    // was said of it goes with the words it was said of.
    cx.simulate_keystrokes(settings, "ctrl-a");
    cx.simulate_input(settings, "not an id");
    cx.simulate_keystrokes(settings, "enter");
    cx.run_until_parked();
    assert!(has(cx, settings, "openrouter-small-wrong"));
    press(cx, settings, "openrouter-model-add");
    assert!(!has(cx, settings, "openrouter-small-wrong"), "the field holds the small model in use");
    assert_eq!(small(cx), "deepseek/deepseek-v3.2");
}

/// A right click in the middle of `selector`, the pointer brought there
/// first, as a hand would.
fn right_click(cx: &mut TestAppContext, window: AnyWindowHandle, selector: &'static str) {
    let mut vcx = VisualTestContext::from_window(window, cx);
    let at = center(&mut vcx, selector);
    vcx.simulate_mouse_move(at, None, Modifiers::default());
    vcx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    vcx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    cx.run_until_parked();
}

/// The pointer over a project's head, then on its "+", which it right
/// clicks.
fn right_click_head_plus(cx: &mut TestAppContext, window: AnyWindowHandle, group: usize) {
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::default());
    let head = center(&mut vcx, leak(format!("project-{group}")));
    vcx.simulate_mouse_move(head, None, Modifiers::default());
    vcx.run_until_parked();
    right_click(cx, window, leak(format!("project-new-{group}")));
}

/// What the "+" leaves out, as the window's settings say.
fn hidden(cx: &mut TestAppContext) -> Vec<String> {
    cx.update(|cx| shell::shell(cx).read(cx).settings().agent.plus_hidden.clone())
}

/// D460: a right click on the tab bar's "+" opens its chooser, not its
/// menu: what it offers but a terminal. Codex ticked off is written to
/// `settings.json` and gone from the tab bar's "+", a project head's and
/// the keys' hints there — while its key still starts it; ticked back on,
/// it is in the menu again, read on the fly.
#[gpui_kit::test]
fn a_right_click_on_the_plus_ticks_codex_off_and_on(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_in_app(cx, daemon.clone(), SETTINGS);
    let before = spawned_in(&daemon).len();
    right_click(cx, window, "tab-plus");
    assert!(has(cx, window, "plus-show-agent") && has(cx, window, "plus-show-codex"), "the chooser");
    assert!(!has(cx, window, "plus-show-deepseek"), "no OpenRouter key on this host: no DeepSeek to choose");
    assert!(!has(cx, window, CLAUDE_KEY) && !has(cx, window, TERMINAL_KEY), "not the menu");
    assert_eq!(spawned_in(&daemon).len(), before, "nothing started");

    press(cx, window, "plus-show-codex");
    assert_eq!(hidden(cx), ["codex"]);
    assert!(settings_text(cx).contains(r#""plus_hidden""#), "{}", settings_text(cx));
    assert!(!has(cx, window, "plus-show-codex"), "the chooser goes with the choice");

    press(cx, window, "tab-plus");
    assert!(has(cx, window, CLAUDE_KEY) && has(cx, window, TERMINAL_KEY), "the menu, without Codex");
    assert!(!has(cx, window, CODEX_KEY), "nor its key's hint");
    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();
    press_head_plus(cx, window, 1);
    assert!(has(cx, window, CLAUDE_KEY) && !has(cx, window, CODEX_KEY), "a project head's too");
    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();

    cx.simulate_keystrokes(window, "ctrl-alt-shift-t");
    cx.run_until_parked();
    assert_eq!(submitted(&daemon).last(), Some(&(2, CODEX.to_string())), "the key keeps its command");

    right_click(cx, window, "tab-plus");
    press(cx, window, "plus-show-codex");
    assert!(hidden(cx).is_empty(), "ticked back on");
    press(cx, window, "tab-plus");
    assert!(menu_open(cx, window), "Codex back in the menu");
}

/// D460: a click on "+" reaches the ticks too — the owner asked for them
/// there — as the menu's last item, under a line, a submenu: every start
/// above keeps its place and its key. The tab bar's and a head's alike.
#[gpui_kit::test]
fn the_plus_menu_ends_in_the_chooser(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_in_app(cx, daemon.clone(), SETTINGS);
    let before = spawned_in(&daemon).len();
    press(cx, window, "tab-plus");
    assert!(menu_open(cx, window), "the starts, each with its key");
    assert!(!has(cx, window, "plus-show-codex"), "the chooser folded");
    cx.simulate_keystrokes(window, "up right");
    cx.run_until_parked();
    assert!(has(cx, window, "plus-show-agent") && has(cx, window, "plus-show-codex"), "the last item opens it");
    cx.simulate_keystrokes(window, "down enter");
    cx.run_until_parked();
    assert_eq!(hidden(cx), ["codex"]);
    assert!(!has(cx, window, TERMINAL_KEY), "the menu goes with the choice");
    assert_eq!(spawned_in(&daemon).len(), before, "nothing started");
    assert!(submitted(&daemon).is_empty());

    press_head_plus(cx, window, 1);
    assert!(has(cx, window, CLAUDE_KEY) && !has(cx, window, CODEX_KEY));
    cx.simulate_keystrokes(window, "up right down enter");
    cx.run_until_parked();
    assert!(hidden(cx).is_empty(), "Codex ticked back on from a head's menu");
    press(cx, window, "tab-plus");
    assert!(menu_open(cx, window));
}

/// D460: a right click on a project head's "+" is its chooser, not the
/// head's menu, which a right click on the head itself still opens; the
/// agent ticked off there leaves both "+" menus, and with everything
/// ticked off the "+" is a terminal at once — a menu of a terminal alone
/// is none — while the chooser stays the way back.
#[gpui_kit::test]
fn the_chooser_of_a_project_head_and_a_plus_with_nothing_left(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_in_app(cx, daemon.clone(), SETTINGS);
    right_click_head_plus(cx, window, 1);
    assert!(has(cx, window, "plus-show-agent") && has(cx, window, "plus-show-codex"), "the chooser");
    press(cx, window, "plus-show-agent");
    assert_eq!(hidden(cx), ["agent"]);

    let mut vcx = VisualTestContext::from_window(window, cx);
    let head = center(&mut vcx, "project-1");
    vcx.simulate_mouse_move(head, None, Modifiers::default());
    vcx.simulate_mouse_down(head, MouseButton::Right, Modifiers::default());
    vcx.simulate_mouse_up(head, MouseButton::Right, Modifiers::default());
    cx.run_until_parked();
    assert!(!has(cx, window, "plus-show-codex"), "on the head itself, the head's own menu");
    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();

    press_head_plus(cx, window, 1);
    assert!(has(cx, window, CODEX_KEY) && !has(cx, window, CLAUDE_KEY), "the agent gone from the head's +");
    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();
    press(cx, window, "tab-plus");
    assert!(has(cx, window, CODEX_KEY) && !has(cx, window, CLAUDE_KEY), "and from the tab bar's");
    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();

    right_click(cx, window, "tab-plus");
    press(cx, window, "plus-show-codex");
    assert_eq!(hidden(cx), ["agent", "codex"], "the list grows, the rest as it was");
    let before = spawned_in(&daemon).len();
    press(cx, window, "tab-plus");
    assert!(!has(cx, window, TERMINAL_KEY), "no menu");
    assert_eq!(spawned_in(&daemon).len(), before + 1, "a terminal at once");
    assert!(submitted(&daemon).is_empty(), "a plain shell");
    press_head_plus(cx, window, 1);
    assert_eq!(spawned_in(&daemon).last().map(String::as_str), Some("/g/api"), "the head's: one in its folder");

    right_click(cx, window, "tab-plus");
    assert!(has(cx, window, "plus-show-agent"), "the chooser still opens: the way back");
    press(cx, window, "plus-show-agent");
    assert_eq!(hidden(cx), ["codex"]);
    let started = spawned_in(&daemon).len();
    press(cx, window, "tab-plus");
    assert!(has(cx, window, CLAUDE_KEY) && has(cx, window, TERMINAL_KEY), "a menu again");
    assert_eq!(spawned_in(&daemon).len(), started);
}

/// D460: the chooser lists the person's programs by their labels, and
/// DeepSeek where the host has the key; a program ticked off is hidden by
/// its label, and the only one gone leaves no menu.
#[gpui_kit::test]
fn the_chooser_lists_the_programs_by_label_and_deepseek(cx: &mut TestAppContext) {
    let daemon = with_openrouter();
    let settings = r#"{ "agent": { "command": "", "codex_command": "",
                                   "programs": [ { "label": "fleffy-agent", "command": "fleffy-agent --fast" } ] },
                       "projects": [ { "name": "app", "path": "/g/app" } ] }"#;
    let window = start_in_app(cx, daemon.clone(), settings);
    right_click(cx, window, "tab-plus");
    assert!(has(cx, window, "plus-show-deepseek") && has(cx, window, "plus-show-program:fleffy-agent"));
    assert!(!has(cx, window, "plus-show-agent") && !has(cx, window, "plus-show-codex"), "no lines, nothing to hide");
    press(cx, window, "plus-show-deepseek");
    assert_eq!(hidden(cx), ["deepseek"]);

    let before = spawned_in(&daemon).len();
    press(cx, window, "tab-plus");
    assert!(has(cx, window, TERMINAL_KEY), "the program and Terminal");
    cx.simulate_keystrokes(window, "down enter");
    cx.run_until_parked();
    assert_eq!(
        submitted(&daemon).last(),
        Some(&(2, "fleffy-agent --fast".to_string())),
        "the first item is the program"
    );
    assert!(openrouter_spawns(&daemon).is_empty(), "no DeepSeek before it");

    right_click(cx, window, "tab-plus");
    press(cx, window, "plus-show-program:fleffy-agent");
    assert_eq!(hidden(cx), ["deepseek", "program:fleffy-agent"]);
    let started = spawned_in(&daemon).len();
    press(cx, window, "tab-plus");
    assert!(!has(cx, window, TERMINAL_KEY), "nothing but a terminal left: no menu");
    assert_eq!(spawned_in(&daemon).len(), started + 1, "a terminal at once");
    assert_eq!(spawned_in(&daemon).len(), before + 2);
}

/// The window with nothing on it: its one terminal kept, its tab hidden.
fn emptied(cx: &mut TestAppContext, window: AnyWindowHandle) {
    pin(cx, 1);
    cx.simulate_keystrokes(window, "ctrl-shift-w");
    cx.run_until_parked();
    assert!(has(cx, window, "island-empty"));
}

/// D460: the empty island offers DeepSeek after Codex only where its host
/// has OpenRouter's key — Claude Code on the first model, as the "+"
/// menu's item starts it, with the Claude Code line's flags — and leaves
/// out what the "+" leaves out, whose key still starts it.
#[gpui_kit::test]
fn the_empty_island_offers_deepseek_and_leaves_out_what_the_plus_does(cx: &mut TestAppContext) {
    let daemon = with_openrouter();
    let window = start_in_app(cx, daemon.clone(), SETTINGS);
    emptied(cx, window);
    for selector in ["empty-new-agent", "empty-new-codex", "empty-new-deepseek", "empty-new-terminal"] {
        assert!(has(cx, window, selector), "{selector}");
    }
    let (codex, deepseek) = {
        let mut vcx = VisualTestContext::from_window(window, cx);
        (center(&mut vcx, "empty-new-codex"), center(&mut vcx, "empty-new-deepseek"))
    };
    assert!(deepseek.y > codex.y, "after Codex");
    press(cx, window, "empty-new-deepseek");
    let asked: Vec<(String, Vec<String>)> =
        openrouter_spawns(&daemon).into_iter().map(|(_, model, _, flags)| (model, flags)).collect();
    assert_eq!(
        asked,
        [("~deepseek/deepseek-flash-latest".to_string(), vec!["--dangerously-skip-permissions".to_string()])],
        "the first model, the Claude Code line's flags"
    );

    emptied_again(cx, window);
    let hide = molf_settings::Edit::set(&["agent", "plus_hidden"], ["codex", "deepseek"]);
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.edit_settings(vec![hide], cx)));
    cx.run_until_parked();
    assert!(has(cx, window, "empty-new-agent") && has(cx, window, "empty-new-terminal"));
    assert!(!has(cx, window, "empty-new-codex") && !has(cx, window, "empty-new-deepseek"), "left out");
    let typed = submitted(&daemon).len();
    cx.simulate_keystrokes(window, "ctrl-alt-shift-t");
    cx.run_until_parked();
    assert_eq!(submitted(&daemon).len(), typed + 1, "Codex's key still starts it");
    assert_eq!(submitted(&daemon).last().map(|(_, text)| text.as_str()), Some(CODEX));
}

/// The window emptied once more: the session the island just started
/// hidden too.
fn emptied_again(cx: &mut TestAppContext, window: AnyWindowHandle) {
    let front = cx.update(|cx| {
        let shell = shell::shell(cx).read(cx);
        shell.model().selected_session(shell.model().windows()[0].id)
    });
    let front = front.expect("the session the island started is in front").id;
    pin(cx, front);
    cx.simulate_keystrokes(window, "ctrl-shift-w");
    cx.run_until_parked();
    assert!(has(cx, window, "island-empty"));
}

/// D460: the island's DeepSeek is its host's: an empty window opens on the
/// other host, and the key of this machine's daemon does not bring it
/// there; devbox's own key, connected as its settings page would, does,
/// and the session is asked of devbox.
#[gpui_kit::test]
fn the_island_s_deepseek_needs_the_key_of_its_own_host(cx: &mut TestAppContext) {
    let local = with_openrouter();
    // Without workspaces the window stands in no project, not even this
    // machine's "Other", and emptied it opens where the work is: devbox.
    let settings = r#"{ "hosts": ["devbox"], "sidebar": { "workspaces": "off" } }"#;
    launch_with_settings(cx, local.clone(), Some(settings));
    let devbox = Others::get(cx, "devbox");
    *devbox.0.machine.borrow_mut() = Some(crate::gui::host::driver::unknown("devbox"));
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_host(1, false, cx)));
    cx.run_until_parked();
    let window = cx.windows()[0];
    emptied(cx, window);
    assert!(has(cx, window, "empty-new-terminal"));
    assert!(!has(cx, window, "empty-new-deepseek"), "this machine's key, devbox's island");

    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, _| {
            shell.connect_integration(1, molf_proto::OPENROUTER, molf_proto::Secret::new(KEY), None, |_, _, _| {})
        })
    });
    cx.run_until_parked();
    assert!(has(cx, window, "empty-new-deepseek"), "devbox's own key");
    press(cx, window, "empty-new-deepseek");
    let asked =
        devbox.0.calls.borrow().iter().any(
            |call| matches!(call, Call::SpawnOpenRouter { model, .. } if model == "~deepseek/deepseek-flash-latest"),
        );
    assert!(asked, "the first model, asked of devbox's daemon");
    assert!(openrouter_spawns(&local).is_empty(), "nothing of this machine's");
}
