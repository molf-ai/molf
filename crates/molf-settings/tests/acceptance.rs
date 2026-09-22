//! The acceptance list of `docs/spec/settings.md`, as far as it can be checked
//! without a window or a daemon.

use std::{fs, os::unix::fs::PermissionsExt, path::Path};

use molf_settings::{
    ApplyError, Content, DaemonSettings, Document, Edit, GuiSettings, Platform, ProblemKind, Rule,
    Source, Store, document, file,
    gui::{Cursor, Mode, Side},
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

fn path(dotted: &str) -> Vec<String> {
    dotted.split('.').map(str::to_string).collect()
}

fn set(dotted: &str, value: serde_json::Value) -> Edit {
    Edit::Set {
        path: path(dotted),
        value,
    }
}

fn reset(dotted: &str) -> Edit {
    Edit::Reset { path: path(dotted) }
}

/// Whether permission bits mean anything to this process. They do not for
/// root, and then the "denied" tests have nothing to check.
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

    assert_eq!(gui.snapshot().revision, file::ABSENT);
    assert!(gui.snapshot().problems.is_empty());
    assert!(gui.snapshot().overridden.is_empty());
    assert_eq!(gui.settings().terminal.font_family, "Lilex");
    assert_eq!(gui.settings().sidebar.side, Side::Left);
    assert_eq!(
        gui.snapshot().source_of("terminal.font_size"),
        Source::Default
    );

    assert!(daemon.snapshot().problems.is_empty());
    assert_eq!(daemon.settings().terminal.scrollback, 10_000);
    assert_eq!(daemon.settings().idle_exit_seconds, 1);
    assert!(
        !temp.path().join("settings.json").exists(),
        "reading creates nothing"
    );
}

#[test]
fn defaults_of_both_platforms_fit_the_types() {
    for platform in Platform::ALL {
        let temp = tempfile::tempdir().unwrap();
        let gui = Store::<GuiSettings>::open(temp.path().join("settings.json"), platform);
        let daemon = Store::<DaemonSettings>::open(temp.path().join("daemon.json"), platform);
        assert!(
            gui.snapshot().problems.is_empty(),
            "{platform:?}: {:?}",
            gui.snapshot().problems
        );
        assert!(daemon.snapshot().problems.is_empty(), "{platform:?}");

        let knob = gui.snapshot().values["terminal"].get("primary_selection");
        match platform {
            Platform::Linux => {
                assert_eq!(knob, Some(&json!(true)));
                assert!(gui.settings().terminal.primary_selection);
            }
            Platform::MacOs => {
                assert_eq!(knob, None, "no dead knob on macOS");
                assert!(!gui.settings().terminal.primary_selection);
            }
        }
    }
}

#[test]
fn the_emergency_default_is_not_a_second_catalogue() {
    let temp = tempfile::tempdir().unwrap();
    let gui = Store::<GuiSettings>::open(temp.path().join("settings.json"), Platform::current());
    let daemon =
        Store::<DaemonSettings>::open(temp.path().join("daemon.json"), Platform::current());
    assert_eq!(*gui.settings(), GuiSettings::default());
    assert_eq!(*daemon.settings(), DaemonSettings::default());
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
  "appearance": { "mode": "dark" }
}"#,
    )
    .unwrap();
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);

    assert_eq!(store.settings().terminal.cursor, Cursor::Bar);
    assert_eq!(store.settings().appearance.mode, Mode::Dark);
    assert_eq!(
        store.settings().terminal.font_size,
        13.0,
        "the key's built-in default"
    );
    assert_eq!(store.settings().sidebar.side, Side::Left);

    let problems = &store.snapshot().problems;
    assert_eq!(problems.len(), 2, "{problems:?}");
    let size = problems
        .iter()
        .find(|p| p.key.as_deref() == Some("terminal.font_size"))
        .unwrap();
    assert_eq!(
        (size.kind, size.line, size.column),
        (ProblemKind::Value, 3, 5)
    );
    let side = problems
        .iter()
        .find(|p| p.key.as_deref() == Some("sidebar.side"))
        .unwrap();
    assert_eq!(side.line, 6);
    assert_eq!(store.snapshot().source_of("terminal.cursor"), Source::User);
    assert_eq!(store.snapshot().source_of("terminal.bell"), Source::Default);
}

// --- last valid configuration (S7) ----------------------------------------

