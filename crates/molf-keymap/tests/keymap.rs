//! The acceptance list of `docs/spec/keymap.md` at the level of data: what is
//! loaded, what is reported, what is written. No GPUI here.

use std::{fs, os::unix::fs::PermissionsExt, time::Instant};

use molf_keymap::{
    ApplyError, Binding, Change, ConflictKind, Keymap, Loaded, Platform, ProblemKind, Source,
    Status, USER_FILE, edit, load, registry, schema,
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
    // `secondary` follows the platform asked for, not the machine.
    assert_eq!(
        find(&macos, Source::Default, "projects::BringSelected").keystrokes,
        "cmd-enter"
    );
    let linux = load(Platform::Linux, None);
    assert_eq!(
        find(&linux, Source::Default, "projects::BringSelected").keystrokes,
        "ctrl-enter"
    );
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
fn the_common_layer_is_table_k7() {
    let send = |key: &str| Some(json!(key));
    let table: Vec<Row> = vec![
        (Some("GitPanel > GitChanges"), "ctrl-down", "git::FocusNext", None),
        (Some("GitPanel > GitChanges"), "ctrl-up", "git::FocusPrevious", None),
        (Some("GitPanel > GitChanges"), "space", "git::ToggleSelection", None),
        (Some("GitPanel > GitChanges"), "shift-down", "git::ExtendNext", None),
        (Some("GitPanel > GitChanges"), "shift-up", "git::ExtendPrevious", None),
        (Some("GitPanel > GitChanges"), "down", "git::SelectNext", None),
        (Some("GitPanel > GitChanges"), "up", "git::SelectPrevious", None),
        (Some("GitPanel > GitChanges"), "enter", "git::OpenDiff", None),
        (Some("GitPanel > GitChanges"), "alt-enter", "git::OpenFile", None),
        (
            Some("Terminal"),
            "tab",
            "terminal::SendKeystroke",
            send("tab"),
        ),
        (
            Some("Terminal"),
            "shift-tab",
            "terminal::SendKeystroke",
            send("shift-tab"),
        ),
        (
            Some("Terminal"),
            "ctrl-c",
            "terminal::SendKeystroke",
            send("ctrl-c"),
        ),
        (
            Some("Terminal"),
            "shift-pageup",
            "terminal::ScrollPageUp",
            None,
        ),
        (
            Some("Terminal"),
            "shift-pagedown",
            "terminal::ScrollPageDown",
            None,
        ),
        (
            Some("Terminal"),
            "shift-home",
            "terminal::ScrollToTop",
            None,
        ),
        (
            Some("Terminal"),
            "shift-end",
            "terminal::ScrollToBottom",
            None,
        ),
        (Some("SearchBar"), "enter", "terminal::FindNext", None),
        (
            Some("SearchBar"),
            "shift-enter",
            "terminal::FindPrevious",
            None,
        ),
        (Some("SearchBar"), "escape", "terminal::CloseSearch", None),
        (Some("ProjectsList"), "up", "projects::SelectPrevious", None),
        (Some("ProjectsList"), "down", "projects::SelectNext", None),
        (Some("ProjectsList"), "left", "projects::Collapse", None),
        (Some("ProjectsList"), "right", "projects::Expand", None),
        (Some("ProjectsList"), "enter", "projects::Activate", None),
        (Some("ProjectsList"), "f2", "projects::Rename", None),
        (Some("ProjectsList"), "delete", "projects::Close", None),
        (Some("ProjectsList"), "escape", "projects::LeaveList", None),
        (Some("Dragging"), "escape", "workspace::CancelDrag", None),
        // D63, in the K10 section of the spec.
        (Some("FilesPanel"), "up", "files::SelectPrevious", None),
        (Some("FilesPanel"), "down", "files::SelectNext", None),
        (Some("FilesPanel"), "left", "files::Collapse", None),
        (Some("FilesPanel"), "right", "files::Expand", None),
        (Some("FilesPanel"), "enter", "files::Open", None),
        (
            Some("SessionSwitcher"),
            "secondary-enter",
            "projects::BringSelected",
            None,
        ),
        (
            Some("NewProjectDialog"),
            "enter",
            "projects::ConfirmDialog",
            None,
        ),
        (
            Some("KeymapWindow"),
            "escape",
            "keymap::CancelRecording",
            None,
        ),
    ];
    for platform in Platform::ALL {
        assert_eq!(
            rows(&load(platform, None), Source::Default),
            expect(table.clone())
        );
    }
}

#[test]
fn the_linux_layer_is_table_k8() {
    let dir = |dir: &str| Some(json!({ "dir": dir }));
    let mut table: Vec<Row> = vec![
        (Some("GitPanel || GitPanel > Input"), "ctrl-enter", "git::Commit", None),
        (None, "ctrl-shift-t", "workspace::NewTerminal", None),
        (
            Some("ProjectsList"),
            "ctrl-shift-t",
            "projects::NewTerminalAtCursor",
            None,
        ),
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
        (
            None,
            "ctrl-shift-right",
            "workspace::FocusPane",
            dir("right"),
        ),
        (
            None,
            "ctrl-shift-alt-up",
            "workspace::MoveTabToPane",
            dir("up"),
        ),
        (
            None,
            "ctrl-shift-alt-down",
            "workspace::MoveTabToPane",
            dir("down"),
        ),
        (
            None,
            "ctrl-shift-alt-left",
            "workspace::MoveTabToPane",
            dir("left"),
        ),
        (
            None,
            "ctrl-shift-alt-right",
            "workspace::MoveTabToPane",
            dir("right"),
        ),
        (None, "ctrl-shift-p", "workspace::CommandPalette", None),
        (None, "ctrl-shift-space", "workspace::SwitchSession", None),
        (None, "ctrl-shift-o", "workspace::NewProject", None),
        (None, "ctrl-shift-m", "projects::MoveSession", None),
        (None, "ctrl-shift-b", "workspace::FocusProjects", None),
        (None, "ctrl-shift-g", "workspace::ToggleGit", None),
        (None, "ctrl-shift-j", "workspace::ToggleBottomDock", None),
        (Some("Terminal"), "ctrl-shift-c", "terminal::Copy", None),
        (Some("Terminal"), "ctrl-shift-v", "terminal::Paste", None),
        (Some("Terminal"), "ctrl-shift-f", "terminal::Find", None),
        (Some("SearchBar"), "ctrl-shift-f", "terminal::Find", None),
        (Some("Viewer"), "ctrl-shift-f", "viewer::Find", None),
        (
            Some("Viewer || SettingsWindow || KeymapWindow"),
            "ctrl-w",
            "workspace::CloseTab",
            None,
        ),
        (None, "ctrl-,", "settings::Open", None),
        (None, "ctrl-shift-q", "workspace::Quit", None),
    ];
    const DIGITS: [&str; 9] = [
        "alt-1", "alt-2", "alt-3", "alt-4", "alt-5", "alt-6", "alt-7", "alt-8", "alt-9",
    ];
    for (index, key) in DIGITS.into_iter().enumerate() {
        table.push((None, key, "workspace::ActivateTab", Some(json!(index + 1))));
    }
    assert_eq!(
        rows(&load(Platform::Linux, None), Source::Platform),
        expect(table)
    );
}

#[test]
fn the_macos_layer_is_table_k9() {
    let dir = |dir: &str| Some(json!({ "dir": dir }));
    let mut table: Vec<Row> = vec![
        (Some("GitPanel || GitPanel > Input"), "cmd-enter", "git::Commit", None),
        (None, "cmd-t", "workspace::NewTerminal", None),
        (
            Some("ProjectsList"),
            "cmd-t",
            "projects::NewTerminalAtCursor",
            None,
        ),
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
        (
            None,
            "cmd-alt-shift-up",
            "workspace::MoveTabToPane",
            dir("up"),
        ),
        (
            None,
            "cmd-alt-shift-down",
            "workspace::MoveTabToPane",
            dir("down"),
        ),
        (
            None,
            "cmd-alt-shift-left",
            "workspace::MoveTabToPane",
            dir("left"),
        ),
        (
            None,
            "cmd-alt-shift-right",
            "workspace::MoveTabToPane",
            dir("right"),
        ),
        (None, "cmd-shift-p", "workspace::CommandPalette", None),
        (None, "cmd-p", "workspace::SwitchSession", None),
        (None, "cmd-o", "workspace::NewProject", None),
        (None, "cmd-shift-m", "projects::MoveSession", None),
        (None, "cmd-b", "workspace::FocusProjects", None),
        (None, "cmd-g", "workspace::ToggleGit", None),
        (None, "cmd-j", "workspace::ToggleBottomDock", None),
        (Some("Terminal"), "cmd-c", "terminal::Copy", None),
        (Some("Terminal"), "cmd-v", "terminal::Paste", None),
        (Some("Terminal"), "cmd-f", "terminal::Find", None),
        (Some("SearchBar"), "cmd-f", "terminal::Find", None),
        (Some("Viewer"), "cmd-f", "viewer::Find", None),
        (None, "cmd-,", "settings::Open", None),
        (None, "cmd-q", "workspace::Quit", None),
    ];
    const DIGITS: [&str; 9] = [
        "cmd-1", "cmd-2", "cmd-3", "cmd-4", "cmd-5", "cmd-6", "cmd-7", "cmd-8", "cmd-9",
    ];
    for (index, key) in DIGITS.into_iter().enumerate() {
        table.push((None, key, "workspace::ActivateTab", Some(json!(index + 1))));
    }
    assert_eq!(
        rows(&load(Platform::MacOs, None), Source::Platform),
        expect(table)
    );
}

#[test]
fn commands_without_a_default_key_have_none() {
    let loaded = load(Platform::Linux, None);
    for command in [
        "workspace::QuitAndStopSessions",
        "keymap::Open",
        "settings::OpenFile",
        "keymap::OpenFile",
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
    let loaded = user(r#"{ "bindings": [ { "bindings": { "ctrl-shift-g": null } } ] }"#);
    assert_eq!(
        find(&loaded, Source::Platform, "workspace::ToggleGit").status,
        Status::Unbound
    );
    assert_eq!(loaded.conflicts, []);
    assert_eq!(loaded.problems, []);

    // Unbound first, then given to something else: the person said both.
    let loaded = user(
        r#"{ "bindings": [
  { "bindings": { "ctrl-shift-g": null } },
  { "bindings": { "ctrl-shift-g": "workspace::ToggleFiles" } }
] }"#,
    );
    assert_eq!(loaded.conflicts, []);
    assert_eq!(loaded.keys_for("workspace::ToggleFiles", None).count(), 1);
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
        user(r#"{ "bindings": [ { "bindings": { "ctrl-shift-c": "workspace::ToggleFiles" } } ] }"#);
    assert_eq!(
        find(&loaded, Source::Platform, "terminal::Copy").status,
        Status::Overridden
    );
    assert_eq!(loaded.conflicts[0].kind, ConflictKind::Override);
}

#[test]
fn holders_answer_before_anything_is_written() {
    let loaded = load(Platform::Linux, None);
    let held = loaded.holders("shift-ctrl-g", None, Platform::Linux);
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].command.as_deref(), Some("workspace::ToggleGit"));
    assert!(
        loaded
            .holders("ctrl-shift-g", Some("Terminal"), Platform::Linux)
            .is_empty()
    );
    assert!(
        loaded
            .holders("ctrl-shift-y", None, Platform::Linux)
            .is_empty()
    );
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

// --- K13: editing the person's file -----------------------------------------

const OWNED: &str = r#"// my keys
{
  "$schema": "./schemas/keymap.json",
  "bindings": [
    {
      // I split a lot
      "bindings": {
        "ctrl-shift-backspace": "workspace::CloseTab" // dangerous, I know
      }
    },
    {
      "context": "Terminal",
      "bindings": {
        "ctrl-shift-k": "terminal::ClearScrollback"
      }
    }
  ]
}
"#;

fn comments_survived(text: &str) {
    for comment in ["// my keys", "// I split a lot", "// dangerous, I know"] {
        assert!(text.contains(comment), "lost `{comment}`:\n{text}");
    }
}

#[test]
fn edits_keep_the_file_a_persons() {
    let bound = edit::rebind(
        OWNED,
        Platform::Linux,
        None,
        None,
        "ctrl-shift-x",
        "workspace::SplitRight",
        None,
    )
    .unwrap();
    comments_survived(&bound);
    assert!(
        bound.contains("\"ctrl-shift-x\": \"workspace::SplitRight\""),
        "{bound}"
    );
    assert_eq!(
        bound.matches("\"bindings\": {").count(),
        2,
        "joined the existing section: {bound}"
    );

    let in_terminal = edit::rebind(
        &bound,
        Platform::Linux,
        None,
        Some("Terminal"),
        "ctrl-shift-u",
        "terminal::SendKeystroke",
        Some(&json!("ctrl-u")),
    )
    .unwrap();
    assert!(
        in_terminal.contains("\"ctrl-shift-u\": [\"terminal::SendKeystroke\", \"ctrl-u\"]"),
        "{in_terminal}"
    );

    let unbound = edit::unbind(&in_terminal, Platform::Linux, None, "ctrl-shift-g").unwrap();
    assert!(unbound.contains("\"ctrl-shift-g\": null"), "{unbound}");

    let reset = edit::reset(&unbound, Platform::Linux, None, "shift-ctrl-x", None).unwrap();
    assert!(
        !reset.contains("ctrl-shift-x"),
        "found by key, not by spelling: {reset}"
    );
    comments_survived(&reset);
    assert_eq!(load(Platform::Linux, Some(&reset)).problems, []);

    // A section emptied by a reset goes; the file is not left full of husks.
    let emptied = edit::reset(
        &reset,
        Platform::Linux,
        Some("Terminal"),
        "ctrl-shift-k",
        None,
    )
    .unwrap();
    let emptied = edit::reset(
        &emptied,
        Platform::Linux,
        Some("Terminal"),
        "ctrl-shift-u",
        None,
    )
    .unwrap();
    assert!(!emptied.contains("Terminal"), "{emptied}");
}

#[test]
fn a_new_context_gets_its_own_section() {
    let text = edit::rebind(
        OWNED,
        Platform::Linux,
        None,
        Some("Viewer"),
        "ctrl-shift-l",
        "viewer::SelectLanguage",
        None,
    )
    .unwrap();
    let loaded = load(Platform::Linux, Some(&text));
    assert_eq!(loaded.problems, []);
    let row = find(&loaded, Source::User, "viewer::SelectLanguage");
    assert_eq!(row.context.as_deref(), Some("Viewer"));
    comments_survived(&text);
}

#[test]
fn the_keymap_window_rebinds_collides_and_resets() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("keymap.json");
    fs::write(&path, OWNED).unwrap();
    let mut keymap = Keymap::open(&path, Platform::Linux);

    // "Split right" is on ctrl-shift-d by default; the person clicks that key
    // and presses ctrl-shift-x.
    let clicked = find(keymap.loaded(), Source::Platform, "workspace::SplitRight").clone();
    let changes = edit::rebind_changes(
        Some(&clicked),
        None,
        "ctrl-shift-x",
        "workspace::SplitRight",
        None,
    );
    let revision = keymap.revision().to_string();
    keymap.apply(&revision, &changes).unwrap();

    let text = fs::read_to_string(&path).unwrap();
    comments_survived(&text);
    assert!(
        text.contains("\"ctrl-shift-x\": \"workspace::SplitRight\""),
        "{text}"
    );
    assert!(
        text.contains("\"ctrl-shift-d\": null"),
        "the default key is released: {text}"
    );
    let keys: Vec<_> = keymap
        .loaded()
        .keys_for("workspace::SplitRight", None)
        .map(|binding| (binding.keystrokes.clone(), binding.source.clone()))
        .collect();
    assert_eq!(
        keys,
        [("ctrl-shift-x".to_string(), Source::User)],
        "source: your keymap.json"
    );
    assert_eq!(keymap.loaded().problems, []);

    // The same key for a second command in the same context: written, and shown.
    let revision = keymap.revision().to_string();
    let second = edit::rebind_changes(None, None, "ctrl-shift-x", "workspace::ToggleFiles", None);
    keymap.apply(&revision, &second).unwrap();
    let loaded = keymap.loaded();
    assert_eq!(
        loaded
            .conflicts
            .iter()
            .filter(|c| c.kind == ConflictKind::SameSource)
            .count(),
        1
    );
    assert_eq!(
        loaded
            .problems
            .iter()
            .filter(|p| p.kind == ProblemKind::Conflict)
            .count(),
        1
    );
    let text = fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("workspace::SplitRight") && text.contains("workspace::ToggleFiles"),
        "nothing was replaced: {text}"
    );

    // "Reset" on the second row removes that row and only that row.
    let revision = keymap.revision().to_string();
    keymap
        .apply(
            &revision,
            &[Change::Reset {
                context: None,
                keystrokes: "ctrl-shift-x".to_string(),
                command: Some("workspace::ToggleFiles".to_string()),
            }],
        )
        .unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(!text.contains("ToggleFiles"), "{text}");
    assert!(
        text.contains("\"ctrl-shift-x\": \"workspace::SplitRight\""),
        "{text}"
    );
    assert_eq!(
        keymap
            .loaded()
            .conflicts
            .iter()
            .filter(|c| c.kind == ConflictKind::SameSource)
            .count(),
        0
    );
    comments_survived(&text);

    // Rebinding the person's own row moves it instead of leaving two.
    let mine = find(keymap.loaded(), Source::User, "workspace::SplitRight").clone();
    let revision = keymap.revision().to_string();
    keymap
        .apply(
            &revision,
            &edit::rebind_changes(
                Some(&mine),
                None,
                "ctrl-shift-y",
                "workspace::SplitRight",
                None,
            ),
        )
        .unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(
        !text.contains("ctrl-shift-x") && text.contains("ctrl-shift-y"),
        "{text}"
    );
}

