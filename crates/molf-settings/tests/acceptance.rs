//! The acceptance lists of `docs/spec/settings.md` here and of the archive's
//! spec (`docs/spec/settings.md` on `archive/v1-full`), as far as they can be
//! checked without a window or a daemon.

#![allow(
    clippy::float_cmp,
    reason = "each value compared is exact by construction (a table, a file, a literal, an exact division): equality is the claim"
)]

use std::fs;
#[cfg(unix)]
use std::{os::unix::fs::PermissionsExt, path::Path};

use molf_platform::Platform;
use molf_settings::{
    ApplyError, Content, DaemonSettings, Edit, GuiSettings, Place, Problem, ProblemKind, Revision, Source, Store,
    daemon::{OptionAsAlt, OptionSide},
    document,
    gui::{self, Cursor, Mode, Side},
};
use serde_json::json;

fn set(dotted: &str, value: serde_json::Value) -> Edit {
    let path: Vec<&str> = dotted.split('.').collect();
    Edit::set(&path, value)
}

/// The key a problem is about, if it is about one.
fn key(problem: &Problem) -> Option<&str> {
    match &problem.kind {
        ProblemKind::BadValue { key, .. } | ProblemKind::UnknownKey { key, .. } => Some(key),
        _ => None,
    }
}

/// Whether permission bits mean anything to this process. They do not for
/// root, and then the "denied" tests have nothing to check. Unix's: on
/// Windows the same refusal is an ACL, which these tests do not build.
#[cfg(unix)]
fn permissions_are_enforced(directory: &Path) -> bool {
    let probe = directory.join("probe");
    fs::create_dir(&probe).unwrap();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o555)).unwrap();
    let enforced = fs::write(probe.join("file"), "x").is_err();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o755)).unwrap();
    fs::remove_dir_all(&probe).unwrap();
    enforced
}

// --- first start -----------------------------------------------------------

#[test]
fn first_start_without_files_is_the_defaults() {
    let temp = tempfile::tempdir().unwrap();
    let gui = Store::<GuiSettings>::open(temp.path().join("settings.json"), Platform::Linux);
    let daemon = Store::<DaemonSettings>::open(temp.path().join("daemon.json"), Platform::Linux);

    assert_eq!(gui.snapshot().revision, Revision::Absent);
    assert!(gui.snapshot().problems.is_empty());
    assert!(gui.snapshot().overridden.is_empty());
    assert_eq!(gui.settings().terminal.font_family, "Lilex");
    assert_eq!(gui.settings().sidebar.side, Side::Left);
    assert_eq!(gui.snapshot().source_of("terminal.font_size"), Source::Default);

    assert!(daemon.snapshot().problems.is_empty());
    assert_eq!(daemon.settings().terminal.scrollback, 10_000);
    assert_eq!(daemon.settings().idle_exit_seconds, 1);
    assert!(!temp.path().join("settings.json").exists(), "reading creates nothing");
}

#[test]
fn defaults_of_every_platform_fit_the_types() {
    for platform in Platform::ALL {
        let temp = tempfile::tempdir().unwrap();
        let gui = Store::<GuiSettings>::open(temp.path().join("settings.json"), platform);
        let daemon = Store::<DaemonSettings>::open(temp.path().join("daemon.json"), platform);
        assert!(gui.snapshot().problems.is_empty(), "{platform:?}: {:?}", gui.snapshot().problems);
        assert!(daemon.snapshot().problems.is_empty(), "{platform:?}");

        let knob = gui.snapshot().values["terminal"].get("primary_selection");
        let option = daemon.snapshot().values["terminal"].get("option_as_alt");
        match platform {
            Platform::Linux => {
                assert_eq!(knob, Some(&json!(true)));
                assert!(gui.settings().terminal.primary_selection);
                assert_eq!(option, None, "no dead knob on Linux");
            }
            Platform::MacOs => {
                assert_eq!(knob, None, "no dead knob on macOS");
                assert!(!gui.settings().terminal.primary_selection);
                assert_eq!(option, Some(&json!(false)));
            }
            Platform::Windows => {
                assert_eq!(knob, None, "no primary selection on Windows");
                assert!(!gui.settings().terminal.primary_selection);
                assert_eq!(option, None, "no Option key on Windows");
            }
        }
        assert_eq!(daemon.settings().terminal.option_as_alt, OptionAsAlt::Both(false));
    }
}

