//! `daemon.json` through the daemon (C13): the settings window reads the
//! values from it and hands it edits; the daemon writes the file, keeps the
//! person's comments, and tells every settings window what changed — its own
//! edit and an editor's save alike.

mod common;

use common::*;
use molf_proto::*;
use serde_json::json;

fn state(result: CallResult) -> DaemonSettingsState {
    match result {
        CallResult::DaemonSettings(state) => state,
        other => panic!("{other:?}"),
    }
}

fn edit(path: &[&str], value: Option<serde_json::Value>) -> SettingEdit {
    SettingEdit { path: path.iter().map(|p| p.to_string()).collect(), value }
}

fn next_settings(peer: &Peer) -> DaemonSettingsState {
    peer.wait_for(|update| match update {
        Update::DaemonSettings(state) => Some(state.clone()),
        _ => None,
    })
    .expect("the change is told")
}

#[test]
fn an_edit_is_written_with_the_comments_and_told_to_every_settings_window() {
    let daemon = start();
    let file = daemon.dirs.daemon_file();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "// mine\n{\n  // big history\n  \"terminal\": { \"scrollback\": 5000 }\n}\n").unwrap();
    // The watch may or may not have seen the file yet; the daemon reads it
    // again on its own before long.
    let peer = connect(&daemon);
    assert!(until(|| state(peer.call(Call::SubscribeDaemonSettings)).values["terminal"]["scrollback"] == 5000));
    let other = connect(&daemon);
    let first = state(other.call(Call::SubscribeDaemonSettings));
    assert_eq!(first.values["tray"], json!(true), "a default is among the values");
    assert!(first.overridden.contains(&"terminal.scrollback".to_string()), "{:?}", first.overridden);

    peer.ok(Call::EditDaemonSettings {
        edits: vec![edit(&["terminal", "scrollback"], Some(json!(20000))), edit(&["tray"], Some(json!(false)))],
    });
    let told = next_settings(&other);
    assert_eq!(told.values["terminal"]["scrollback"], json!(20000));
    assert_eq!(told.values["tray"], json!(false));
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.starts_with("// mine\n{\n  // big history\n"), "{text}");

    // Removing a key gives the default back.
    peer.ok(Call::EditDaemonSettings { edits: vec![edit(&["terminal", "scrollback"], None)] });
    assert_eq!(next_settings(&other).values["terminal"]["scrollback"], json!(10000));

    // An editor's save reaches the settings window the same way.
    std::fs::write(&file, "{ \"idle_exit_seconds\": 7 }").unwrap();
    assert!(until(|| next_settings(&other).values["idle_exit_seconds"] == 7));
}

#[test]
fn a_broken_file_is_not_edited() {
    let daemon = start();
    let file = daemon.dirs.daemon_file();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "{ \"tray\": ").unwrap();
    let peer = connect(&daemon);
    let error = peer.error(Call::EditDaemonSettings { edits: vec![edit(&["tray"], Some(json!(false)))] });
    assert_eq!(error.code, ErrorCode::Failed, "{error:?}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ \"tray\": ", "the person's text is not touched");
}

#[test]
fn the_agents_and_the_network_are_told() {
    let daemon = start();
    let peer = connect(&daemon);
    let got = peer.call(Call::Agents { rescan: true });
    let CallResult::Agents { agents } = got else { panic!("{got:?}") };
    let names: Vec<&str> = agents.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["claude", "codex"]);
    assert!(agents.iter().all(|a| a.hooks != AgentHooks::Checking), "a rescan answers once it knows: {agents:?}");

    let CallResult::RemoteStatus(status) = peer.call(Call::RemoteStatus) else { panic!() };
    assert!(status.listening.is_empty(), "off by default: nothing listens");
    assert_eq!(status.connected, 0);
}
