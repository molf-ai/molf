//! The keymap at the level of data (C6–C10): what is loaded and what is
//! reported. No GPUI here.

use std::{fs, time::Instant};

use molf_keymap::{Binding, COMMANDS, Keymap, Loaded, Source, USER_FILE, command, load, schema};
use molf_platform::Platform;
use molf_settings::{
    Content,
    problem::{ArgumentError, ContextError, KeystrokeError, Place, ProblemKind},
};
use serde_json::{Value, json};

fn user(text: &str) -> Loaded {
    load(Platform::Linux, Some(text))
}

fn find<'a>(loaded: &'a Loaded, source: Source, command: &str) -> &'a Binding {
    loaded
        .bindings
        .iter()
        .find(|binding| binding.source == source && binding.command.as_deref() == Some(command))
        .unwrap_or_else(|| panic!("no {command} from {source:?}"))
}

// --- what ships (K7, K8, K9) ------------------------------------------------

#[test]
fn both_platforms_load_clean_on_one_machine() {
    for platform in Platform::ALL {
        let loaded = load(platform, None);
        assert_eq!(loaded.problems, [], "{platform:?}: nothing wrong, nothing bound twice");
        for binding in &loaded.bindings {
            let name = binding.command.as_deref().expect("defaults unbind nothing");
            assert!(command(name).is_some(), "{name}");
            assert_ne!(binding.source, Source::User);
        }
    }

    let macos = load(Platform::MacOs, None);
    assert!(macos.bindings.iter().any(|binding| binding.keystrokes == "cmd-t"));
    assert!(!macos.bindings.iter().any(|binding| binding.keystrokes == "ctrl-shift-t"));
    // The platform is the one asked for, not the machine's (C7).
    assert_eq!(find(&macos, Source::Platform, "terminal::Copy").keystrokes, "cmd-c");
    let linux = load(Platform::Linux, None);
    assert_eq!(find(&linux, Source::Platform, "terminal::Copy").keystrokes, "ctrl-shift-c");
}