#[test]
fn the_first_change_creates_the_file_with_its_schema_line() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("config").join("keymap.json");
    let mut keymap = Keymap::open(&path, Platform::Linux);
    assert_eq!(keymap.revision(), "absent");

    keymap
        .apply(
            "absent",
            &[Change::Reset {
                context: None,
                keystrokes: "ctrl-shift-d".into(),
                command: None,
            }],
        )
        .unwrap();
    assert!(!path.exists(), "resetting nothing creates nothing");

    keymap
        .apply(
            "absent",
            &edit::rebind_changes(None, None, "ctrl-shift-x", "workspace::SplitRight", None),
        )
        .unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(
        text.starts_with("{\n  \"$schema\": \"./schemas/keymap.json\","),
        "{text}"
    );
    assert_eq!(keymap.loaded().problems, []);
    assert_eq!(
        keymap
            .loaded()
            .keys_for("workspace::SplitRight", None)
            .count(),
        2
    );
}

#[test]
fn an_editor_that_got_there_first_wins() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("keymap.json");
    fs::write(&path, OWNED).unwrap();
    let mut keymap = Keymap::open(&path, Platform::Linux);
    let seen = keymap.revision().to_string();

    let from_editor = OWNED.replace("ctrl-shift-k", "ctrl-shift-l");
    fs::write(&path, &from_editor).unwrap();

    let change = edit::rebind_changes(None, None, "ctrl-shift-x", "workspace::SplitRight", None);
    assert!(matches!(
        keymap.apply(&seen, &change),
        Err(ApplyError::Conflict)
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), from_editor);
    assert!(
        keymap
            .loaded()
            .bindings
            .iter()
            .any(|binding| binding.keystrokes == "ctrl-shift-l")
    );

    let revision = keymap.revision().to_string();
    keymap.apply(&revision, &change).unwrap();
}