/// `option_as_alt` reads the way Ghostty and kitty spell it: a bool for
/// both keys, a side for one.
#[test]
fn option_as_alt_is_a_bool_or_a_side() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("daemon.json");
    for (text, expected) in [
        ("true", OptionAsAlt::Both(true)),
        ("false", OptionAsAlt::Both(false)),
        ("\"left\"", OptionAsAlt::Side(OptionSide::Left)),
        ("\"right\"", OptionAsAlt::Side(OptionSide::Right)),
    ] {
        fs::write(&file, format!(r#"{{ "terminal": {{ "option_as_alt": {text} }} }}"#)).unwrap();
        let daemon = Store::<DaemonSettings>::open(&file, Platform::MacOs);
        assert!(daemon.snapshot().problems.is_empty(), "{text}: {:?}", daemon.snapshot().problems);
        assert_eq!(daemon.settings().terminal.option_as_alt, expected, "{text}");
    }
    fs::write(&file, r#"{ "terminal": { "option_as_alt": "both" } }"#).unwrap();
    let daemon = Store::<DaemonSettings>::open(&file, Platform::MacOs);
    assert!(!daemon.snapshot().problems.is_empty(), "\"both\" is not a side");
    assert_eq!(daemon.settings().terminal.option_as_alt, OptionAsAlt::Both(false), "the default stands");
}

/// D413: `tray` is a section, and the switch the settings window wrote
/// before it still reads, with no problem. An edit made by `Tray::edit`
/// goes into either spelling and leaves the file readable.
#[test]
fn the_tray_reads_as_a_section_or_as_the_old_switch_and_takes_an_edit_in_both() {
    use molf_settings::daemon::TrayKey;
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("daemon.json");
    for (text, visible, counts) in [
        (r#"{ "tray": false }"#, false, true),
        (r#"{ "tray": true }"#, true, true),
        (r#"{ "tray": { "counts": false } }"#, true, false),
        (r#"{ "tray": { "visible": false } }"#, false, true),
    ] {
        fs::write(&file, text).unwrap();
        let mut daemon = Store::<DaemonSettings>::open(&file, Platform::MacOs);
        assert!(daemon.snapshot().problems.is_empty(), "{text}: {:?}", daemon.snapshot().problems);
        let tray = daemon.settings().tray;
        assert_eq!((tray.visible(), tray.counts()), (visible, counts), "{text}");

        let (path, value) = tray.edit(&daemon.snapshot().overridden, TrayKey::Counts, !counts);
        let edit = Edit::new(path, Some(value));
        let revision = daemon.snapshot().revision.clone();
        daemon.apply(revision, &[edit]).unwrap_or_else(|error| panic!("{text}: {error:?}"));
        let tray = daemon.settings().tray;
        assert_eq!((tray.visible(), tray.counts()), (visible, !counts), "{text} after the edit");
        assert!(daemon.snapshot().problems.is_empty(), "{text}: {:?}", daemon.snapshot().problems);
    }
}

/// D385: the local recogniser's section. A daemon.json written before it
/// existed reads as the defaults — Gemini, no Python named — and a bad
/// value loses only itself.
#[test]
fn the_whisper_section_reads_as_written_and_an_older_file_gets_its_defaults() {
    use molf_settings::daemon::{VoiceProvider, WhisperCompute, WhisperDevice};
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("daemon.json");
    fs::write(&file, r#"{ "voice": { "enabled": true, "gemini": { "api_key": "k" } } }"#).unwrap();
    let older = Store::<DaemonSettings>::open(&file, Platform::Linux);
    assert!(older.snapshot().problems.is_empty(), "{:?}", older.snapshot().problems);
    let voice = older.settings().voice.clone();
    assert_eq!(voice.provider, VoiceProvider::Gemini);
    assert_eq!(voice.whisper.command, None);
    assert_eq!(voice.whisper.model, "large-v3-turbo");
    assert_eq!(voice.whisper.language, None);
    assert_eq!((voice.whisper.device, voice.whisper.compute_type), (WhisperDevice::Auto, WhisperCompute::Auto));
    assert!(voice.whisper.prompt.contains("worktree"));
    assert_eq!(voice.whisper.unload_after_minutes, Some(15));

    fs::write(
        &file,
        r#"{ "voice": { "provider": "whisper", "whisper": {
            "command": ["uv", "run", "python"], "model": "large-v3", "language": "ru",
            "device": "cuda", "compute_type": "int8_float16", "prompt": "", "unload_after_minutes": null } } }"#,
    )
    .unwrap();
    let mut store = Store::<DaemonSettings>::open(&file, Platform::Linux);
    assert!(store.snapshot().problems.is_empty(), "{:?}", store.snapshot().problems);
    let whisper = store.settings().voice.whisper.clone();
    assert_eq!(store.settings().voice.provider, VoiceProvider::Whisper);
    assert_eq!(whisper.command.as_ref().map(|c| c.words().to_vec()).unwrap(), ["uv", "run", "python"]);
    assert_eq!((whisper.model.as_str(), whisper.language.as_deref()), ("large-v3", Some("ru")));
    assert_eq!(whisper.device.as_str(), "cuda");
    assert_eq!(whisper.compute_type.as_str(), "int8_float16");
    assert_eq!(whisper.unload_after_minutes, None, "null keeps the model");

    // A device whisper does not have, and a command that names nothing.
    fs::write(
        &file,
        r#"{ "voice": { "provider": "whisper", "whisper": { "command": "", "device": "metal", "model": "small" } } }"#,
    )
    .unwrap();
    store.reload();
    let whisper = store.settings().voice.whisper.clone();
    assert_eq!(whisper.device, WhisperDevice::Cuda, "last valid");
    assert_eq!(whisper.command.as_ref().map(|c| c.words().len()), Some(3), "last valid");
    assert_eq!(whisper.model, "small", "the other keys apply");
    let mut bad: Vec<_> = store.snapshot().problems.iter().filter_map(key).map(str::to_string).collect();
    bad.sort();
    assert_eq!(bad, ["voice.whisper.command", "voice.whisper.device"]);

    // One program is a string.
    fs::write(&file, r#"{ "voice": { "whisper": { "command": "~/venv/bin/python" } } }"#).unwrap();
    store.reload();
    let command = store.settings().voice.whisper.command.clone().unwrap();
    assert_eq!(command.words(), ["~/venv/bin/python"]);
}

#[test]
fn the_two_owners_share_no_key() {
    // "Two clients with different themes do not change the daemon's config":
    // nothing a window owns exists in daemon.json, so there is nothing for a
    // window's preference to overwrite there.
    let leaves = |tree: &serde_json::Value| {
        let mut out = Vec::new();
        for (section, value) in tree.as_object().unwrap() {
            match value.as_object() {
                Some(object) => out.extend(object.keys().map(|key| format!("{section}.{key}"))),
                None => out.push(section.clone()),
            }
        }
        out
    };
    let gui = leaves(&document::defaults::<GuiSettings>(Platform::Linux));
    let daemon = leaves(&document::defaults::<DaemonSettings>(Platform::Linux));
    for key in &gui {
        assert!(!daemon.contains(key), "{key} has two owners");
    }
    assert!(gui.contains(&"terminal.font_size".to_string()));
    assert!(daemon.contains(&"terminal.scrollback".to_string()));
}

#[test]
fn first_start_with_a_partly_bad_file_applies_the_good_keys() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    fs::write(
        &file,
        r#"{
  "terminal": {
    "font_size": "huge",
    "cursor": "bar"
  },
  "sidebar": { "side": "up" },
  "appearance": { "mode": "light" }
}"#,
    )
    .unwrap();
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);

    assert_eq!(store.settings().terminal.cursor, Cursor::Bar);
    assert_eq!(store.settings().appearance.mode, Mode::Light);
    assert_eq!(store.settings().terminal.font_size.get(), 13.0, "the key's built-in default");
    assert_eq!(store.settings().sidebar.side, Side::Left);

    let problems = &store.snapshot().problems;
    assert_eq!(problems.len(), 2, "{problems:?}");
    let size = problems.iter().find(|p| key(p) == Some("terminal.font_size")).unwrap();
    assert!(matches!(size.kind, ProblemKind::BadValue { .. }), "{size}");
    assert_eq!(size.place, Some(Place { line: 3, column: 5 }));
    assert_eq!(size.file, "settings.json");
    let side = problems.iter().find(|p| key(p) == Some("sidebar.side")).unwrap();
    assert_eq!(side.place.unwrap().line, 6);
    assert_eq!(store.snapshot().source_of("terminal.cursor"), Source::User);
    assert_eq!(store.snapshot().source_of("terminal.bell"), Source::Default);
}

// --- last valid configuration (S7) ----------------------------------------

#[test]
fn a_broken_live_file_keeps_the_last_valid_configuration() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    fs::write(&file, r#"{ "terminal": { "font_size": 17 }, "appearance": { "mode": "light" } }"#).unwrap();
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert_eq!(store.settings().terminal.font_size.get(), 17.0);

    // The person is half way through typing a new key.
    fs::write(&file, "{ \"terminal\": { \"font_size\": 17 },\n  \"appearance\": { \"mode\": \n").unwrap();
    assert!(store.reload());
    assert_eq!(store.settings().terminal.font_size.get(), 17.0, "not reset to 13");
    assert_eq!(store.settings().appearance.mode, Mode::Light, "not reset to the default");
    assert_eq!(store.snapshot().source_of("terminal.font_size"), Source::User);
    let problems = &store.snapshot().problems;
    assert_eq!(problems.len(), 1);
    assert!(matches!(problems[0].kind, ProblemKind::Syntax { .. }), "{problems:?}");
    assert!(problems[0].place.unwrap().line >= 2, "{problems:?}");

    fs::write(&file, r#"{ "terminal": { "font_size": 17 }, "appearance": { "mode": "system" } }"#).unwrap();
    assert!(store.reload());
    assert_eq!(store.settings().appearance.mode, Mode::System);
    assert!(store.snapshot().problems.is_empty());
}

#[test]
fn a_broken_file_on_first_start_is_the_defaults_and_a_problem() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("daemon.json");
    fs::write(&file, "{ \"idle_exit_seconds\": 60, ").unwrap();
    let store = Store::<DaemonSettings>::open(&file, Platform::Linux);
    let defaults = Store::<DaemonSettings>::open(temp.path().join("absent.json"), Platform::Linux);
    assert_eq!(store.settings(), defaults.settings());
    assert!(matches!(store.snapshot().problems[0].kind, ProblemKind::Syntax { .. }));
}

#[test]
fn a_bad_value_in_a_live_file_keeps_that_keys_last_valid_value() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("daemon.json");
    fs::write(&file, r#"{ "terminal": { "shell": "/bin/zsh" }, "idle_exit_seconds": 5 }"#).unwrap();
    let mut store = Store::<DaemonSettings>::open(&file, Platform::Linux);
    let shell = |store: &Store<DaemonSettings>| {
        store.settings().terminal.shell.as_ref().map(|shell| shell.as_str().to_string())
    };
    assert_eq!(shell(&store).as_deref(), Some("/bin/zsh"));

    fs::write(&file, r#"{ "terminal": { "shell": "" }, "idle_exit_seconds": 7 }"#).unwrap();
    store.reload();
    assert_eq!(shell(&store).as_deref(), Some("/bin/zsh"), "last valid, not the default");
    assert_eq!(store.snapshot().values["terminal"]["shell"], "/bin/zsh");
    assert_eq!(store.settings().idle_exit_seconds, 7, "the other keys apply");
    let problems = &store.snapshot().problems;
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(key(&problems[0]), Some("terminal.shell"));

    fs::write(&file, r#"{ "terminal": { "shell": 4 } }"#).unwrap();
    store.reload();
    assert_eq!(shell(&store).as_deref(), Some("/bin/zsh"), "a type error is no different");
}

#[test]
fn a_palette_is_accepted_or_rejected_whole() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    let good: Vec<String> = (0..16).map(|index| format!("#0000{index:02x}")).collect();
    fs::write(&file, json!({ "terminal": { "palette": good } }).to_string()).unwrap();
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);
    let palette =
        |store: &Store<GuiSettings>| store.settings().terminal.palette.map(|colors| colors.map(|color| color.rgb()));
    let expected: [u32; 16] = std::array::from_fn(|index| index as u32);
    assert_eq!(palette(&store), Some(expected));

    let mut bad = good.clone();
    bad[7] = "red".to_string();
    fs::write(&file, json!({ "terminal": { "palette": bad, "cursor": "underline" } }).to_string()).unwrap();
    store.reload();
    assert_eq!(palette(&store), Some(expected), "the last valid sixteen");
    assert_eq!(store.settings().terminal.cursor, Cursor::Underline);
    assert_eq!(key(&store.snapshot().problems[0]), Some("terminal.palette"));

    fs::write(&file, json!({ "terminal": { "palette": ["#000000"] } }).to_string()).unwrap();
    store.reload();
    assert_eq!(palette(&store), Some(expected));
}

#[test]
fn unknown_keys_are_kept_and_only_likely_typos_are_reported() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    fs::write(
        &file,
        r#"{
  "terminal": { "font_sise": 15 },
  "some-plugin": { "anything": [1, 2, 3] },
  "apearance": { "mode": "dark" }
}"#,
    )
    .unwrap();
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);
    let problems = &store.snapshot().problems;
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert_eq!(
        problems[0].kind,
        ProblemKind::UnknownKey { key: "terminal.font_sise".to_string(), near: Some("font_size".to_string()) }
    );
    assert_eq!(problems[0].place, Some(Place { line: 2, column: 17 }));
    assert_eq!(
        problems[1].kind,
        ProblemKind::UnknownKey { key: "apearance".to_string(), near: Some("appearance".to_string()) }
    );
    assert_eq!(store.snapshot().values["some-plugin"]["anything"], json!([1, 2, 3]));
}

