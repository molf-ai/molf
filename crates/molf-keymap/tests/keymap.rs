//! The keymap at the level of data (C6–C10): what is loaded and what is
//! reported. No GPUI here.

use std::{fs, time::Instant};

use molf_keymap::{
    Binding, ConflictKind, Keymap, Loaded, Platform, ProblemKind, Source,
    Status, USER_FILE, load, registry, schema,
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
        assert_eq!(loaded.problems, [], "{platform:?}");
        assert_eq!(
            loaded.conflicts,
            [],
            "{platform:?}: defaults collide with defaults"
        );
        assert!(
            loaded
                .bindings
                .iter()
                .all(|binding| binding.status == Status::Active)
        );
        for binding in &loaded.bindings {
            let command = binding.command.as_deref().expect("defaults unbind nothing");
            assert!(registry::command(command).is_some(), "{command}");
            assert!(binding.source.is_shipped());
        }
    }

    let macos = load(Platform::MacOs, None);
    assert!(
        macos
            .bindings
            .iter()
            .any(|binding| binding.keystrokes == "cmd-t")
    );
    assert!(
        !macos
            .bindings
            .iter()
            .any(|binding| binding.keystrokes == "ctrl-shift-t")
    );
    // The platform is the one asked for, not the machine's (C7).
    assert_eq!(find(&macos, Source::Platform, "terminal::Copy").keystrokes, "cmd-c");
    let linux = load(Platform::Linux, None);
    assert_eq!(find(&linux, Source::Platform, "terminal::Copy").keystrokes, "ctrl-shift-c");
}

/// One row of a table in the spec: context, key, command, argument.
type Row = (
    Option<&'static str>,
    &'static str,
    &'static str,
    Option<Value>,
);

fn rows(loaded: &Loaded, source: Source) -> Vec<(Option<String>, String, String, Option<Value>)> {
    let mut rows: Vec<_> = loaded
        .bindings
        .iter()
        .filter(|binding| binding.source == source)
        .map(|binding| {
            (
                binding.context.clone(),
                binding.written.clone(),
                binding.command.clone().unwrap(),
                binding.args.clone(),
            )
        })
        .collect();
    rows.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    rows
}

fn expect(table: Vec<Row>) -> Vec<(Option<String>, String, String, Option<Value>)> {
    let mut rows: Vec<_> = table
        .into_iter()
        .map(|(context, key, command, args)| {
            (
                context.map(str::to_string),
                key.to_string(),
                command.to_string(),
                args,
            )
        })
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
        (Some("SearchBar"), "enter", "terminal::FindNext", None),
        (Some("SearchBar"), "shift-enter", "terminal::FindPrevious", None),
        (Some("SearchBar"), "escape", "terminal::CloseSearch", None),
        (Some("SessionList"), "up", "sessions::SelectPrevious", None),
        (Some("SessionList"), "down", "sessions::SelectNext", None),
        (Some("SessionList"), "enter", "sessions::Show", None),
        (Some("SessionList"), "f2", "sessions::Rename", None),
        (Some("SessionList"), "delete", "sessions::Stop", None),
        (Some("SessionList"), "escape", "sessions::LeaveList", None),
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
        (None, "ctrl-pageup", "workspace::PreviousTab", None),
        (None, "ctrl-pagedown", "workspace::NextTab", None),
        (None, "ctrl-shift-pageup", "workspace::MoveTabLeft", None),
        (None, "ctrl-shift-pagedown", "workspace::MoveTabRight", None),
        (None, "ctrl-shift-up", "workspace::FocusPane", dir("up")),
        (None, "ctrl-shift-down", "workspace::FocusPane", dir("down")),
        (None, "ctrl-shift-left", "workspace::FocusPane", dir("left")),
        (None, "ctrl-shift-right", "workspace::FocusPane", dir("right")),
        (None, "ctrl-shift-alt-up", "workspace::MoveTabToPane", dir("up")),
        (None, "ctrl-shift-alt-down", "workspace::MoveTabToPane", dir("down")),
        (None, "ctrl-shift-alt-left", "workspace::MoveTabToPane", dir("left")),
        (None, "ctrl-shift-alt-right", "workspace::MoveTabToPane", dir("right")),
        (None, "ctrl-shift-p", "workspace::CommandPalette", None),
        (None, "ctrl-shift-space", "workspace::SwitchSession", None),
        (None, "ctrl-shift-b", "workspace::FocusSidebar", None),
        (None, "ctrl-shift-q", "workspace::Quit", None),
        (Some("Terminal"), "ctrl-shift-c", "terminal::Copy", None),
        (Some("Terminal"), "ctrl-shift-v", "terminal::Paste", None),
        (Some("Terminal"), "ctrl-shift-f", "terminal::Find", None),
        (Some("SearchBar"), "ctrl-shift-f", "terminal::Find", None),
    ];
    for (index, key) in ["alt-1", "alt-2", "alt-3", "alt-4", "alt-5", "alt-6", "alt-7", "alt-8", "alt-9"].into_iter().enumerate() {
        table.push((None, key, "workspace::ActivateTab", Some(json!(index + 1))));
    }
    assert_eq!(rows(&load(Platform::Linux, None), Source::Platform), expect(table));
}