#[test]
fn a_change_the_loader_would_reject_is_not_written() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("keymap.json");
    fs::write(&path, OWNED).unwrap();
    let mut keymap = Keymap::open(&path, Platform::Linux);
    let revision = keymap.revision().to_string();

    let unknown =
        edit::rebind_changes(None, None, "ctrl-shift-x", "workspace::SplitSideways", None);
    assert!(matches!(
        keymap.apply(&revision, &unknown),
        Err(ApplyError::Invalid(_))
    ));
    let not_a_key = edit::rebind_changes(None, None, "ctrl-shfit-x", "workspace::SplitRight", None);
    assert!(matches!(
        keymap.apply(&revision, &not_a_key),
        Err(ApplyError::Edit(_))
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), OWNED);
}

#[test]
fn a_file_being_typed_in_keeps_the_last_valid_keys() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("keymap.json");
    fs::write(&path, OWNED).unwrap();
    let mut keymap = Keymap::open(&path, Platform::Linux);

    fs::write(
        &path,
        OWNED.replace("\"workspace::CloseTab\"", "\"workspace::Clo"),
    )
    .unwrap();
    assert!(keymap.reload());
    let loaded = keymap.loaded();
    assert!(
        loaded
            .bindings
            .iter()
            .any(|binding| binding.keystrokes == "ctrl-shift-backspace"),
        "still bound"
    );
    assert_eq!(loaded.problems.len(), 1);
    assert_eq!(loaded.problems[0].kind, ProblemKind::Syntax);

    let revision = keymap.revision().to_string();
    let change = edit::rebind_changes(None, None, "ctrl-shift-x", "workspace::SplitRight", None);
    assert!(matches!(
        keymap.apply(&revision, &change),
        Err(ApplyError::Broken(_))
    ));

    fs::remove_file(&path).unwrap();
    assert!(keymap.reload());
    assert!(
        keymap
            .loaded()
            .bindings
            .iter()
            .all(|binding| binding.source.is_shipped())
    );
    assert_eq!(keymap.loaded().problems, []);
}

