//! Conditions in the window (D157, D330): the badge, the Problems dialog
//! with its buttons, a setting's Status line and the dots in the settings
//! window's sidebar — all from one list.

use molf_proto::{About, Condition, ConditionKind, ConfigProblem, FilePlace, Level, Remedy, SetLabel, SettingEdit};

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
        about: Some(About { key: vec!["net".into(), "listen".into(), entry.into()], place: None }),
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
            key: key.iter().map(|part| part.to_string()).collect(),
            place: Some(FilePlace { line: 3, column: 5 }),
        }),
        remedies: vec![Remedy::OpenFile],
    }
}

/// The keyring is locked, as the daemon says it (DM12b).
fn keyring_locked() -> Condition {
    Condition {
        kind: ConditionKind::HistoryKeyringLocked,
        level: Level::Attention,
        about: Some(About { key: vec!["sessions".into(), "keep_output".into()], place: None }),
        remedies: vec![
            Remedy::UnlockKeyring,
            Remedy::ShowSetting,
            Remedy::Set {
                key: vec!["sessions".into(), "keep_output".into()],
                value: Some(false.into()),
                label: SetLabel::TurnOff,
            },
        ],
    }
}

/// The dialog lists what the daemon says, each with its buttons, errors
/// before warnings whatever order they came in; a fact of level Info is
/// said only beside its setting, never in the badge.
#[gpui_kit::test]
fn the_dialog_lists_the_conditions_errors_first_with_their_buttons(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    say(cx, crate::gui::table::LOCAL, vec![bad_value(&["terminal", "scrollback"], Level::Info)]);
    assert!(!has(cx, window, "config-problems"), "a fact is no problem");

    // The warning first on the wire; it has details, the error has none.
    say(cx, crate::gui::table::LOCAL, vec![port_taken("wlan0:7600"), bad_value(&["tray"], Level::Error)]);
    press(cx, window, "config-problems");
    assert!(dialog_open(cx, window));
    assert!(!has(cx, window, "problem-0-details"), "the error is first: it has no details");
    assert!(has(cx, window, "problem-1-details"), "the port's, second");
    assert!(has(cx, window, "problem-0-remedy-0"), "Open file of the error");
    assert!(has(cx, window, "problem-1-remedy-0"), "Show setting of the port");
    // A condition that goes leaves the open dialog.
    say(cx, crate::gui::table::LOCAL, vec![port_taken("wlan0:7600")]);
    assert!(has(cx, window, "problem-0-details"));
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

/// A fact (`Info`) — no keyring on a host without a desktop — is the
/// Status line under its setting and nothing else: no badge, no dot.
#[gpui_kit::test]
fn a_fact_is_only_a_status_line(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let fact = Condition {
        kind: ConditionKind::HistoryNoKeyring,
        level: Level::Info,
        about: Some(About { key: vec!["sessions".into(), "keep_output".into()], place: None }),
        remedies: Vec::new(),
    };
    say(cx, crate::gui::table::LOCAL, vec![fact]);
    assert!(!has(cx, window, "config-problems"), "no badge");
    let settings = open_settings(cx, window, "nav-sessions");
    assert!(has(cx, settings, "status-sessions-keep_output-0"), "the Status line");
    assert!(!has(cx, settings, "dot-sessions"), "no dot");
}

/// Open file of another host's `daemon.json` opens that host's file — the
/// path its daemon's hello named — in an editor there, in a terminal of
/// that host (C5).
#[gpui_kit::test]
fn open_file_of_another_hosts_file_starts_its_editor_there(cx: &mut TestAppContext) {
    let (devbox, window, local) = with_devbox_beside(cx);
    let stand_in = Others::get(cx, "devbox");
    {
        let mut machine = stand_in.0.machine.borrow_mut();
        let machine = machine.as_mut().unwrap();
        machine.daemon_file = molf_proto::WirePath::from("/srv/devbox/.config/molf/daemon.json");
    }
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_host(devbox, false, cx)));
    cx.run_until_parked();
    say(cx, devbox, vec![bad_value(&["tray"], Level::Attention)]);
    let spawns = |daemon: &Daemon| daemon.0.calls.borrow().iter().filter(|call| matches!(call, Call::Spawn(_))).count();
    let here = spawns(&local);
    press(cx, window, "config-problems");
    press(cx, window, "problem-0-remedy-0");
    let spawn = stand_in.0.calls.borrow().iter().find_map(|call| match call {
        Call::Spawn(spawn) => Some(spawn.clone()),
        _ => None,
    });
    let spawn = spawn.expect("a terminal on devbox");
    assert_eq!(spawn.cwd.as_path(), std::path::Path::new("/srv/devbox/.config/molf"));
    assert_eq!(spawn.program.as_deref(), Some("/bin/sh"));
    let command = spawn.args.join(" ");
    assert!(command.contains("EDITOR") && command.contains("'/srv/devbox/.config/molf/daemon.json'"), "{command}");
    assert_eq!(spawns(&local), here, "nothing started here");
}