#[test]
fn a_broken_live_file_keeps_the_last_valid_configuration() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    fs::write(
        &file,
        r#"{ "terminal": { "font_size": 17 }, "appearance": { "mode": "dark" } }"#,
    )
    .unwrap();
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert_eq!(store.settings().terminal.font_size, 17.0);

    // The person is half way through typing a new key.
    fs::write(
        &file,
        "{ \"terminal\": { \"font_size\": 17 },\n  \"appearance\": { \"mode\": \n",
    )
    .unwrap();
    assert!(store.reload());
    assert_eq!(store.settings().terminal.font_size, 17.0, "not reset to 13");
    assert_eq!(
        store.settings().appearance.mode,
        Mode::Dark,
        "not reset to system"
    );
    assert_eq!(
        store.snapshot().source_of("terminal.font_size"),
        Source::User
    );
    let problems = &store.snapshot().problems;
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].kind, ProblemKind::Syntax);
    assert!(problems[0].line >= 2, "{problems:?}");

    fs::write(
        &file,
        r#"{ "terminal": { "font_size": 17 }, "appearance": { "mode": "light" } }"#,
    )
    .unwrap();
    assert!(store.reload());
    assert_eq!(store.settings().appearance.mode, Mode::Light);
    assert!(store.snapshot().problems.is_empty());
}

#[test]
fn a_broken_file_on_first_start_is_the_defaults_and_a_problem() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("daemon.json");
    fs::write(&file, "{ \"log_level\": \"debug\", ").unwrap();
    let store = Store::<DaemonSettings>::open(&file, Platform::Linux);
    assert_eq!(*store.settings(), DaemonSettings::default());
    assert_eq!(store.snapshot().problems[0].kind, ProblemKind::Syntax);
}

#[test]
fn a_bad_value_in_a_live_file_keeps_that_keys_last_valid_value() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("daemon.json");
    fs::write(
        &file,
        r#"{ "terminal": { "shell": "/bin/zsh" }, "log_level": "debug" }"#,
    )
    .unwrap();
    let mut store = Store::<DaemonSettings>::open(&file, Platform::Linux);
    assert_eq!(store.settings().terminal.shell.as_deref(), Some("/bin/zsh"));

    fs::write(
        &file,
        r#"{ "terminal": { "shell": "" }, "log_level": "trace" }"#,
    )
    .unwrap();
    store.reload();
    assert_eq!(
        store.settings().terminal.shell.as_deref(),
        Some("/bin/zsh"),
        "last valid, not the default"
    );
    assert_eq!(store.snapshot().values["terminal"]["shell"], "/bin/zsh");
    assert_eq!(
        store.snapshot().values["log_level"],
        "trace",
        "the other keys apply"
    );
    let problems = &store.snapshot().problems;
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].key.as_deref(), Some("terminal.shell"));

    fs::write(&file, r#"{ "terminal": { "shell": 4 } }"#).unwrap();
    store.reload();
    assert_eq!(
        store.settings().terminal.shell.as_deref(),
        Some("/bin/zsh"),
        "a type error is no different"
    );
}

#[test]
fn a_palette_is_accepted_or_rejected_whole() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    let good: Vec<String> = (0..16).map(|index| format!("#0000{index:02x}")).collect();
    fs::write(
        &file,
        json!({ "terminal": { "palette": good } }).to_string(),
    )
    .unwrap();
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert_eq!(
        store.settings().terminal.palette.as_ref().unwrap().len(),
        16
    );

    let mut bad = good.clone();
    bad[7] = "red".to_string();
    fs::write(
        &file,
        json!({ "terminal": { "palette": bad, "cursor": "underline" } }).to_string(),
    )
    .unwrap();
    store.reload();
    assert_eq!(
        store.settings().terminal.palette.as_ref(),
        Some(&good),
        "the last valid sixteen"
    );
    assert_eq!(store.settings().terminal.cursor, Cursor::Underline);
    assert_eq!(
        store.snapshot().problems[0].key.as_deref(),
        Some("terminal.palette")
    );

    fs::write(
        &file,
        json!({ "terminal": { "palette": ["#000000"] } }).to_string(),
    )
    .unwrap();
    store.reload();
    assert_eq!(store.settings().terminal.palette.as_ref(), Some(&good));
}

/// A document with a genuine invariant across two keys, to pin down what
/// "the dependent set is rejected together" means.
#[derive(Debug, Clone, PartialEq, Default, Deserialize, JsonSchema)]
struct Limits {
    low: u32,
    high: u32,
    label: String,
}

impl Document for Limits {
    const FILE_NAME: &'static str = "limits.json";
    const DEFAULTS: &'static str = r#"{ "low": 1, "high": 10, "label": "default" }"#;
    const TITLE: &'static str = "limits";

    fn rules() -> &'static [Rule<Self>] {
        &[Rule {
            keys: &["low", "high"],
            check: |limits| {
                if limits.low <= limits.high {
                    Ok(())
                } else {
                    Err("low is above high".to_string())
                }
            },
        }]
    }
}