#[test]
fn a_denied_write_is_an_error_and_not_a_saved_key() {
    let temp = tempfile::tempdir().unwrap();
    let config = temp.path().join("config");
    fs::create_dir(&config).unwrap();
    let path = config.join("keymap.json");
    fs::write(&path, OWNED).unwrap();
    let mut keymap = Keymap::open(&path, Platform::Linux);
    let revision = keymap.revision().to_string();

    fs::set_permissions(&config, fs::Permissions::from_mode(0o555)).unwrap();
    let enforced = fs::write(config.join("probe"), "x").is_err();
    let change = edit::rebind_changes(None, None, "ctrl-shift-x", "workspace::SplitRight", None);
    let result = keymap.apply(&revision, &change).map(|_| ());
    fs::set_permissions(&config, fs::Permissions::from_mode(0o755)).unwrap();
    if !enforced {
        return; // root: permission bits mean nothing here
    }

    assert!(matches!(result, Err(ApplyError::Io(_))), "{result:?}");
    assert_eq!(fs::read_to_string(&path).unwrap(), OWNED);
    assert_eq!(
        keymap
            .loaded()
            .keys_for("workspace::SplitRight", None)
            .count(),
        1
    );
}

#[test]
fn resetting_one_invocation_preserves_other_arguments_and_null() {
    let text = r#"{"bindings":[{"bindings":{"ctrl-x":["workspace::ActivateTab",1]}},{"bindings":{"ctrl-x":["workspace::ActivateTab",2]}},{"bindings":{"ctrl-x":null}}]}"#;
    let changed = molf_keymap::edit::apply(text, Platform::Linux, &[molf_keymap::Change::ResetValue {
        context: None, keystrokes: "ctrl-x".into(), command: Some("workspace::ActivateTab".into()), args: Some(serde_json::json!(1)),
    }]).unwrap();
    let loaded = molf_keymap::load(Platform::Linux, Some(&changed));
    let user: Vec<_> = loaded.bindings.iter().filter(|b| b.source == Source::User).collect();
    assert_eq!(user.len(), 2);
    assert!(user.iter().any(|b| b.args == Some(serde_json::json!(2))));
    assert!(user.iter().any(|b| b.command.is_none()));
    let changed = molf_keymap::edit::apply(&changed, Platform::Linux, &[molf_keymap::Change::ResetValue {
        context: None, keystrokes: "ctrl-x".into(), command: None, args: None,
    }]).unwrap();
    let loaded = molf_keymap::load(Platform::Linux, Some(&changed));
    assert_eq!(loaded.keys_for("workspace::ActivateTab", Some(&serde_json::json!(2))).filter(|b| b.source == Source::User).count(), 1);
}

#[test]
fn rebinding_a_conflict_loser_removes_only_its_previous_invocation() {
    let text = r#"{"bindings":[{"bindings":{"ctrl-x":["workspace::ActivateTab",1]}},{"bindings":{"ctrl-x":["workspace::ActivateTab",2]}}]}"#;
    let loaded = load(Platform::Linux, Some(text));
    let old = loaded.bindings.iter().find(|b| b.source == Source::User && b.args == Some(json!(1))).unwrap();
    assert_eq!(old.status, Status::Overridden);
    let changed = edit::rebind(text, Platform::Linux, Some(old), None, "ctrl-y", "workspace::ActivateTab", Some(&json!(1))).unwrap();
    let loaded = load(Platform::Linux, Some(&changed));
    assert!(loaded.conflicts.is_empty());
    assert!(loaded.keys_for("workspace::ActivateTab", Some(&json!(1))).any(|b| b.keystrokes == "ctrl-y"));
    assert!(loaded.keys_for("workspace::ActivateTab", Some(&json!(2))).any(|b| b.keystrokes == "ctrl-x"));
}
