//! Conditions in the window (D157, D330): the badge, the Problems dialog
//! with its buttons, a setting's Status line and the dots in the settings
//! window's sidebar — all from one list.

use molf_proto::{About, Condition, ConditionKind, ConfigFile, ConfigProblem, FilePlace, Level, Remedy};

use super::*;

/// A host's daemon says its whole set of conditions.
pub(super) fn say(cx: &mut TestAppContext, host: crate::gui::table::HostId, conditions: Vec<Condition>) {
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.on_update(
                host,
                Update::StateChanged(molf_proto::StateChange { conditions: Some(conditions), ..Default::default() }),
                cx,
            )
        })
    });
    cx.run_until_parked();
}

/// An entry of `net.listen` whose port is taken, as the daemon says it.
pub(super) fn port_taken(entry: &str) -> Condition {
    Condition {
        kind: ConditionKind::NetListen { listen: entry.into(), detail: "port taken".into() },
        level: Level::Attention,
        about: Some(About {
            file: ConfigFile::Daemon,
            key: vec!["net".into(), "listen".into(), entry.into()],
            place: None,
        }),
        remedies: vec![Remedy::ShowSetting],
    }
}

/// A value of `daemon.json` that did not apply.
fn bad_value(key: &[&str], level: Level) -> Condition {
    Condition {
        kind: ConditionKind::Config {
            problem: ConfigProblem::BadValue { key: key.join("."), detail: "not a number".into() },
        },
        level,
        about: Some(About {
            file: ConfigFile::Daemon,
            key: key.iter().map(|part| part.to_string()).collect(),
            place: Some(FilePlace { line: 3, column: 5 }),
        }),
        remedies: vec![Remedy::OpenFile],
    }
}

/// The dialog lists what the daemon says, each with its buttons; a fact
/// of level Info is said only beside its setting, never in the badge.
#[gpui_kit::test]
fn the_dialog_lists_the_conditions_with_their_buttons(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    say(cx, crate::gui::table::LOCAL, vec![bad_value(&["terminal", "scrollback"], Level::Info)]);
    assert!(!has(cx, window, "config-problems"), "a fact is no problem");

    say(cx, crate::gui::table::LOCAL, vec![port_taken("wlan0:7600"), bad_value(&["tray"], Level::Error)]);
    press(cx, window, "config-problems");
    assert!(dialog_open(cx, window));
    // Errors first.
    assert!(has(cx, window, "problem-0-remedy-0"), "Open file of the error");
    assert!(has(cx, window, "problem-1-remedy-0"), "Show setting of the port");
    assert!(has(cx, window, "problem-1-details"), "the system's words, folded");
    // A condition that goes leaves the open dialog.
    say(cx, crate::gui::table::LOCAL, vec![port_taken("wlan0:7600")]);
    assert!(has(cx, window, "problem-0-remedy-0"));
    assert!(!has(cx, window, "problem-1"));
}

/// Show setting of a port that is taken opens the settings window on
/// Devices, at that network's row, which says why under it.
#[gpui_kit::test]
fn show_setting_opens_devices_on_the_row(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let mut json = daemon.0.daemon_settings().values;
    json["net"]["enabled"] = serde_json::json!(true);
    json["net"]["listen"] = serde_json::json!(["wlan0:7600"]);
    *daemon.0.daemon_json.borrow_mut() = Some(json);
    let window = start_with(cx, 1, daemon);
    say(cx, crate::gui::table::LOCAL, vec![port_taken("wlan0:7600")]);
    press(cx, window, "config-problems");
    press(cx, window, "problem-0-remedy-0");
    assert!(!dialog_open(cx, window), "the dialog makes way");
    let settings = settings_window(cx);
    let title = VisualTestContext::from_window(settings, cx)
        .update(|_, cx| shell::shell(cx).read(cx).settings_window().map(|(_, view)| view.read(cx).section()));
    assert_eq!(title, Some(crate::gui::settings::Section::Devices));
    assert!(has(cx, settings, "setting-pointed"), "the row is marked");
    assert!(has(cx, settings, "status-net-listen-wlan0:7600-0"), "the reason is under the row");
    assert!(!has(cx, settings, "status-net-listen-wlan0:7600-0-remedy-0"), "no Show setting where it is");
    assert!(has(cx, settings, "dot-devices"));
    assert!(has(cx, settings, "dot-host-0"));
}

/// A setting's row says what is wrong with it, with Open file; the
/// page's item in the sidebar carries the dot.
#[gpui_kit::test]
fn a_settings_row_says_its_condition(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    say(cx, crate::gui::table::LOCAL, vec![bad_value(&["terminal", "scrollback"], Level::Attention)]);
    let settings = open_settings(cx, window, "nav-sessions");
    assert!(has(cx, settings, "status-terminal-scrollback-0"));
    assert!(has(cx, settings, "status-terminal-scrollback-0-remedy-0"), "Open file");
    assert!(has(cx, settings, "dot-sessions"));
    assert!(!has(cx, settings, "dot-devices"));
    say(cx, crate::gui::table::LOCAL, Vec::new());
    assert!(!has(cx, settings, "status-terminal-scrollback-0"), "gone with the condition");
    assert!(!has(cx, settings, "dot-sessions"));
}

/// Open file of another host's `daemon.json` opens it in an editor there,
/// in a terminal of that host (C5).
#[gpui_kit::test]
fn open_file_of_another_hosts_file_starts_its_editor_there(cx: &mut TestAppContext) {
    let (devbox, window) = with_devbox(cx);
    say(cx, devbox, vec![bad_value(&["tray"], Level::Attention)]);
    press(cx, window, "config-problems");
    press(cx, window, "problem-0-remedy-0");
    let other = Others::get(cx, "devbox");
    let spawned = other.0.calls.borrow().iter().any(|call| match call {
        // The stand-in's machine names no file; the editor is what counts.
        Call::Spawn(spawn) => spawn.args.join(" ").contains("EDITOR"),
        _ => false,
    });
    assert!(spawned, "{:?}", other.0.calls.borrow());
}