/// W11 and C8, the macOS column.
#[test]
fn the_macos_layer_is_table_w11() {
    let dir = |dir: &str| Some(json!({ "dir": dir }));
    let mut table: Vec<Row> = vec![
        (None, "cmd-t", "workspace::NewTerminal", None),
        (None, "cmd-w", "workspace::CloseTab", None),
        (None, "cmd-d", "workspace::SplitRight", None),
        (None, "cmd-shift-d", "workspace::SplitDown", None),
        (None, "cmd-shift-n", "workspace::DetachTab", None),
        (None, "cmd-shift-[", "workspace::PreviousTab", None),
        (None, "cmd-shift-]", "workspace::NextTab", None),
        (None, "cmd-shift-left", "workspace::MoveTabLeft", None),
        (None, "cmd-shift-right", "workspace::MoveTabRight", None),
        (None, "cmd-alt-up", "workspace::FocusPane", dir("up")),
        (None, "cmd-alt-down", "workspace::FocusPane", dir("down")),
        (None, "cmd-alt-left", "workspace::FocusPane", dir("left")),
        (None, "cmd-alt-right", "workspace::FocusPane", dir("right")),
        (None, "cmd-alt-shift-up", "workspace::MoveTabToPane", dir("up")),
        (None, "cmd-alt-shift-down", "workspace::MoveTabToPane", dir("down")),
        (None, "cmd-alt-shift-left", "workspace::MoveTabToPane", dir("left")),
        (None, "cmd-alt-shift-right", "workspace::MoveTabToPane", dir("right")),
        (None, "cmd-shift-p", "workspace::CommandPalette", None),
        (None, "cmd-p", "workspace::SwitchSession", None),
        (None, "cmd-b", "workspace::FocusSidebar", None),
        (None, "cmd-q", "workspace::Quit", None),
        (Some("Terminal"), "cmd-c", "terminal::Copy", None),
        (Some("Terminal"), "cmd-v", "terminal::Paste", None),
        (Some("Terminal"), "cmd-f", "terminal::Find", None),
        (Some("SearchBar"), "cmd-f", "terminal::Find", None),
    ];
    for (index, key) in ["cmd-1", "cmd-2", "cmd-3", "cmd-4", "cmd-5", "cmd-6", "cmd-7", "cmd-8", "cmd-9"].into_iter().enumerate() {
        table.push((None, key, "workspace::ActivateTab", Some(json!(index + 1))));
    }
    assert_eq!(rows(&load(Platform::MacOs, None), Source::Platform), expect(table));
}