#[test]
fn dependent_keys_fall_back_together() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("limits.json");

    // First start: each key is fine alone, the pair is not. Taking `low` from
    // the file and `high` from the defaults would be a state nobody wrote.
    fs::write(&file, r#"{ "low": 50, "label": "mine" }"#).unwrap();
    let mut store = Store::<Limits>::open(&file, Platform::Linux);
    assert_eq!((store.settings().low, store.settings().high), (1, 10));
    assert_eq!(
        store.settings().label,
        "mine",
        "keys outside the set still apply"
    );
    let problems = &store.snapshot().problems;
    assert_eq!(
        problems.len(),
        1,
        "only the key the person wrote is reported: {problems:?}"
    );
    assert_eq!(problems[0].key.as_deref(), Some("low"));

    fs::write(&file, r#"{ "low": 50, "high": 60 }"#).unwrap();
    store.reload();
    assert_eq!((store.settings().low, store.settings().high), (50, 60));

    // Live: the pair goes back to its last valid values, as a pair.
    fs::write(&file, r#"{ "low": 50, "high": 20 }"#).unwrap();
    store.reload();
    assert_eq!((store.settings().low, store.settings().high), (50, 60));
    assert_eq!(store.snapshot().problems.len(), 2);

    // And the interface cannot write half of a broken pair either.
    fs::write(&file, r#"{ "low": 50, "high": 60 }"#).unwrap();
    store.reload();
    let revision = store.snapshot().revision.clone();
    let error = store
        .apply(&revision, &[set("high", json!(5))])
        .unwrap_err();
    assert!(matches!(error, ApplyError::Invalid(_)), "{error:?}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        r#"{ "low": 50, "high": 60 }"#
    );
    store
        .apply(&revision, &[set("high", json!(5)), set("low", json!(2))])
        .unwrap();
    assert_eq!((store.settings().low, store.settings().high), (2, 5));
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
    assert!(
        problems
            .iter()
            .all(|problem| problem.kind == ProblemKind::UnknownKey)
    );
    assert!(
        problems[0].message.contains("did you mean `font_size`"),
        "{problems:?}"
    );
    assert_eq!((problems[0].line, problems[0].column), (2, 17));
    assert!(
        problems[1].message.contains("did you mean `appearance`"),
        "{problems:?}"
    );
    assert_eq!(
        store.snapshot().values["some-plugin"]["anything"],
        json!([1, 2, 3])
    );
}

#[test]
fn a_key_of_the_other_platform_is_not_a_typo() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    fs::write(&file, r#"{ "terminal": { "primary_selection": false } }"#).unwrap();
    let store = Store::<GuiSettings>::open(&file, Platform::MacOs);
    assert!(
        store.snapshot().problems.is_empty(),
        "one file shared by two machines"
    );
}

// --- writing (S8–S10) ------------------------------------------------------

#[test]
fn the_first_edit_creates_the_file_with_its_schema_line() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("config").join("settings.json");
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);

    let snapshot = store
        .apply(file::ABSENT, &[set("sidebar.side", json!("right"))])
        .unwrap()
        .clone();
    let text = fs::read_to_string(&file).unwrap();
    assert!(
        text.starts_with("{\n  \"$schema\": \"./schemas/settings.json\","),
        "{text}"
    );
    assert_eq!(snapshot.revision, molf_settings::revision_of(&text));
    assert_eq!(snapshot.overridden, vec!["sidebar.side".to_string()]);
    assert_eq!(store.settings().sidebar.side, Side::Right);
}

#[test]
fn resetting_in_a_file_that_does_not_exist_creates_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);
    store.apply(file::ABSENT, &[reset("sidebar.side")]).unwrap();
    assert!(!file.exists());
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
    let revision = store.snapshot().revision.clone();

    store
        .apply(
            &revision,
            &[
                set("terminal.font_size", json!(16)),
                set("terminal.confirm_multiline_paste", json!(false)),
            ],
        )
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
    assert_eq!(store.settings().terminal.font_size, 16.0);
}

#[test]
fn reset_removes_the_override_and_the_default_comes_back() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    fs::write(&file, OWNED).unwrap();
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);
    let revision = store.snapshot().revision.clone();

    store
        .apply(&revision, &[reset("terminal.font_size")])
        .unwrap();
    let text = fs::read_to_string(&file).unwrap();
    assert!(!text.contains("font_size"), "{text}");
    assert!(
        !text.contains("13"),
        "the default is not written in: {text}"
    );
    assert!(text.contains("from_the_future"), "{text}");
    assert_eq!(store.settings().terminal.font_size, 13.0);
    assert_eq!(
        store.snapshot().source_of("terminal.font_size"),
        Source::Default
    );
}