/// D250: the phone's network was `remote` before it was `net`. The old
/// section is not read — no compatibility before the first release (D209)
/// — and not ignored in silence either: it is said, with its new name and
/// its place, and the network stays off.
#[test]
fn the_old_remote_section_is_said_with_its_new_name() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("daemon.json");
    fs::write(&file, "{\n  \"remote\": { \"enabled\": true, \"listen\": [\"lo:7337\"] }\n}").unwrap();
    let store = Store::<DaemonSettings>::open(&file, Platform::Linux);
    let problems = &store.snapshot().problems;
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].kind, ProblemKind::Renamed { key: "remote".to_string(), now: "net".to_string() });
    assert_eq!(problems[0].place, Some(Place { line: 2, column: 3 }));
    assert!(!store.settings().net.enabled, "the old section is applied to nothing");
}

#[test]
fn a_key_of_the_other_platform_is_not_a_typo() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    fs::write(&file, r#"{ "terminal": { "primary_selection": false } }"#).unwrap();
    let store = Store::<GuiSettings>::open(&file, Platform::MacOs);
    assert!(store.snapshot().problems.is_empty(), "one file shared by two machines");
}

// --- writing (S8–S10) ------------------------------------------------------

#[test]
fn the_first_edit_creates_the_file_with_its_schema_line() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("config").join("settings.json");
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);

    let snapshot = store.apply(Revision::Absent, &[set("sidebar.side", json!("right"))]).unwrap().clone();
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.starts_with("{\n  \"$schema\": \"./schemas/settings.json\","), "{text}");
    assert_eq!(snapshot.revision, Revision::of(&text));
    assert_eq!(snapshot.overridden, vec!["sidebar.side".to_string()]);
    assert_eq!(store.settings().sidebar.side, Side::Right);
}

