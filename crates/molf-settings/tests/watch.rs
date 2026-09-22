//! S11 against a real directory and a real watcher.

#![cfg(feature = "watch")]

use std::{
    fs,
    path::Path,
    sync::mpsc::{Receiver, channel},
    time::Duration,
};

use molf_settings::{Content, GuiSettings, Platform, Store, Watch, file};
use serde_json::json;

const DEBOUNCE: Duration = Duration::from_millis(40);
const PATIENCE: Duration = Duration::from_secs(5);
const QUIET: Duration = Duration::from_millis(400);

fn start(directory: &Path, names: &[&str]) -> (Watch, Receiver<(String, Content)>) {
    let (sender, receiver) = channel();
    let watch = Watch::start(directory, names, DEBOUNCE, move |name, content| {
        let _ = sender.send((name.to_string(), content));
    })
    .unwrap();
    (watch, receiver)
}

/// How most editors save: a temporary beside the file, renamed over it.
fn rename_save(path: &Path, text: &str) {
    let temporary = path.with_extension("swp");
    fs::write(&temporary, text).unwrap();
    fs::rename(&temporary, path).unwrap();
}

#[test]
fn rename_saves_keep_arriving() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    fs::write(&file, "{}").unwrap();
    let (_watch, changes) = start(temp.path(), &["settings.json", "keymap.json"]);

    // A watch on the inode would see the first of these and then nothing.
    for size in [14, 15, 16] {
        let text = json!({ "terminal": { "font_size": size } }).to_string();
        rename_save(&file, &text);
        let (name, content) = changes
            .recv_timeout(PATIENCE)
            .expect("a save went unnoticed");
        assert_eq!(name, "settings.json");
        assert_eq!(content, Content::Text(text));
    }
}

#[test]
fn appearing_disappearing_and_the_neighbour_file() {
    let temp = tempfile::tempdir().unwrap();
    let (_watch, changes) = start(temp.path(), &["settings.json", "keymap.json"]);

    fs::write(temp.path().join("keymap.json"), "{}").unwrap();
    let (name, content) = changes.recv_timeout(PATIENCE).unwrap();
    assert_eq!(
        (name.as_str(), content),
        ("keymap.json", Content::Text("{}".to_string()))
    );

    fs::remove_file(temp.path().join("keymap.json")).unwrap();
    let (name, content) = changes.recv_timeout(PATIENCE).unwrap();
    assert_eq!((name.as_str(), content), ("keymap.json", Content::Absent));

    fs::write(temp.path().join("unrelated.txt"), "x").unwrap();
    assert!(
        changes.recv_timeout(QUIET).is_err(),
        "other files are not ours"
    );
}

#[test]
fn a_save_that_changes_nothing_is_not_reported() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    fs::write(&file, "{ }").unwrap();
    let (_watch, changes) = start(temp.path(), &["settings.json"]);

    rename_save(&file, "{ }");
    assert!(changes.recv_timeout(QUIET).is_err());
}

#[test]
fn the_watch_creates_a_missing_directory() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("not").join("yet");
    let (_watch, changes) = start(&directory, &["settings.json"]);
    fs::write(directory.join("settings.json"), "{}").unwrap();
    assert!(changes.recv_timeout(PATIENCE).is_ok());
}

#[test]
fn an_edit_from_the_interface_and_a_save_from_an_editor() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);
    let (_watch, changes) = start(temp.path(), &["settings.json"]);

    // The interface writes. The watch sees a new file, as it must — but the
    // store already holds that content, so nothing is applied twice.
    store
        .apply(
            file::ABSENT,
            &[molf_settings::Edit::Set {
                path: vec!["terminal".to_string(), "confirm_multiline_paste".to_string()],
                value: json!(true),
            }],
        )
        .unwrap();
    let (_, content) = changes.recv_timeout(PATIENCE).unwrap();
    assert!(
        !store.ingest(content),
        "our own write is deduplicated by content"
    );

    // An editor writes. That is a change.
    let text = fs::read_to_string(&file).unwrap().replace("true", "false");
    rename_save(&file, &text);
    let (_, content) = changes.recv_timeout(PATIENCE).unwrap();
    assert!(store.ingest(content));
    assert!(!store.settings().terminal.confirm_multiline_paste);
}