#[test]
fn an_editor_that_got_there_first_wins_and_the_interface_is_told() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    fs::write(&file, OWNED).unwrap();
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);
    let seen_by_the_interface = store.snapshot().revision.clone();

    // The person saves from their editor while the settings tab is open.
    let from_editor = OWNED.replace("\"font_size\": 15", "\"font_size\": 22");
    fs::write(&file, &from_editor).unwrap();

    let error = store
        .apply(
            &seen_by_the_interface,
            &[set("terminal.font_size", json!(16))],
        )
        .unwrap_err();
    let ApplyError::Conflict(current) = error else {
        panic!("expected a conflict")
    };
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        from_editor,
        "the editor's text is untouched"
    );
    assert_eq!(
        current.values["terminal"]["font_size"], 22,
        "the conflict shows the new value"
    );
    assert_eq!(store.settings().terminal.font_size, 22.0);

    // Having looked at it, the person repeats the change.
    store
        .apply(&current.revision, &[set("terminal.font_size", json!(16))])
        .unwrap();
    assert_eq!(store.settings().terminal.font_size, 16.0);
}

#[test]
fn an_invalid_edit_is_refused_before_anything_is_written() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    fs::write(&file, OWNED).unwrap();
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);
    let revision = store.snapshot().revision.clone();

    for edit in [
        set("terminal.font_size", json!(-1)),
        set("terminal.cursor", json!("beam")),
        set("terminal.font_sise", json!(14)),
    ] {
        let error = store.apply(&revision, &[edit]).unwrap_err();
        assert!(matches!(error, ApplyError::Invalid(_)), "{error:?}");
    }
    assert_eq!(fs::read_to_string(&file).unwrap(), OWNED);
    assert_eq!(store.settings().terminal.font_size, 15.0);
}

#[test]
fn a_problem_the_person_already_has_does_not_block_other_edits() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    fs::write(&file, r#"{ "terminal": { "cursor": "beam" } }"#).unwrap();
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);
    let revision = store.snapshot().revision.clone();
    store
        .apply(&revision, &[set("terminal.confirm_multiline_paste", json!(false))])
        .unwrap();
    assert!(!store.settings().terminal.confirm_multiline_paste);
    assert_eq!(store.snapshot().problems.len(), 1);
}

#[test]
fn a_file_somebody_is_typing_in_is_not_restructured() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    fs::write(&file, "{ \"terminal\": { ").unwrap();
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);
    let revision = store.snapshot().revision.clone();
    let error = store
        .apply(&revision, &[set("terminal.confirm_multiline_paste", json!(false))])
        .unwrap_err();
    assert!(matches!(error, ApplyError::Broken(_)), "{error:?}");
    assert_eq!(fs::read_to_string(&file).unwrap(), "{ \"terminal\": { ");
}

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
    let result = store
        .apply(&before.revision, &[set("terminal.font_size", json!(16))])
        .map(|_| ());
    fs::set_permissions(&config, fs::Permissions::from_mode(0o755)).unwrap();

    assert!(matches!(result, Err(ApplyError::Io(_))), "{result:?}");
    assert_eq!(fs::read_to_string(&file).unwrap(), OWNED);
    assert_eq!(*store.snapshot(), before, "nothing is shown as saved");
    assert_eq!(store.settings().terminal.font_size, 15.0);
    assert_eq!(
        fs::read_dir(&config).unwrap().count(),
        1,
        "no temporary left behind"
    );
}

// --- the file changing under us (S11) --------------------------------------

#[test]
fn deleting_the_file_is_an_explicit_return_to_the_defaults() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    fs::write(&file, OWNED).unwrap();
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);
    assert_eq!(store.settings().terminal.font_size, 15.0);

    fs::remove_file(&file).unwrap();
    assert!(store.reload());
    assert_eq!(store.snapshot().revision, file::ABSENT);
    assert_eq!(store.settings().terminal.font_size, 13.0);
    assert!(store.snapshot().overridden.is_empty());
    assert!(
        store.snapshot().problems.is_empty(),
        "a deleted file is not an error"
    );
}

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
    assert_eq!(store.settings().terminal.font_size, 15.0);
    assert_eq!(store.snapshot().problems[0].kind, ProblemKind::Read);
    assert!(!store.reload(), "unreadable twice is one state");

    let result = store
        .apply(file::UNREADABLE, &[set("terminal.confirm_multiline_paste", json!(false))])
        .map(|_| ());
    assert!(matches!(result, Err(ApplyError::Io(_))), "{result:?}");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
}

#[test]
fn our_own_write_coming_back_is_not_a_change() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);
    store
        .apply(file::ABSENT, &[set("terminal.confirm_multiline_paste", json!(false))])
        .unwrap();

    // What the watch will deliver a moment later.
    assert!(!store.ingest(Content::read(&file)));
    assert!(!store.reload());
}
