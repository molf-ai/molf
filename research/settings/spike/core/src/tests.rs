//! What the layers do, and what happens to a file with a mistake in it.

use std::{fs, time::Duration};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{Layer, Settings, edit, schema::Sections};

const DEFAULT: &str = include_str!("../../config/default.json");
const USER: &str = include_str!("../../config/user.json");
const PROJECT: &str = include_str!("../../config/project.json");
const SCM: &str = include_str!("../../plugins/scm.json");

#[derive(Debug, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct TerminalSettings {
    font_size: u32,
    font_family: String,
    scrollback_lines: u32,
    option_as_meta: bool,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            font_size: 14,
            font_family: "molf Mono".into(),
            scrollback_lines: 10_000,
            option_as_meta: false,
        }
    }
}

fn load(user: &str) -> Settings {
    Settings::load(&[(Layer::Default, DEFAULT), (Layer::User, user), (Layer::Project, PROJECT)])
}

#[test]
fn layers_merge_key_by_key() {
    let mut settings = load(USER);
    let terminal: TerminalSettings = settings.section("terminal");

    assert_eq!(terminal.font_size, 16, "user wins over default");
    assert_eq!(terminal.scrollback_lines, 50_000, "project wins over user");
    assert_eq!(terminal.font_family, "molf Mono", "untouched keys keep the default");
    assert!(settings.problems().is_empty(), "{:?}", settings.problems());
}

#[test]
fn every_value_knows_where_it_came_from() {
    let settings = load(USER);

    assert_eq!(settings.source_of("terminal.font_size"), Some(Layer::User));
    assert_eq!(settings.source_of("terminal.scrollback_lines"), Some(Layer::Project));
    assert_eq!(settings.source_of("terminal.font_family"), Some(Layer::Default));
    assert_eq!(settings.source_of("plugins.scm.remote"), Some(Layer::User));
}

#[test]
fn one_bad_key_does_not_reset_the_section() {
    let user = r#"{
      "terminal": {
        "font_size": "big",
        "option_as_meta": true
      }
    }"#;

    let mut settings = load(user);
    let terminal: TerminalSettings = settings.section("terminal");

    assert!(terminal.option_as_meta, "the good key in the same section still applies");
    assert_eq!(terminal.font_size, 14, "the bad one falls back to the default");
    assert_eq!(settings.problems().len(), 1, "{:?}", settings.problems());
    let problem = &settings.problems()[0];
    assert!(problem.message.contains("terminal.font_size"), "{}", problem.message);
    assert_eq!(problem.layer, Layer::User, "and it names the file to fix");
}

#[test]
fn an_unparsable_file_loses_only_itself() {
    let user = r#"{ "terminal": { "font_size": 16 "#;

    let mut settings = load(user);
    let terminal: TerminalSettings = settings.section("terminal");

    assert_eq!(settings.problems().len(), 1, "{:?}", settings.problems());
    assert_eq!(settings.problems()[0].layer, Layer::User);
    assert!(settings.problems()[0].line >= 1, "the problem has a place");
    assert_eq!(terminal.scrollback_lines, 50_000, "the project layer still applies");
    assert_eq!(terminal.font_size, 14, "and the default fills the hole");
}

#[test]
fn a_plugin_reads_its_own_settings() {
    let settings = load(USER);
    let scm = settings.plugin("scm").expect("the plugin has settings");

    assert_eq!(scm.get("remote").and_then(|value| value.as_str()), Some("upstream"));
    assert_eq!(scm.get("auto_fetch").and_then(|value| value.as_bool()), Some(true));
    assert!(settings.plugin("nothing-installed").is_none());
}

#[test]
fn the_schema_carries_both_halves() {
    let mut sections = Sections::default();
    sections.register::<TerminalSettings>("terminal");
    let manifest: serde_json::Value = serde_json::from_str(SCM).expect("manifest");
    sections.register_plugin("scm", manifest["settings"].clone());

    let schema = sections.build();
    let text = serde_json::to_string(&schema).expect("schema");

    assert!(text.contains("scrollback_lines"), "a core section is described");
    assert!(text.contains("auto_fetch"), "so is a plugin's");
}