/// One row of a table in the spec: context, key, command, argument.
type Row = (Option<&'static str>, &'static str, &'static str, Option<Value>);

fn rows(loaded: &Loaded, source: Source) -> Vec<(Option<String>, String, String, Option<Value>)> {
    let mut rows: Vec<_> = loaded
        .bindings
        .iter()
        .filter(|binding| binding.source == source)
        .map(|binding| {
            (binding.context.clone(), binding.written.clone(), binding.command.clone().unwrap(), binding.args.clone())
        })
        .collect();
    rows.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    rows
}

fn expect(table: Vec<Row>) -> Vec<(Option<String>, String, String, Option<Value>)> {
    let mut rows: Vec<_> = table
        .into_iter()
        .map(|(context, key, command, args)| (context.map(str::to_string), key.to_string(), command.to_string(), args))
        .collect();
    rows.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    rows
}

#[test]
fn the_common_layer_is_this_table() {
    let send = |key: &str| Some(json!(key));
    let table: Vec<Row> = vec![
        (Some("Dragging"), "escape", "workspace::CancelDrag", None),
        (Some("Terminal"), "tab", "terminal::SendKeystroke", send("tab")),
        (Some("Terminal"), "shift-tab", "terminal::SendKeystroke", send("shift-tab")),
        (Some("Terminal"), "ctrl-c", "terminal::SendKeystroke", send("ctrl-c")),
        (Some("Terminal"), "shift-pageup", "terminal::ScrollPageUp", None),
        (Some("Terminal"), "shift-pagedown", "terminal::ScrollPageDown", None),
        (Some("Terminal"), "shift-home", "terminal::ScrollToTop", None),
        (Some("Terminal"), "shift-end", "terminal::ScrollToBottom", None),
        (Some("Terminal"), "ctrl-q", "voice::Dictate", None),
        (Some("Terminal && dictating"), "escape", "voice::Cancel", None),
        (Some("SearchBar"), "enter", "terminal::FindNext", None),
        (Some("SearchBar"), "shift-enter", "terminal::FindPrevious", None),
        (Some("SearchBar"), "escape", "terminal::CloseSearch", None),
        (Some("SessionList"), "up", "sessions::SelectPrevious", None),
        (Some("SessionList"), "down", "sessions::SelectNext", None),
        (Some("SessionList"), "enter", "sessions::Show", None),
        (Some("SessionList"), "f2", "sessions::Rename", None),
        (Some("SessionList"), "delete", "sessions::Stop", None),
        (Some("SessionList"), "escape", "sessions::LeaveList", None),
        (Some("SessionSwitcher"), "secondary-enter", "switcher::ShowHere", None),
    ];
    for platform in Platform::ALL {
        assert_eq!(rows(&load(platform, None), Source::Default), expect(table.clone()));
    }
}

/// W11 and C8, the Linux column.
#[test]
fn the_linux_layer_is_table_w11() {
    let dir = |dir: &str| Some(json!({ "dir": dir }));
    let mut table: Vec<Row> = vec![
        (None, "ctrl-shift-t", "workspace::NewTerminal", None),
        (None, "ctrl-shift-w", "workspace::CloseTab", None),
        (None, "ctrl-shift-d", "workspace::SplitRight", None),
        (None, "ctrl-shift-e", "workspace::SplitDown", None),
        (None, "ctrl-shift-n", "workspace::DetachTab", None),
        (None, "ctrl-alt-t", "workspace::NewAgent", None),
        (None, "ctrl-shift-alt-t", "workspace::NewCodex", None),
        (None, "ctrl-alt-n", "workspace::NewWorktree", None),
        (None, "ctrl-pageup", "workspace::PreviousTab", None),
        (None, "ctrl-pagedown", "workspace::NextTab", None),
        (None, "ctrl-shift-pageup", "workspace::MoveTabLeft", None),
        (None, "ctrl-shift-pagedown", "workspace::MoveTabRight", None),
        (None, "ctrl-alt-pageup", "workspace::PreviousProject", None),
        (None, "ctrl-alt-pagedown", "workspace::NextProject", None),
        (None, "ctrl-shift-up", "workspace::FocusPane", dir("up")),
        (None, "ctrl-shift-down", "workspace::FocusPane", dir("down")),
        (None, "ctrl-shift-left", "workspace::FocusPane", dir("left")),
        (None, "ctrl-shift-right", "workspace::FocusPane", dir("right")),
        (None, "ctrl-shift-alt-up", "workspace::MoveTabToPane", dir("up")),
        (None, "ctrl-shift-alt-down", "workspace::MoveTabToPane", dir("down")),
        (None, "ctrl-shift-alt-left", "workspace::MoveTabToPane", dir("left")),
        (None, "ctrl-shift-alt-right", "workspace::MoveTabToPane", dir("right")),
        (None, "ctrl-shift-p", "workspace::CommandPalette", None),
        (None, "ctrl-k ctrl-t", "appearance::BrowseThemes", None),
        (None, "ctrl-shift-space", "workspace::SwitchSession", None),
        (None, "ctrl-shift-b", "workspace::FocusSidebar", None),
        (None, "ctrl-shift-g", "workspace::ToggleChanges", None),
        (None, "ctrl-shift-l", "terminal::ToggleCompose", None),
        (None, "ctrl-shift-j", "terminal::ToggleChat", None),
        (None, "ctrl-,", "settings::Open", None),
        (None, "ctrl-shift-q", "workspace::Quit", None),
        (None, "ctrl-=", "appearance::ZoomIn", None),
        (None, "ctrl-+", "appearance::ZoomIn", None),
        (None, "ctrl--", "appearance::ZoomOut", None),
        (None, "ctrl-0", "appearance::ResetZoom", None),
        (Some("Terminal"), "ctrl-shift-c", "terminal::Copy", None),
        (Some("Terminal"), "ctrl-shift-v", "terminal::Paste", None),
        (Some("Terminal"), "ctrl-shift-f", "terminal::Find", None),
        (Some("SearchBar"), "ctrl-shift-f", "terminal::Find", None),
    ];
    for (index, key) in
        ["alt-1", "alt-2", "alt-3", "alt-4", "alt-5", "alt-6", "alt-7", "alt-8", "alt-9"].into_iter().enumerate()
    {
        table.push((None, key, "workspace::ActivateTab", Some(json!(index + 1))));
    }
    for (index, key) in ["ctrl-1", "ctrl-2", "ctrl-3", "ctrl-4", "ctrl-5"].into_iter().enumerate() {
        table.push((None, key, "sessions::ShowNth", Some(json!(index + 1))));
    }
    assert_eq!(rows(&load(Platform::Linux, None), Source::Platform), expect(table));
}

/// W11 and C8, the macOS column.
#[test]
fn the_macos_layer_is_table_w11() {
    let dir = |dir: &str| Some(json!({ "dir": dir }));
    let mut table: Vec<Row> = vec![
        (None, "cmd-t", "workspace::NewTerminal", None),
        (None, "cmd-alt-t", "workspace::NewAgent", None),
        (None, "cmd-alt-shift-t", "workspace::NewCodex", None),
        (None, "cmd-n", "workspace::NewWorktree", None),
        (None, "cmd-,", "settings::Open", None),
        (None, "cmd-w", "workspace::CloseTab", None),
        (None, "cmd-d", "workspace::SplitRight", None),
        (None, "cmd-shift-d", "workspace::SplitDown", None),
        (None, "cmd-shift-n", "workspace::DetachTab", None),
        (None, "cmd-shift-[", "workspace::PreviousTab", None),
        (None, "cmd-shift-]", "workspace::NextTab", None),
        (None, "cmd-shift-left", "workspace::MoveTabLeft", None),
        (None, "cmd-shift-right", "workspace::MoveTabRight", None),
        (None, "cmd-shift-up", "workspace::PreviousProject", None),
        (None, "cmd-shift-down", "workspace::NextProject", None),
        (None, "cmd-alt-up", "workspace::FocusPane", dir("up")),
        (None, "cmd-alt-down", "workspace::FocusPane", dir("down")),
        (None, "cmd-alt-left", "workspace::FocusPane", dir("left")),
        (None, "cmd-alt-right", "workspace::FocusPane", dir("right")),
        (None, "cmd-alt-shift-up", "workspace::MoveTabToPane", dir("up")),
        (None, "cmd-alt-shift-down", "workspace::MoveTabToPane", dir("down")),
        (None, "cmd-alt-shift-left", "workspace::MoveTabToPane", dir("left")),
        (None, "cmd-alt-shift-right", "workspace::MoveTabToPane", dir("right")),
        (None, "cmd-shift-p", "workspace::CommandPalette", None),
        (None, "cmd-k cmd-t", "appearance::BrowseThemes", None),
        (None, "cmd-p", "workspace::SwitchSession", None),
        (None, "cmd-b", "workspace::FocusSidebar", None),
        (None, "cmd-shift-g", "workspace::ToggleChanges", None),
        (None, "cmd-l", "terminal::ToggleCompose", None),
        (None, "cmd-shift-j", "terminal::ToggleChat", None),
        (None, "cmd-q", "workspace::Quit", None),
        (None, "cmd-=", "appearance::ZoomIn", None),
        (None, "cmd-+", "appearance::ZoomIn", None),
        (None, "cmd--", "appearance::ZoomOut", None),
        (None, "cmd-0", "appearance::ResetZoom", None),
        (Some("Terminal"), "cmd-c", "terminal::Copy", None),
        (Some("Terminal"), "cmd-v", "terminal::Paste", None),
        (Some("Terminal"), "cmd-f", "terminal::Find", None),
        (Some("SearchBar"), "cmd-f", "terminal::Find", None),
    ];
    for (index, key) in
        ["cmd-1", "cmd-2", "cmd-3", "cmd-4", "cmd-5", "cmd-6", "cmd-7", "cmd-8", "cmd-9"].into_iter().enumerate()
    {
        table.push((None, key, "workspace::ActivateTab", Some(json!(index + 1))));
    }
    assert_eq!(rows(&load(Platform::MacOs, None), Source::Platform), expect(table));
}

/// D319: the new agent and the new worktree sit on Orca's keys, and each
/// of those keystrokes means only that, in every context of every layer —
/// "New window" (cmd-n elsewhere) has no key here, and DetachTab keeps
/// cmd-shift-n / ctrl-shift-n. D445: Codex is the agent's key with shift,
/// and only that too.
#[test]
fn the_agent_and_worktree_keys_are_orca_s_and_nobody_else_s() {
    let expected = [
        (Platform::MacOs, "cmd-alt-t", "cmd-alt-shift-t", "cmd-n"),
        (Platform::Linux, "ctrl-alt-t", "ctrl-shift-alt-t", "ctrl-alt-n"),
        (Platform::Windows, "ctrl-alt-t", "ctrl-shift-alt-t", "ctrl-alt-n"),
    ];
    for (platform, agent, codex, worktree) in expected {
        let loaded = load(platform, None);
        for (key, command) in
            [(agent, "workspace::NewAgent"), (codex, "workspace::NewCodex"), (worktree, "workspace::NewWorktree")]
        {
            let bound: Vec<&str> = loaded
                .bindings
                .iter()
                .filter(|binding| binding.written == key)
                .filter_map(|binding| binding.command.as_deref())
                .collect();
            assert_eq!(bound, [command], "{platform:?} {key}");
        }
        assert!(
            !loaded.bindings.iter().any(|b| b.command.as_deref() == Some("workspace::NewWindow")),
            "{platform:?}: New window stays without a key"
        );
        let detach = if platform == Platform::MacOs { "cmd-shift-n" } else { "ctrl-shift-n" };
        assert_eq!(find(&loaded, Source::Platform, "workspace::DetachTab").written, detach);
    }
}

#[test]
fn commands_without_a_default_key_have_none() {
    let loaded = load(Platform::Linux, None);
    for name in [
        "workspace::QuitAndStopSessions",
        "workspace::MoveTabToWindow",
        "workspace::ToggleSidebar",
        "workspace::SwitchProject",
        "settings::OpenFile",
        "keymap::OpenFile",
        "daemon::OpenFile",
    ] {
        assert!(!loaded.bindings.iter().any(|binding| binding.command.as_deref() == Some(name)), "{name}");
        assert!(command(name).unwrap().palette, "{name} is reached from the palette");
    }
}

#[test]
fn a_reload_costs_nothing_worth_avoiding() {
    let text = r#"{ "bindings": [ { "bindings": { "ctrl-shift-x": "workspace::SplitRight" } } ] }"#;
    let started = Instant::now();
    for _ in 0..100 {
        std::hint::black_box(load(Platform::Linux, Some(text)));
    }
    let each = started.elapsed() / 100;
    println!("one load of all layers: {each:?}");
    // A bound for a debug build on a busy machine; the point is "re-read
    // everything on every change" needs no cleverness, not a benchmark.
    assert!(each.as_millis() < 50, "{each:?}");
}

// --- K1, K4: the person's file ------------------------------------------------

#[test]
fn a_typo_in_a_command_and_in_a_key_are_two_problems_and_nothing_else_breaks() {
    let loaded = user(
        r#"{
  "$schema": "./schemas/keymap.json",
  "bindings": [
    {
      "bindings": {
        "ctrl-shift-x": "workspace::SplitRigth",
        "not-a-key": "workspace::SplitDown",
        "ctrl-shift-y": "workspace::SplitDown"
      }
    }
  ]
}"#,
    );
    assert_eq!(loaded.problems.len(), 2, "{:?}", loaded.problems);

    let unknown = &loaded.problems[0];
    assert_eq!(unknown.file, USER_FILE);
    assert_eq!(unknown.place, Some(Place { line: 6, column: 25 }));
    assert_eq!(
        unknown.kind,
        ProblemKind::UnknownCommand {
            name: "workspace::SplitRigth".to_string(),
            near: Some("workspace::SplitRight".to_string())
        }
    );

    let key = &loaded.problems[1];
    assert_eq!(key.place, Some(Place { line: 7, column: 9 }));
    assert_eq!(
        key.kind,
        ProblemKind::BadKeystroke {
            written: "not-a-key".to_string(),
            error: KeystrokeError::NotAModifier { modifier: "not".to_string() }
        }
    );

    let good = find(&loaded, Source::User, "workspace::SplitDown");
    assert_eq!(good.keystrokes, "ctrl-shift-y");
    assert!(loaded.bindings.iter().any(|binding| binding.source == Source::Platform));
}