const OWNED: &str = r#"// settings of a person who cares
{
  "$schema": "./schemas/settings.json",
  // too small on the laptop
  "terminal": {
    "font_size": 15, // was 13
    "from_the_future": { "x": 1 }
  },
  "plugin-xyz": { "enabled": true }
}
"#;

#[test]
fn edits_keep_comments_and_keys_nobody_here_knows() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    fs::write(&file, OWNED).unwrap();
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);
    let revision = store.snapshot().revision;

    store
        .apply(revision, &[set("terminal.font_size", json!(16)), set("terminal.confirm_multiline_paste", json!(false))])
        .unwrap();
    let text = fs::read_to_string(&file).unwrap();
    for kept in [
        "// settings of a person who cares",
        "// too small on the laptop",
        "\"font_size\": 16, // was 13",
        "\"from_the_future\": { \"x\": 1 }",
        "\"plugin-xyz\": { \"enabled\": true }",
    ] {
        assert!(text.contains(kept), "lost `{kept}`:\n{text}");
    }
    assert!(!store.settings().terminal.confirm_multiline_paste);
    assert_eq!(store.settings().terminal.font_size.get(), 16.0);
}

/// D290: projects are read with what is optional left out, written back
/// whole through the same edit, and come back equal — the comments around
/// them kept.
/// D318, D445: the agent a new worktree, the new-agent key and "Claude
/// Code" in the "+" menu start is Claude Code that asks nothing before a
/// tool, unless the person's file says a command line of their own; the
/// schema says the default to an editor.
#[test]
fn the_agent_command_is_claude_skipping_permissions_unless_the_person_says_otherwise() {
    const YOLO: &str = "claude --dangerously-skip-permissions";
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert_eq!(store.settings().agent.command, YOLO);
    let schema = molf_settings::schema::document_schema::<GuiSettings>(Platform::Linux);
    assert_eq!(schema["$defs"]["Agent"]["properties"]["command"]["default"], YOLO);
    assert_eq!(schema["$defs"]["Agent"]["properties"]["command"]["type"], "string");

    fs::write(&file, r#"{ "agent": { "command": "claude" } }"#).unwrap();
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert!(store.snapshot().problems.is_empty(), "{:?}", store.snapshot().problems);
    assert_eq!(store.settings().agent.command, "claude", "the person's own line, with flags or without");
    assert_eq!(store.settings().agent.notify, gui::Notify::Done, "the rest of the section from the defaults");

    fs::write(&file, r#"{ "agent": { "command": ["claude"] } }"#).unwrap();
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert_eq!(store.snapshot().problems.iter().filter_map(key).collect::<Vec<_>>(), ["agent.command"]);
    assert_eq!(store.settings().agent.command, YOLO, "a bad value keeps the default");
}

/// D445: "Codex" in the "+" menu runs `agent.codex_command`, by default
/// Codex with neither approvals nor sandbox; empty is the person's way to
/// take it out of the menu, and a value of the wrong type keeps the
/// default.
#[test]
fn the_codex_command_is_codex_without_approvals_unless_the_person_says_otherwise() {
    const YOLO: &str = "codex --dangerously-bypass-approvals-and-sandbox";
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert_eq!(store.settings().agent.codex_command, YOLO);
    let schema = molf_settings::schema::document_schema::<GuiSettings>(Platform::Linux);
    assert_eq!(schema["$defs"]["Agent"]["properties"]["codex_command"]["default"], YOLO);
    assert_eq!(schema["$defs"]["Agent"]["properties"]["codex_command"]["type"], "string");

    fs::write(&file, r#"{ "agent": { "codex_command": "" } }"#).unwrap();
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert!(store.snapshot().problems.is_empty(), "{:?}", store.snapshot().problems);
    assert_eq!(store.settings().agent.codex_command, "");
    assert_eq!(store.settings().agent.command, "claude --dangerously-skip-permissions", "the other line untouched");

    fs::write(&file, r#"{ "agent": { "codex_command": 7 } }"#).unwrap();
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert_eq!(store.snapshot().problems.iter().filter_map(key).collect::<Vec<_>>(), ["agent.codex_command"]);
    assert_eq!(store.settings().agent.codex_command, YOLO, "a bad value keeps the default");
}

/// D445: the "+" menu is on unless the person turns it off, by its own key
/// — the command lines stay what they were — and a value of the wrong type
/// keeps it on.
#[test]
fn the_plus_menu_is_on_unless_the_person_turns_it_off() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert!(store.settings().agent.plus_menu);
    let schema = molf_settings::schema::document_schema::<GuiSettings>(Platform::Linux);
    assert_eq!(schema["$defs"]["Agent"]["properties"]["plus_menu"]["default"], true);
    assert_eq!(schema["$defs"]["Agent"]["properties"]["plus_menu"]["type"], "boolean");

    fs::write(&file, r#"{ "agent": { "plus_menu": false } }"#).unwrap();
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert!(store.snapshot().problems.is_empty(), "{:?}", store.snapshot().problems);
    assert!(!store.settings().agent.plus_menu);
    assert_eq!(store.settings().agent.command, "claude --dangerously-skip-permissions", "the agent's line kept");
    assert_eq!(store.settings().agent.codex_command, "codex --dangerously-bypass-approvals-and-sandbox");

    fs::write(&file, r#"{ "agent": { "plus_menu": "off" } }"#).unwrap();
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert_eq!(store.snapshot().problems.iter().filter_map(key).collect::<Vec<_>>(), ["agent.plus_menu"]);
    assert!(store.settings().agent.plus_menu, "a bad value keeps the default");
}

/// D459: the "+" menu's DeepSeek offers OpenRouter's DeepSeek models
/// unless the person lists others — the list replaced whole, not added to —
/// with the flash model for the small requests; a value of the wrong type
/// keeps the default and is said.
#[test]
fn openrouter_models_are_deepseeks_unless_the_person_lists_others() {
    const SHIPPED: [&str; 5] = [
        "~deepseek/deepseek-flash-latest",
        "~deepseek/deepseek-pro-latest",
        "deepseek/deepseek-v4.1-flash-1017",
        "deepseek/deepseek-v4-pro-0813",
        "deepseek/deepseek-v3.2",
    ];
    const FLASH: &str = "~deepseek/deepseek-flash-latest";
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert_eq!(store.settings().openrouter.models, SHIPPED);
    assert_eq!(store.settings().openrouter.small_model, FLASH);
    let schema = molf_settings::schema::document_schema::<GuiSettings>(Platform::Linux);
    assert_eq!(schema["$defs"]["OpenRouter"]["properties"]["models"]["default"], json!(SHIPPED));
    assert_eq!(schema["$defs"]["OpenRouter"]["properties"]["small_model"]["type"], "string");

    fs::write(&file, r#"{ "openrouter": { "models": ["deepseek/deepseek-v3.2"], "small_model": "x/y" } }"#).unwrap();
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert!(store.snapshot().problems.is_empty(), "{:?}", store.snapshot().problems);
    assert_eq!(store.settings().openrouter.models, ["deepseek/deepseek-v3.2"], "replaced, not added to");
    assert_eq!(store.settings().openrouter.small_model, "x/y");

    fs::write(&file, r#"{ "openrouter": { "models": "deepseek/deepseek-v3.2", "small_model": 3 } }"#).unwrap();
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);
    let mut bad: Vec<&str> = store.snapshot().problems.iter().filter_map(key).collect();
    bad.sort();
    assert_eq!(bad, ["openrouter.models", "openrouter.small_model"]);
    assert_eq!(store.settings().openrouter.models, SHIPPED, "a bad value keeps the default");
    assert_eq!(store.settings().openrouter.small_model, FLASH);
}

/// D459: more programs in the "+" menu, none unless the person names them,
/// each a label and the command line typed; one of another shape is said
/// and the list keeps its default.
#[test]
fn more_programs_for_the_plus_menu_are_the_persons_own() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert!(store.settings().agent.programs.is_empty());
    let schema = molf_settings::schema::document_schema::<GuiSettings>(Platform::Linux);
    assert_eq!(schema["$defs"]["Agent"]["properties"]["programs"]["default"], json!([]));

    fs::write(&file, r#"{ "agent": { "programs": [ { "label": "fleffy-agent", "command": "fleffy-agent" } ] } }"#)
        .unwrap();
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert!(store.snapshot().problems.is_empty(), "{:?}", store.snapshot().problems);
    let programs = &store.settings().agent.programs;
    assert_eq!(programs, &[gui::Program { label: "fleffy-agent".into(), command: "fleffy-agent".into() }]);
    assert_eq!(store.settings().agent.command, "claude --dangerously-skip-permissions", "the rest of the section kept");

    fs::write(&file, r#"{ "agent": { "programs": [ { "label": "x" } ] } }"#).unwrap();
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert_eq!(store.snapshot().problems.iter().filter_map(key).collect::<Vec<_>>(), ["agent.programs"]);
    assert!(store.settings().agent.programs.is_empty(), "a bad value keeps the default");
}

/// D460: the "+" leaves nothing out unless the person ticks it off; what
/// it leaves out is a list of words, kept as written next to the rest of
/// the section; a value of another shape is said and the list keeps its
/// default.
#[test]
fn the_plus_leaves_out_only_what_the_person_ticks_off() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert!(store.settings().agent.plus_hidden.is_empty());
    let schema = molf_settings::schema::document_schema::<GuiSettings>(Platform::Linux);
    assert_eq!(schema["$defs"]["Agent"]["properties"]["plus_hidden"]["default"], json!([]));
    assert_eq!(schema["$defs"]["Agent"]["properties"]["plus_hidden"]["type"], "array");

    fs::write(&file, r#"{ "agent": { "plus_hidden": ["codex", "program:fleffy-agent"] } }"#).unwrap();
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert!(store.snapshot().problems.is_empty(), "{:?}", store.snapshot().problems);
    assert_eq!(store.settings().agent.plus_hidden, ["codex", "program:fleffy-agent"]);
    assert_eq!(store.settings().agent.codex_command, "codex --dangerously-bypass-approvals-and-sandbox", "kept");
    assert!(store.settings().agent.plus_menu, "the rest of the section from the defaults");

    fs::write(&file, r#"{ "agent": { "plus_hidden": "codex" } }"#).unwrap();
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert_eq!(store.snapshot().problems.iter().filter_map(key).collect::<Vec<_>>(), ["agent.plus_hidden"]);
    assert!(store.settings().agent.plus_hidden.is_empty(), "a bad value keeps the default");
}

/// D380: a sound for a finished turn and one for a question, Glass and
/// Ping unless the person says otherwise, at a volume of their own; a path
/// that names no audio file, or a volume out of range, keeps the default.
#[test]
fn each_note_has_its_sound_and_the_sounds_a_volume() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    let store = Store::<GuiSettings>::open(&file, Platform::MacOs);
    let agent = &store.settings().agent;
    assert_eq!(agent.sounds.done, gui::Sound::Named("Glass".into()));
    assert_eq!(agent.sounds.waiting, gui::Sound::Named("Ping".into()));
    assert_eq!(agent.volume.get(), 0.6);
    let schema = molf_settings::schema::document_schema::<GuiSettings>(Platform::MacOs);
    assert_eq!(schema["$defs"]["Sounds"]["properties"]["done"]["default"], "Glass");
    assert_eq!(schema["$defs"]["Agent"]["properties"]["volume"]["maximum"], 1);

    fs::write(
        &file,
        r#"{ "agent": { "sounds": { "done": "~/Sounds/peon.wav", "waiting": "none" }, "volume": 0.25 } }"#,
    )
    .unwrap();
    let store = Store::<GuiSettings>::open(&file, Platform::MacOs);
    assert!(store.snapshot().problems.is_empty(), "{:?}", store.snapshot().problems);
    let agent = &store.settings().agent;
    assert_eq!(agent.sounds.done, gui::Sound::File("~/Sounds/peon.wav".into()));
    assert_eq!(agent.sounds.waiting, gui::Sound::None);
    assert_eq!(agent.volume.get(), 0.25);

    fs::write(&file, r#"{ "agent": { "sounds": { "done": "~/notes.txt", "waiting": "" }, "volume": 2 } }"#).unwrap();
    let store = Store::<GuiSettings>::open(&file, Platform::MacOs);
    let mut bad: Vec<&str> = store.snapshot().problems.iter().filter_map(key).collect();
    bad.sort_unstable();
    assert_eq!(bad, ["agent.sounds.done", "agent.sounds.waiting", "agent.volume"]);
    let agent = &store.settings().agent;
    assert_eq!(agent.sounds.done, gui::Sound::Named("Glass".into()), "the default stands");
    assert_eq!(agent.volume.get(), 0.6);
}

/// D381: the one `agent.sound` of before is read as both sounds, so a
/// person who silenced flof stays silenced; no problem is said, and a
/// sound the file sets itself wins over the old key.
#[test]
fn the_old_single_sound_is_read_as_both() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    fs::write(&file, "{\n  \"agent\": { \"sound\": \"none\" }\n}").unwrap();
    let store = Store::<GuiSettings>::open(&file, Platform::MacOs);
    assert!(store.snapshot().problems.is_empty(), "{:?}", store.snapshot().problems);
    assert_eq!(store.settings().agent.sounds.done, gui::Sound::None);
    assert_eq!(store.settings().agent.sounds.waiting, gui::Sound::None);
    assert_eq!(store.snapshot().source_of("agent.sounds.waiting"), Source::User);

    fs::write(&file, r#"{ "agent": { "sound": "system", "sounds": { "waiting": "Hero" } } }"#).unwrap();
    let store = Store::<GuiSettings>::open(&file, Platform::MacOs);
    assert!(store.snapshot().problems.is_empty(), "{:?}", store.snapshot().problems);
    assert_eq!(store.settings().agent.sounds.done, gui::Sound::System);
    assert_eq!(store.settings().agent.sounds.waiting, gui::Sound::Named("Hero".into()));

    // The settings window takes the old key out as it writes the new ones,
    // the comments around it kept.
    fs::write(&file, "{\n  // quiet, please\n  \"agent\": { \"sound\": \"none\" }\n}\n").unwrap();
    let mut store = Store::<GuiSettings>::open(&file, Platform::MacOs);
    let revision = store.snapshot().revision;
    store
        .apply(
            revision,
            &[
                Edit::remove(&["agent", "sound"]),
                set("agent.sounds.done", json!("Hero")),
                set("agent.sounds.waiting", json!("none")),
            ],
        )
        .unwrap();
    let text = fs::read_to_string(&file).unwrap();
    assert!(!text.contains("\"sound\""), "{text}");
    assert!(text.contains("// quiet, please"), "{text}");
    assert_eq!(store.settings().agent.sounds.done, gui::Sound::Named("Hero".into()));
    assert_eq!(store.settings().agent.sounds.waiting, gui::Sound::None);
}

#[test]
fn projects_go_into_the_file_and_come_back_the_same() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    let text = r##"{
  // mine
  "hosts": ["devbox"],
  "projects": [
    { "name": "app", "host": "devbox", "path": "/srv/app", "worktrees": ["/srv/app-fix", "/srv/app-*"] },
    { "name": "site", "path": "~/site", "color": "#EC4899", "icon": "sparkles" }
  ]
}
"##;
    fs::write(&file, text).unwrap();
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert!(store.snapshot().problems.is_empty(), "{:?}", store.snapshot().problems);
    let projects = store.settings().projects.clone();
    assert_eq!(projects.len(), 2);
    assert_eq!((projects[0].host.as_deref(), projects[0].worktrees.len()), (Some("devbox"), 2));
    assert_eq!((projects[1].host.as_deref(), projects[1].color.map(|c| c.rgb())), (None, Some(0xec4899)));
    assert_eq!(projects[1].icon.as_deref(), Some("sparkles"));

    let revision = store.snapshot().revision;
    let mut more = projects.clone();
    more.push(gui::Project {
        name: "notes".into(),
        host: None,
        path: "/notes".into(),
        worktrees: Vec::new(),
        color: None,
        icon: None,
    });
    store.apply(revision, &[Edit::set(&["projects"], &more)]).unwrap();
    let written = fs::read_to_string(&file).unwrap();
    assert!(written.contains("// mine"), "{written}");
    assert!(!written.contains("\"worktrees\": []"), "nothing optional is written empty:\n{written}");
    assert_eq!(store.settings().projects, more);
    let reread = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert_eq!(reread.settings().projects, more, "the file says what was written");
}

#[test]
fn an_editor_that_got_there_first_wins_and_the_interface_is_told() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    fs::write(&file, OWNED).unwrap();
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);
    let seen_by_the_interface = store.snapshot().revision;

    // The person saves from their editor while the settings tab is open.
    let from_editor = OWNED.replace("\"font_size\": 15", "\"font_size\": 22");
    fs::write(&file, &from_editor).unwrap();

    let error = store.apply(seen_by_the_interface, &[set("terminal.font_size", json!(16))]).unwrap_err();
    let ApplyError::Conflict(current) = error else { panic!("expected a conflict") };
    assert_eq!(fs::read_to_string(&file).unwrap(), from_editor, "the editor's text is untouched");
    assert_eq!(current.values["terminal"]["font_size"], 22, "the conflict shows the new value");
    assert_eq!(store.settings().terminal.font_size.get(), 22.0);

    // Having looked at it, the person repeats the change.
    store.apply(current.revision, &[set("terminal.font_size", json!(16))]).unwrap();
    assert_eq!(store.settings().terminal.font_size.get(), 16.0);
}

#[test]
fn a_problem_the_person_already_has_does_not_block_other_edits() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    fs::write(&file, r#"{ "terminal": { "cursor": "beam" } }"#).unwrap();
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);
    let revision = store.snapshot().revision;
    store.apply(revision, &[set("terminal.confirm_multiline_paste", json!(false))]).unwrap();
    assert!(!store.settings().terminal.confirm_multiline_paste);
    assert_eq!(store.snapshot().problems.len(), 1);
}

#[test]
fn a_file_somebody_is_typing_in_is_not_restructured() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    fs::write(&file, "{ \"terminal\": { ").unwrap();
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);
    let revision = store.snapshot().revision;
    let error = store.apply(revision, &[set("terminal.confirm_multiline_paste", json!(false))]).unwrap_err();
    assert!(matches!(error, ApplyError::Broken(_)), "{error:?}");
    assert_eq!(fs::read_to_string(&file).unwrap(), "{ \"terminal\": { ");
}

#[cfg(unix)]
#[test]
fn a_denied_write_is_an_error_and_not_a_saved_value() {
    let temp = tempfile::tempdir().unwrap();
    if !permissions_are_enforced(temp.path()) {
        return;
    }
    let config = temp.path().join("config");
    fs::create_dir(&config).unwrap();
    let file = config.join("settings.json");
    fs::write(&file, OWNED).unwrap();
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);
    let before = store.snapshot().clone();

    fs::set_permissions(&config, fs::Permissions::from_mode(0o555)).unwrap();
    let result = store.apply(before.revision, &[set("terminal.font_size", json!(16))]).map(|_| ());
    fs::set_permissions(&config, fs::Permissions::from_mode(0o755)).unwrap();

    assert!(matches!(result, Err(ApplyError::Io(_))), "{result:?}");
    assert_eq!(fs::read_to_string(&file).unwrap(), OWNED);
    assert_eq!(*store.snapshot(), before, "nothing is shown as saved");
    assert_eq!(store.settings().terminal.font_size.get(), 15.0);
    assert_eq!(fs::read_dir(&config).unwrap().count(), 1, "no temporary left behind");
}

