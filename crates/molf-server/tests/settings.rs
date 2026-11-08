//! `daemon.json` through the daemon (C13): the settings window reads the
//! values from it and hands it edits; the daemon writes the file, keeps the
//! person's comments, and tells every settings window what changed — its own
//! edit and an editor's save alike.

mod common;

use common::*;
use molf_proto::{activity::Kind, *};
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
fn the_network_is_told() {
    let daemon = start();
    let peer = connect(&daemon);
    let CallResult::NetStatus(status) = peer.call(Call::NetStatus) else { panic!() };
    assert!(status.listening.is_empty(), "off by default: nothing listens");
    assert_eq!(status.connected, 0);
}

/// D218: a host's name is its daemon.json's, in every hello and in the
/// state, and told to every subscriber when it changes; without it, the
/// hostname.
#[test]
fn the_name_is_in_the_hello_and_told_when_it_changes() {
    let daemon = start();
    let hello = |daemon: &Daemon| {
        molf_client::connect(&daemon.dirs.socket(), Encoding::MessagePack, molf_proto::ClientHello::window("test"))
            .unwrap()
            .1
    };
    let first = hello(&daemon).machine;
    assert_eq!(first.name, first.hostname, "no name: the host's");

    let peer = connect(&daemon);
    let CallResult::State(state) = peer.call(Call::Subscribe) else { panic!("no state") };
    assert_eq!(state.name, first.hostname);
    peer.ok(Call::EditDaemonSettings { edits: vec![edit(&["name"], Some(json!("studio")))] });
    let told = peer.wait_for(|u| match u {
        Update::StateChanged(StateChange { name: Some(name), .. }) => Some(name.clone()),
        _ => None,
    });
    assert_eq!(told.as_deref(), Some("studio"));
    assert_eq!(hello(&daemon).machine.name, "studio");
}

/// D330: what `daemon.json` cannot apply reaches every window as a
/// condition about its key, with Open file, and goes once the file is
/// fixed — no longer only the daemon's log.
#[test]
fn an_unknown_key_in_the_file_is_a_condition_until_it_is_fixed() {
    let daemon = start();
    let file = daemon.dirs.daemon_file();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let peer = connect(&daemon);
    let CallResult::State(state) = peer.call(Call::Subscribe) else { panic!("no state") };
    assert!(state.conditions.is_empty(), "{:?}", state.conditions);

    std::fs::write(&file, "{\n  \"terminal\": { \"scrolback\": 5 }\n}\n").unwrap();
    let told = peer
        .wait_for(|u| match u {
            Update::StateChanged(StateChange { conditions: Some(conditions), .. }) if !conditions.is_empty() => {
                Some(conditions.clone())
            }
            _ => None,
        })
        .expect("the condition is told");
    let [condition] = told.as_slice() else { panic!("{told:?}") };
    assert!(matches!(
        &condition.kind,
        ConditionKind::Config { problem: ConfigProblem::UnknownKey { key, .. } } if key == "terminal.scrolback"
    ));
    assert_eq!(condition.need, Kind::Action);
    let about = condition.about.as_ref().expect("about the key");
    assert_eq!(about.key, ["terminal", "scrolback"]);
    assert_eq!(about.place.map(|place| place.line), Some(2));
    assert_eq!(condition.remedies, [Remedy::OpenFile]);

    std::fs::write(&file, "{ \"terminal\": { \"scrollback\": 5000 } }\n").unwrap();
    let cleared = peer.wait_for(|u| match u {
        Update::StateChanged(StateChange { conditions: Some(conditions), .. }) => Some(conditions.clone()),
        _ => None,
    });
    assert_eq!(cleared, Some(Vec::new()));
}

/// A daemon with no keyring to ask answers Unlock… with a failure, not
/// silence; a window of another machine is refused before anything opens
/// (D330: the password window would open on a screen nobody there sees).
#[test]
fn unlocking_the_keyring_is_answered() {
    let daemon = start();
    let peer = connect(&daemon);
    let error = peer.error(Call::UnlockKeyring);
    assert_eq!(error.code, ErrorCode::Failed, "{error:?}");
    assert_eq!(error.keyring_failure(), Some(&KeyringFailure::NoKeyring), "a code the window words");
    let afar = connect_afar(&daemon);
    let error = afar.error(Call::UnlockKeyring);
    assert_eq!(error.code, ErrorCode::Refused, "{error:?}");
}