#[test]
fn the_research_format_is_not_a_keymap() {
    let loaded = user(r#"[ { "bindings": { "ctrl-shift-x": "workspace::SplitRight" } } ]"#);
    assert_eq!(loaded.problems.len(), 1);
    assert_eq!(loaded.problems[0].kind, ProblemKind::NotAnObject);
    assert!(!loaded.bindings.iter().any(|binding| binding.source == Source::User));
}

#[test]
fn a_broken_file_is_one_problem_with_a_place() {
    let loaded = user("{ \"bindings\": [\n  { \"bindings\": { \"ctrl-shift-x\": ");
    assert_eq!(loaded.problems.len(), 1);
    assert!(matches!(loaded.problems[0].kind, ProblemKind::Syntax { .. }));
    assert!(loaded.problems[0].place.unwrap().line >= 2);
    assert!(loaded.bindings.iter().all(|binding| binding.source != Source::User));
}

#[test]
fn a_wrong_shape_is_named_and_not_a_syntax_error() {
    let loaded = user(r#"{ "bindings": 5, "extra": true }"#);
    let kinds: Vec<_> = loaded.problems.iter().map(|problem| &problem.kind).collect();
    assert_eq!(
        kinds,
        [&ProblemKind::SectionsNotAnArray, &ProblemKind::UnknownKeymapField { field: "extra".to_string() }]
    );
}

#[test]
fn arguments_are_checked_where_they_are_written() {
    let loaded = user(
        r#"{ "bindings": [ { "bindings": {
  "alt-1": ["workspace::ActivateTab", "one"],
  "alt-2": "workspace::ActivateTab",
  "ctrl-shift-h": ["workspace::FocusPane", { "dir": "west" }],
  "ctrl-shift-l": ["workspace::FocusPane", { "dir": "right" }],
  "ctrl-shift-k": ["terminal::Copy", 1],
  "ctrl-shift-u": ["terminal::SendKeystroke", "ctrl-shfit-u"],
  "ctrl-shift-i": 5
} } ] }"#,
    );
    let argument =
        |command: &str, error: ArgumentError| ProblemKind::BadArgument { command: command.to_string(), error };
    let kinds: Vec<_> =
        loaded.problems.iter().map(|problem| (problem.place.unwrap().line, problem.kind.clone())).collect();
    assert_eq!(
        kinds,
        [
            (2, argument("workspace::ActivateTab", ArgumentError::NotANumber { field: None })),
            (
                3,
                argument(
                    "workspace::ActivateTab",
                    ArgumentError::Missing { example: "[\"workspace::ActivateTab\", 1]".to_string() }
                )
            ),
            (
                4,
                argument(
                    "workspace::FocusPane",
                    ArgumentError::NotAChoice {
                        field: Some("dir".to_string()),
                        choices: "\"up\", \"down\", \"left\", \"right\"".to_string()
                    }
                )
            ),
            (6, argument("terminal::Copy", ArgumentError::Unexpected)),
            (
                7,
                ProblemKind::BadKeystroke {
                    written: "ctrl-shfit-u".to_string(),
                    error: KeystrokeError::NotAModifier { modifier: "shfit".to_string() }
                }
            ),
            (8, ProblemKind::BadBinding),
        ]
    );
    let kept = find(&loaded, Source::User, "workspace::FocusPane");
    assert_eq!(kept.args, Some(json!({ "dir": "right" })));
}