#[test]
fn editing_keeps_the_comments() {
    let edited = edit::set(USER, "terminal.font_size", json!(18)).expect("edit");

    assert!(edited.contains("\"font_size\": 18"), "{edited}");
    assert!(edited.contains("// Bigger on this monitor."), "the comment survived");
    assert!(edited.contains("$schema"), "and so did everything else");

    // A key that was not there yet is appended, not written over the file.
    let added = edit::set(USER, "window.confirm_on_close", json!(false)).expect("edit");
    assert!(added.contains("confirm_on_close"), "{added}");
    assert!(added.contains("// Bigger on this monitor."), "still there");
}

#[test]
fn a_rename_over_the_file_is_still_a_change() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("settings.json");
    fs::write(&path, "{}").expect("write");

    let watcher = crate::watch::watch(
        directory.path(),
        vec!["settings.json".to_string()],
        Duration::from_millis(50),
    )
    .expect("watch");

    // Exactly how an editor saves: write a temporary, rename over the original.
    // A watch on the file itself would follow the old inode and hear nothing.
    let temporary = directory.path().join("settings.json.tmp");
    fs::write(&temporary, r#"{"terminal": {"font_size": 20}}"#).expect("write");
    fs::rename(&temporary, &path).expect("rename");

    let change = watcher
        .changes
        .recv_timeout(Duration::from_secs(5))
        .expect("the watcher noticed the rename");
    assert_eq!(change.file_name().unwrap(), "settings.json");
}

/// Numbers for `measurements.md`:
/// `cargo test --release measure -- --nocapture --ignored`
#[test]
#[ignore = "prints measurements, not an assertion"]
fn measure() {
    use std::time::Instant;

    // 1. The three real layers.
    let started = Instant::now();
    let mut settings = load(USER);
    let _: TerminalSettings = settings.section("terminal");
    println!("три слоя: {:.3} мс", started.elapsed().as_secs_f64() * 1000.0);

    // 2. A settings file the size of a heavily configured editor's: 200 keys
    //    across 20 sections, which is more than molf should ever have.
    let mut big = serde_json::Map::new();
    for section in 0..20 {
        let mut keys = serde_json::Map::new();
        for key in 0..10 {
            keys.insert(format!("key_{key}"), json!(key));
        }
        big.insert(format!("section_{section}"), json!(keys));
    }
    let big = serde_json::to_string_pretty(&json!(big)).expect("json");

    let started = Instant::now();
    let settings = Settings::load(&[(Layer::Default, DEFAULT), (Layer::User, &big)]);
    println!(
        "200 ключей в 20 секциях: {:.3} мс, путей в провенансе {}",
        started.elapsed().as_secs_f64() * 1000.0,
        settings.provenance_len()
    );

    // 3. Editing the file without losing its comments.
    let started = Instant::now();
    let rounds = 1000;
    for index in 0..rounds {
        std::hint::black_box(edit::set(USER, "terminal.font_size", json!(index)).expect("edit"));
    }
    println!(
        "правка одного значения с сохранением комментариев: {:.3} мс",
        started.elapsed().as_secs_f64() * 1000.0 / rounds as f64
    );

    // 4. The schema the editor completes from.
    let mut sections = Sections::default();
    sections.register::<TerminalSettings>("terminal");
    let manifest: serde_json::Value = serde_json::from_str(SCM).expect("manifest");
    sections.register_plugin("scm", manifest["settings"].clone());
    let started = Instant::now();
    let schema = serde_json::to_string(&sections.build()).expect("schema");
    println!(
        "схема: {} Б за {:.3} мс",
        schema.len(),
        started.elapsed().as_secs_f64() * 1000.0
    );

    // 5. How long a save takes to arrive, from rename to notification.
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("settings.json");
    fs::write(&path, "{}").expect("write");
    let watcher = crate::watch::watch(
        directory.path(),
        vec!["settings.json".to_string()],
        Duration::from_millis(50),
    )
    .expect("watch");

    let temporary = directory.path().join("settings.json.tmp");
    fs::write(&temporary, r#"{"terminal": {"font_size": 20}}"#).expect("write");
    let started = Instant::now();
    fs::rename(&temporary, &path).expect("rename");
    watcher.changes.recv_timeout(Duration::from_secs(5)).expect("change");
    println!(
        "от rename до уведомления (дебаунс 50 мс): {:.1} мс",
        started.elapsed().as_secs_f64() * 1000.0
    );
}
