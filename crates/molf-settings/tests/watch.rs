//! Watching settings files, against a real directory and a real watcher.

#![cfg(feature = "watch")]

#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, channel},
    time::Duration,
};

use molf_platform::Platform;
use molf_settings::{Content, Edit, GuiSettings, Revision, Store, Watch};

const DEBOUNCE: Duration = Duration::from_millis(40);
const PATIENCE: Duration = Duration::from_secs(5);
const QUIET: Duration = Duration::from_millis(400);

/// Watch `names` in `directory`, as an owner that has read nothing yet.
fn start(directory: &Path, names: &[&'static str]) -> (Watch, Receiver<(&'static str, Content)>) {
    let files = names
        .iter()
        .map(|name| (*name, directory.join(name), Content::read(&directory.join(name)).revision()))
        .collect();
    start_files(files)
}

fn start_files(files: Vec<(&'static str, PathBuf, Revision)>) -> (Watch, Receiver<(&'static str, Content)>) {
    let (sender, receiver) = channel();
    let watch = Watch::start(files, DEBOUNCE, move |name, content| {
        let _ = sender.send((name, content));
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
        let text = format!(r#"{{ "terminal": {{ "font_size": {size} }} }}"#);
        rename_save(&file, &text);
        let (name, content) = changes.recv_timeout(PATIENCE).expect("a save went unnoticed");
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
    assert_eq!((name, content), ("keymap.json", Content::Text("{}".to_string())));

    fs::remove_file(temp.path().join("keymap.json")).unwrap();
    let (name, content) = changes.recv_timeout(PATIENCE).unwrap();
    assert_eq!((name, content), ("keymap.json", Content::Absent));

    fs::write(temp.path().join("unrelated.txt"), "x").unwrap();
    assert!(changes.recv_timeout(QUIET).is_err(), "other files are not ours");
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
fn a_save_before_the_watch_started_is_not_lost() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    let store = Store::<GuiSettings>::open(&file, Platform::Linux);
    // Saved after the store read the file, before anybody watched it.
    fs::write(&file, "{}").unwrap();

    let (_watch, changes) = start_files(vec![("settings.json", file, store.snapshot().revision)]);
    let (_, content) = changes.try_recv().expect("reported before `start` returned");
    assert_eq!(content, Content::Text("{}".to_string()));
}

// A symbolic link on Windows needs Developer Mode.
#[cfg(unix)]
#[test]
fn a_linked_file_is_heard_where_it_really_lives() {
    let temp = tempfile::tempdir().unwrap();
    let config = temp.path().join("config");
    let dotfiles = temp.path().join("dotfiles");
    fs::create_dir_all(&config).unwrap();
    fs::create_dir_all(&dotfiles).unwrap();
    let real = dotfiles.join("settings.json");
    fs::write(&real, "{}").unwrap();
    symlink("../dotfiles/settings.json", config.join("settings.json")).unwrap();
    let (_watch, changes) = start(&config, &["settings.json"]);

    // Edited in the repository, not through the link.
    rename_save(&real, "{ }");
    let (_, content) = changes.recv_timeout(PATIENCE).expect("the target's directory is watched");
    assert_eq!(content, Content::Text("{ }".to_string()));
}

// A symbolic link on Windows needs Developer Mode.
#[cfg(unix)]
#[test]
fn a_link_made_after_the_start_is_followed() {
    let temp = tempfile::tempdir().unwrap();
    let config = temp.path().join("config");
    let dotfiles = temp.path().join("dotfiles");
    fs::create_dir_all(&dotfiles).unwrap();
    let real = dotfiles.join("settings.json");
    fs::write(&real, "{}").unwrap();
    let (_watch, changes) = start(&config, &["settings.json"]);

    symlink(&real, config.join("settings.json")).unwrap();
    let (_, content) = changes.recv_timeout(PATIENCE).unwrap();
    assert_eq!(content, Content::Text("{}".to_string()));

    rename_save(&real, "{ }");
    let (_, content) = changes.recv_timeout(PATIENCE).expect("the new target's directory is watched");
    assert_eq!(content, Content::Text("{ }".to_string()));
}

#[test]
fn an_edit_from_the_interface_and_a_save_from_an_editor() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("settings.json");
    let mut store = Store::<GuiSettings>::open(&file, Platform::Linux);
    let (_watch, changes) = start(temp.path(), &["settings.json"]);

    // The interface writes. The watch sees a new file, as it must — but the
    // store already holds that content, so nothing is applied twice.
    store.apply(Revision::Absent, &[Edit::set(&["terminal", "confirm_multiline_paste"], true)]).unwrap();
    let (_, content) = changes.recv_timeout(PATIENCE).unwrap();
    assert!(!store.ingest(content), "our own write is deduplicated by content");

    // An editor writes. That is a change.
    let text = fs::read_to_string(&file).unwrap().replace("true", "false");
    rename_save(&file, &text);
    let (_, content) = changes.recv_timeout(PATIENCE).unwrap();
    assert!(store.ingest(content));
    assert!(!store.settings().terminal.confirm_multiline_paste);
}

// Only inotify reports reads; elsewhere there is nothing to tell apart.
#[cfg(target_os = "linux")]
#[test]
fn reading_a_file_is_not_a_reason_to_look() {
    let temp = tempfile::tempdir().unwrap();
    let config = temp.path().join("config");
    let elsewhere = temp.path().join("elsewhere");
    fs::create_dir_all(&config).unwrap();
    fs::create_dir_all(&elsewhere).unwrap();
    let file = config.join("settings.json");
    fs::write(&file, "{}").unwrap();
    let (_watch, changes) = start(&config, &["settings.json"]);

    // Written through a hard link in a directory nobody watches, the change
    // is silent: only a look would find it, and only a read can cause one.
    let link = elsewhere.join("settings.json");
    fs::hard_link(&file, &link).unwrap();
    std::io::Write::write_all(&mut fs::OpenOptions::new().write(true).open(&link).unwrap(), b"[]").unwrap();
    fs::read_to_string(&file).unwrap();
    assert!(changes.recv_timeout(QUIET).is_err(), "a read made the watch look");
}