#[test]
fn a_misspelt_context_is_said_and_an_unreadable_one_drops_its_section() {
    let loaded = user(
        r#"{ "bindings": [
  { "context": "Termnal", "bindings": { "ctrl-shift-x": "terminal::Copy" } },
  { "context": "Terminal &&", "bindings": { "ctrl-shift-y": "terminal::Paste" } },
  { "context": "Input && os == linux", "bindings": { "ctrl-shift-z": "terminal::Find" } }
] }"#,
    );
    assert_eq!(loaded.problems.len(), 2, "{:?}", loaded.problems);
    assert_eq!(
        loaded.problems[0].kind,
        ProblemKind::UnknownContext { name: "Termnal".to_string(), near: "Terminal".to_string() }
    );
    assert_eq!(
        (&loaded.problems[1].kind, loaded.problems[1].place.unwrap().line),
        (&ProblemKind::BadContext { error: ContextError::Truncated }, 3)
    );
    assert!(!loaded.bindings.iter().any(|binding| binding.keystrokes == "ctrl-shift-y"));
    assert!(loaded.bindings.iter().any(|binding| binding.keystrokes == "ctrl-shift-z"));
}

// --- K2, K13: layers and conflicts ------------------------------------------

#[test]
fn a_row_of_the_person_over_a_shipped_one_is_not_a_problem() {
    // An override is what the layer is for.
    let loaded = user(r#"{ "bindings": [ { "bindings": { "shift-ctrl-d": "workspace::SplitDown" } } ] }"#);
    assert_eq!(loaded.problems, []);
    let mine = find(&loaded, Source::User, "workspace::SplitDown");
    assert_eq!(mine.keystrokes, "ctrl-shift-d");

    let loaded = user(r#"{ "bindings": [ { "bindings": { "ctrl-shift-b": null } } ] }"#);
    assert_eq!(loaded.problems, []);
}

#[test]
fn one_key_twice_in_the_persons_file_is_a_problem_and_the_later_row_wins() {
    let loaded = user(
        r#"{ "bindings": [
  { "bindings": { "ctrl-shift-x": "workspace::SplitRight" } },
  { "bindings": { "ctrl-shift-x": "workspace::SplitDown" } }
] }"#,
    );
    assert_eq!(loaded.problems.len(), 1);
    let problem = &loaded.problems[0];
    assert_eq!(problem.file, USER_FILE);
    assert_eq!(problem.place.unwrap().line, 3);
    assert_eq!(
        problem.kind,
        ProblemKind::BoundTwice {
            keystrokes: "ctrl-shift-x".to_string(),
            winner: "workspace::SplitDown".to_string(),
            loser: "workspace::SplitRight".to_string()
        }
    );
}