// --- the file changing under us (S11) --------------------------------------

#[test]
fn deleting_the_file_is_an_explicit_return_to_the_defaults() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    fs::write(&file, OWNED).unwrap();
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert_eq!(store.settings().terminal.font_size.get(), 15.0);

    fs::remove_file(&file).unwrap();
    assert!(store.reload());
    assert_eq!(store.snapshot().revision, Revision::Absent);
    assert_eq!(store.settings().terminal.font_size.get(), 13.0);
    assert!(store.snapshot().overridden.is_empty());
    assert!(store.snapshot().problems.is_empty(), "a deleted file is not an error");
}

#[cfg(unix)]
#[test]
fn an_unreadable_file_keeps_the_last_valid_configuration() {
    let temp = tempfile::tempdir().unwrap();
    if !permissions_are_enforced(temp.path()) {
        return;
    }
    let file = temp.path().join("settings.json");
    fs::write(&file, OWNED).unwrap();
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);

    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    assert!(store.reload());
    assert_eq!(store.settings().terminal.font_size.get(), 15.0);
    assert!(matches!(store.snapshot().problems[0].kind, ProblemKind::Read { .. }));
    assert!(!store.reload(), "unreadable twice is one state");

    let result =
        store.apply(Revision::Unreadable, &[set("terminal.confirm_multiline_paste", json!(false))]).map(|_| ());
    assert!(matches!(result, Err(ApplyError::Io(_))), "{result:?}");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
}