#[test]
fn commands_without_a_default_key_have_none() {
    let loaded = load(Platform::Linux, None);
    for command in [
        "workspace::QuitAndStopSessions",
        "workspace::MoveTabToWindow",
        "workspace::ToggleSidebar",
        "settings::OpenFile",
        "keymap::OpenFile",
        "daemon::OpenFile",
    ] {
        assert_eq!(loaded.keys_for(command, None).count(), 0, "{command}");
        assert!(
            registry::command(command).unwrap().palette,
            "{command} is reached from the palette"
        );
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

    let command = &loaded.problems[0];
    assert_eq!(
        (command.kind, command.file.as_str()),
        (ProblemKind::UnknownCommand, USER_FILE)
    );
    assert_eq!((command.line, command.column), (6, 25));
    assert!(
        command
            .message
            .contains("did you mean `workspace::SplitRight`?"),
        "{command}"
    );

    let key = &loaded.problems[1];
    assert_eq!(
        (key.kind, key.line, key.column),
        (ProblemKind::BadKeystroke, 7, 9)
    );
    assert!(key.message.contains("not-a-key"), "{key}");

    let good = find(&loaded, Source::User, "workspace::SplitDown");
    assert_eq!(
        (good.keystrokes.as_str(), good.status),
        ("ctrl-shift-y", Status::Active)
    );
    assert!(
        loaded
            .bindings
            .iter()
            .any(|binding| binding.source == Source::Platform)
    );
}

#[test]
fn the_research_format_is_not_a_keymap() {
    let loaded = user(r#"[ { "bindings": { "ctrl-shift-x": "workspace::SplitRight" } } ]"#);
    assert_eq!(loaded.problems.len(), 1);
    assert_eq!(loaded.problems[0].kind, ProblemKind::Syntax);
    assert!(
        loaded.problems[0].message.contains("\"bindings\""),
        "{}",
        loaded.problems[0]
    );
    assert!(
        !loaded
            .bindings
            .iter()
            .any(|binding| binding.source == Source::User)
    );
}

#[test]
fn a_broken_file_is_one_problem_with_a_place() {
    let loaded = user("{ \"bindings\": [\n  { \"bindings\": { \"ctrl-shift-x\": ");
    assert_eq!(loaded.problems.len(), 1);
    assert_eq!(loaded.problems[0].kind, ProblemKind::Syntax);
    assert!(loaded.problems[0].line >= 2);
    assert!(
        loaded
            .bindings
            .iter()
            .all(|binding| binding.source.is_shipped())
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
    let kinds: Vec<_> = loaded
        .problems
        .iter()
        .map(|problem| (problem.line, problem.kind))
        .collect();
    assert_eq!(
        kinds,
        [
            (2, ProblemKind::BadArguments),
            (3, ProblemKind::BadArguments),
            (4, ProblemKind::BadArguments),
            (6, ProblemKind::BadArguments),
            (7, ProblemKind::BadKeystroke),
            (8, ProblemKind::Shape),
        ]
    );
    assert!(
        loaded.problems[1]
            .message
            .contains("[\"workspace::ActivateTab\", 1]")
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
    assert!(
        loaded.problems[0]
            .message
            .contains("did you mean `Terminal`?")
    );
    assert_eq!(
        (loaded.problems[1].kind, loaded.problems[1].line),
        (ProblemKind::BadContext, 3)
    );
    assert!(
        !loaded
            .bindings
            .iter()
            .any(|binding| binding.keystrokes == "ctrl-shift-y")
    );
    assert!(
        loaded
            .bindings
            .iter()
            .any(|binding| binding.keystrokes == "ctrl-shift-z")
    );
}

// --- K2, K13: layers and conflicts ------------------------------------------

#[test]
fn the_persons_row_wins_and_the_command_that_lost_is_named() {
    let loaded =
        user(r#"{ "bindings": [ { "bindings": { "shift-ctrl-d": "workspace::SplitDown" } } ] }"#);

    assert_eq!(
        find(&loaded, Source::Platform, "workspace::SplitRight").status,
        Status::Overridden
    );
    let mine = find(&loaded, Source::User, "workspace::SplitDown");
    assert_eq!(
        (mine.keystrokes.as_str(), mine.status),
        ("ctrl-shift-d", Status::Active)
    );

    assert_eq!(loaded.problems, [], "an override is what the layer is for");
    assert_eq!(loaded.conflicts.len(), 1);
    let conflict = &loaded.conflicts[0];
    assert_eq!(conflict.kind, ConflictKind::Override);
    assert_eq!(
        loaded.bindings[conflict.winner].command.as_deref(),
        Some("workspace::SplitDown")
    );
    assert_eq!(
        loaded.bindings[conflict.losers[0]].command.as_deref(),
        Some("workspace::SplitRight")
    );

    // What the palette shows: the default `ctrl-shift-e` and the new key.
    let keys: Vec<_> = loaded
        .keys_for("workspace::SplitDown", None)
        .map(|b| b.keystrokes.as_str())
        .collect();
    assert_eq!(keys, ["ctrl-shift-d", "ctrl-shift-e"]);
    assert_eq!(loaded.keys_for("workspace::SplitRight", None).count(), 0);
}

#[test]
fn null_takes_a_key_away_and_that_is_not_a_conflict() {
    let loaded = user(r#"{ "bindings": [ { "bindings": { "ctrl-shift-b": null } } ] }"#);
    assert_eq!(
        find(&loaded, Source::Platform, "workspace::FocusSidebar").status,
        Status::Unbound
    );
    assert_eq!(loaded.conflicts, []);
    assert_eq!(loaded.problems, []);

    // Unbound first, then given to something else: the person said both.
    let loaded = user(
        r#"{ "bindings": [
  { "bindings": { "ctrl-shift-b": null } },
  { "bindings": { "ctrl-shift-b": "workspace::ToggleSidebar" } }
] }"#,
    );
    assert_eq!(loaded.conflicts, []);
    assert_eq!(loaded.keys_for("workspace::ToggleSidebar", None).count(), 1);
}

#[test]
fn one_key_twice_in_the_persons_file_is_a_problem_and_the_later_row_wins() {
    let loaded = user(
        r#"{ "bindings": [
  { "bindings": { "ctrl-shift-x": "workspace::SplitRight" } },
  { "bindings": { "ctrl-shift-x": "workspace::SplitDown" } }
] }"#,
    );
    assert_eq!(
        find(&loaded, Source::User, "workspace::SplitRight").status,
        Status::Overridden
    );
    assert_eq!(
        find(&loaded, Source::User, "workspace::SplitDown").status,
        Status::Active
    );

    assert_eq!(loaded.conflicts.len(), 1);
    assert_eq!(loaded.conflicts[0].kind, ConflictKind::SameSource);
    assert_eq!(loaded.problems.len(), 1);
    let problem = &loaded.problems[0];
    assert_eq!(
        (problem.kind, problem.file.as_str(), problem.line),
        (ProblemKind::Conflict, USER_FILE, 3)
    );
    assert!(
        problem
            .message
            .contains("`workspace::SplitDown` wins over `workspace::SplitRight`")
    );

    // The keymap window marks both rows.
    let winner = loaded.conflicts[0].winner;
    assert_eq!(loaded.conflicts_of(winner).count(), 1);
    assert_eq!(
        loaded.conflicts_of(loaded.conflicts[0].losers[0]).count(),
        1
    );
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
    assert_eq!(loaded.conflicts, []);
    assert_eq!(loaded.problems, []);
    assert_eq!(
        find(&loaded, Source::Platform, "workspace::NewTerminal").status,
        Status::Active
    );
    let sent = find(&loaded, Source::User, "terminal::SendKeystroke");
    assert_eq!(
        (sent.status, sent.args.clone()),
        (Status::Active, Some(json!("ctrl-shift-t")))
    );

    // Removing the row is all it takes to get the default back (K3).
    assert!(
        !load(Platform::Linux, Some(r#"{ "bindings": [] }"#))
            .bindings
            .iter()
            .any(|binding| binding.source == Source::User)
    );
}

#[test]
fn a_row_without_a_context_takes_the_key_everywhere() {
    // GPUI treats "no context" as the deepest there is, so this beats the
    // terminal's own copy — and the person should see that it did.
    let loaded =
        user(r#"{ "bindings": [ { "bindings": { "ctrl-shift-c": "workspace::ToggleSidebar" } } ] }"#);
    assert_eq!(
        find(&loaded, Source::Platform, "terminal::Copy").status,
        Status::Overridden
    );
    assert_eq!(loaded.conflicts[0].kind, ConflictKind::Override);
}


// --- S6: the schema ---------------------------------------------------------

#[test]
fn the_schema_lists_every_command() {
    let schema = schema::keymap_schema();
    assert_eq!(
        schema["type"], "object",
        "K1: an object, so `$schema` has somewhere to live"
    );
    assert!(schema["properties"]["$schema"].is_object());
    assert_eq!(schema["properties"]["bindings"]["type"], "array");

    let text = schema.to_string();
    for spec in registry::COMMANDS {
        assert!(
            text.contains(&format!("\"{}\"", spec.id)),
            "{} is not in the schema",
            spec.id
        );
    }
    assert!(
        text.contains(r#""enum":["up","down","left","right"]"#),
        "{text}"
    );

    let temp = tempfile::tempdir().unwrap();
    assert!(schema::write(temp.path()).unwrap());
    assert!(
        !schema::write(temp.path()).unwrap(),
        "unchanged content is not rewritten"
    );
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
        keymap.loaded().bindings.iter().any(|b| b.keystrokes == "ctrl-shift-t" && b.command.as_deref() == Some("terminal::SendKeystroke"))
    };
    assert!(given_back(&keymap));

    fs::write(&path, r#"{ "bindings": [ { "context": "Terminal", "bindings": { "ctrl-shift-t": "#).unwrap();
    assert!(keymap.reload());
    assert!(given_back(&keymap), "the last valid file stays bound");
    assert!(keymap.loaded().problems.iter().any(|p| p.file == USER_FILE && p.kind == ProblemKind::Syntax));

    fs::remove_file(&path).unwrap();
    assert!(keymap.reload());
    assert!(!given_back(&keymap), "no file is the defaults");
    assert!(keymap.loaded().problems.is_empty());
}