#[test]
fn what_the_person_took_away_or_put_elsewhere_is_not_bound_twice() {
    // Unbound first, then given to something else: the person said both.
    let loaded = user(
        r#"{ "bindings": [
  { "bindings": { "ctrl-shift-x": "workspace::SplitRight" } },
  { "bindings": { "ctrl-shift-x": null } },
  { "bindings": { "ctrl-shift-x": "workspace::SplitDown" } }
] }"#,
    );
    assert_eq!(loaded.problems, []);

    // Different contexts do not compete; whitespace does not make a context.
    let loaded = user(
        r#"{ "bindings": [
  { "context": "Terminal", "bindings": { "ctrl-shift-x": "workspace::SplitRight" } },
  { "bindings": { "ctrl-shift-x": "workspace::SplitDown" } },
  { "context": "Terminal && SearchBar", "bindings": { "ctrl-shift-y": "workspace::SplitRight" } },
  { "context": "Terminal&&SearchBar", "bindings": { "ctrl-shift-y": "workspace::SplitDown" } }
] }"#,
    );
    let twice: Vec<_> = loaded.problems.iter().map(|problem| problem.place.unwrap().line).collect();
    assert_eq!(twice, [5]);
}

#[test]
fn a_deeper_context_winning_is_the_design_not_a_conflict() {
    // Acceptance 2 at the level of data: the key is given back to the pty in
    // the terminal, and stays the application's everywhere else.
    let loaded = user(
        r#"{ "bindings": [
  { "context": "Terminal", "bindings": { "ctrl-shift-t": ["terminal::SendKeystroke", "ctrl-shift-t"] } }
] }"#,
    );
    assert_eq!(loaded.problems, []);
    let sent = find(&loaded, Source::User, "terminal::SendKeystroke");
    assert_eq!(sent.args, Some(json!("ctrl-shift-t")));

    // Removing the row is all it takes to get the default back (K3).
    assert!(
        !load(Platform::Linux, Some(r#"{ "bindings": [] }"#))
            .bindings
            .iter()
            .any(|binding| binding.source == Source::User)
    );
}

// --- S6: the schema ---------------------------------------------------------

#[test]
fn the_schema_lists_every_command() {
    let schema = schema::keymap_schema();
    assert_eq!(schema["type"], "object", "K1: an object, so `$schema` has somewhere to live");
    assert!(schema["properties"]["$schema"].is_object());
    assert_eq!(schema["properties"]["bindings"]["type"], "array");

    let text = schema.to_string();
    for spec in COMMANDS {
        assert!(text.contains(&format!("\"{}\"", spec.id)), "{} is not in the schema", spec.id);
    }
    assert!(text.contains(r#""enum":["up","down","left","right"]"#), "{text}");

    let temp = tempfile::tempdir().unwrap();
    assert!(schema::write(temp.path()).unwrap());
    assert!(!schema::write(temp.path()).unwrap(), "unchanged content is not rewritten");
    assert!(temp.path().join("keymap.json").exists());
}

/// C3, C4: a file half way through an edit keeps the last keys that loaded;
/// deleting the file goes back to the defaults.
#[test]
fn a_file_being_typed_in_keeps_the_last_valid_keys() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("keymap.json");
    let valid = r#"{ "bindings": [ { "context": "Terminal", "bindings": { "ctrl-shift-t": ["terminal::SendKeystroke", "ctrl-shift-t"] } } ] }"#;
    fs::write(&path, valid).unwrap();
    let mut keymap = Keymap::open(&path, Platform::Linux);
    let given_back = |keymap: &Keymap| {
        keymap
            .loaded()
            .bindings
            .iter()
            .any(|b| b.keystrokes == "ctrl-shift-t" && b.command.as_deref() == Some("terminal::SendKeystroke"))
    };
    assert!(given_back(&keymap));

    fs::write(&path, r#"{ "bindings": [ { "context": "Terminal", "bindings": { "ctrl-shift-t": "#).unwrap();
    assert!(keymap.reload());
    assert!(given_back(&keymap), "the last valid file stays bound");
    assert!(
        keymap.loaded().problems.iter().any(|p| p.file == USER_FILE && matches!(p.kind, ProblemKind::Syntax { .. }))
    );

    // Unreadable is the same: the last valid keys stay, and it says why.
    assert!(keymap.ingest(Content::Unreadable("denied".to_string())));
    assert!(given_back(&keymap));
    assert!(keymap.loaded().problems.iter().any(|p| matches!(p.kind, ProblemKind::Read { .. })));

    fs::remove_file(&path).unwrap();
    assert!(keymap.reload());
    assert!(!given_back(&keymap), "no file is the defaults");
    assert!(keymap.loaded().problems.is_empty());
}