#[test]
fn our_own_write_coming_back_is_not_a_change() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);
    store.apply(Revision::Absent, &[set("terminal.confirm_multiline_paste", json!(false))]).unwrap();

    // What the watch will deliver a moment later.
    assert!(!store.ingest(Content::read(&file)));
    assert!(!store.reload());
}

/// An edit written off the owner's thread comes back after the watch has
/// already seen an editor's later save: the store keeps what the disk holds,
/// not what the edit wrote.
#[test]
fn a_background_edit_settled_after_a_later_save_keeps_the_later_save() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    fs::write(&file, OWNED).unwrap();
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);

    let written = store.edit(store.snapshot().revision, vec![set("terminal.font_size", json!(16))]).run();
    let from_editor = OWNED.replace("\"font_size\": 15", "\"font_size\": 22");
    fs::write(&file, &from_editor).unwrap();
    // The watch sees the editor's save before the edit is settled.
    store.ingest(Content::read(&file));

    store.settle(written).unwrap();
    assert_eq!(store.settings().terminal.font_size.get(), 22.0);
    assert_eq!(fs::read_to_string(&file).unwrap(), from_editor);
}

#[test]
fn automatic_account_thresholds_default_to_95_and_validate_percent_ranges() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("daemon.json");
    let store = Store::<DaemonSettings>::open(&file, Platform::Linux);
    assert_eq!(store.settings().accounts.auto_switch_at.get(), 95.0);
    assert_eq!(store.settings().accounts.codex_auto_switch_at.get(), 95.0);
    fs::write(&file, r#"{"accounts":{"auto_switch_at":0,"codex_auto_switch_at":72.5}}"#).unwrap();
    let store = Store::<DaemonSettings>::open(&file, Platform::Linux);
    assert!(store.snapshot().problems.is_empty());
    assert_eq!(store.settings().accounts.auto_switch_at.get(), 0.0);
    assert_eq!(store.settings().accounts.codex_auto_switch_at.get(), 72.5);
    fs::write(&file, r#"{"accounts":{"auto_switch_at":101,"codex_auto_switch_at":-1}}"#).unwrap();
    let store = Store::<DaemonSettings>::open(&file, Platform::Linux);
    assert_eq!(store.snapshot().problems.len(), 2);
    assert_eq!(store.settings().accounts.auto_switch_at.get(), 95.0);
}

#[test]
fn project_workspaces_default_on_and_accept_only_the_two_modes() {
    use molf_settings::gui::Workspaces;
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert_eq!(store.settings().sidebar.workspaces, Workspaces::Projects);
    fs::write(&file, r#"{"sidebar":{"workspaces":"off"}}"#).unwrap();
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert!(store.snapshot().problems.is_empty());
    assert_eq!(store.settings().sidebar.workspaces, Workspaces::Off);
    fs::write(&file, r#"{"sidebar":{"workspaces":"worktrees"}}"#).unwrap();
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert_eq!(store.snapshot().problems.len(), 1);
    assert_eq!(store.settings().sidebar.workspaces, Workspaces::Projects);
}