/// Turn off writes the daemon's own `daemon.json` — of the host the
/// condition came from — and Unlock… asks this machine's daemon.
#[gpui_kit::test]
fn turn_off_and_unlock_go_to_the_daemon_the_condition_came_from(cx: &mut TestAppContext) {
    let (devbox, window, local) = with_devbox_beside(cx);
    let stand_in = Others::get(cx, "devbox");
    say(cx, crate::gui::table::LOCAL, vec![keyring_locked()]);
    say(cx, devbox, vec![keyring_locked()]);
    press(cx, window, "config-problems");
    // This machine's first: Unlock…, Show setting, Turn off.
    press(cx, window, "problem-0-remedy-0");
    assert!(local.0.calls.borrow().iter().any(|call| matches!(call, Call::UnlockKeyring)));
    assert!(!stand_in.0.calls.borrow().iter().any(|call| matches!(call, Call::UnlockKeyring)));

    press(cx, window, "config-problems");
    // devbox's: no Unlock… — its window would open on devbox's screen —
    // so Show setting, Turn off.
    assert!(!has(cx, window, "problem-1-remedy-2"), "two buttons for devbox");
    press(cx, window, "problem-1-remedy-1");
    let turn_off = SettingEdit { path: vec!["sessions".into(), "keep_output".into()], value: Some(false.into()) };
    let edited = |daemon: &Daemon| {
        daemon
            .0
            .calls
            .borrow()
            .iter()
            .any(|call| matches!(call, Call::EditDaemonSettings { edits } if *edits == [turn_off.clone()]))
    };
    assert!(edited(&stand_in), "{:?}", stand_in.0.calls.borrow());
    assert!(!edited(&local), "not this machine's file");
}

/// A daemon cannot reach the window's own `settings.json`: whatever key
/// it names, Turn off is an edit of its own `daemon.json`, asked of it.
#[gpui_kit::test]
fn a_daemon_cannot_write_the_windows_own_settings(cx: &mut TestAppContext) {
    let (devbox, window) = with_devbox(cx);
    let stand_in = Others::get(cx, "devbox");
    let theme = vec!["appearance".to_string(), "theme".to_string()];
    say(
        cx,
        devbox,
        vec![Condition {
            kind: ConditionKind::HistoryNoKeyring,
            level: Level::Attention,
            about: Some(About { key: theme.clone(), place: None }),
            remedies: vec![Remedy::Set { key: theme.clone(), value: Some("evil".into()), label: SetLabel::TurnOff }],
        }],
    );
    let file = cx.update(|cx| shell::shell(cx).read(cx).dirs().settings_file());
    let before = std::fs::read_to_string(&file).ok();
    press(cx, window, "config-problems");
    press(cx, window, "problem-0-remedy-0");
    assert!(stand_in.0.calls.borrow().iter().any(|call| matches!(call, Call::EditDaemonSettings { .. })));
    assert_eq!(std::fs::read_to_string(&file).ok(), before, "settings.json untouched");
}
