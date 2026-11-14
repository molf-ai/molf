//! Conditions in the window (D157, D330, D342): the Activity button and its
//! list with the buttons, a setting's line and the marks in the settings
//! window's sidebar — all from one list.

use molf_proto::{About, Condition, ConditionKind, ConfigProblem, FilePlace, Remedy, activity::Kind};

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
        need: Kind::Action,
        about: Some(About { key: vec!["net".into(), "listen".into(), entry.into()], place: None }),
        remedies: vec![Remedy::ShowSetting],
    }
}

/// A value of `daemon.json` that did not apply.
fn bad_value(key: &[&str], need: Kind) -> Condition {
    Condition {
        kind: ConditionKind::Config {
            problem: ConfigProblem::BadValue { key: key.join("."), detail: "not a number".into() },
        },
        need,
        about: Some(About {
            key: key.iter().map(|part| part.to_string()).collect(),
            place: Some(FilePlace { line: 3, column: 5 }),
        }),
        remedies: vec![Remedy::OpenFile],
    }
}

/// Sessions not written, with every remedy a daemon may offer for it.
fn not_written() -> Condition {
    Condition {
        kind: ConditionKind::HistoryNotWritten { detail: "No space left on device".into() },
        need: Kind::Action,
        about: Some(About { key: vec!["sessions".into(), "keep_output".into()], place: None }),
        remedies: vec![Remedy::OpenFile, Remedy::ShowSetting],
    }
}

/// The list shows what the daemon says, each with its buttons; a
/// condition that goes leaves the open list.
#[gpui_kit::test]
fn the_list_shows_the_conditions_with_their_buttons(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    say(cx, crate::gui::table::LOCAL, vec![port_taken("wlan0:7600"), bad_value(&["tray"], Kind::Action)]);
    press(cx, window, "activity");
    assert!(has(cx, window, "activity-list"));
    assert!(has(cx, window, "activity-0-act-0") && has(cx, window, "activity-1-act-0"), "each with its button");
    say(cx, crate::gui::table::LOCAL, vec![port_taken("wlan0:7600")]);
    assert!(has(cx, window, "activity-0"));
    assert!(!has(cx, window, "activity-1"));
}

/// Buttons beside the words left the sentence a column one word wide: in
/// the list they go under it.
#[gpui_kit::test]
fn a_rows_buttons_stand_under_its_words(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    say(cx, crate::gui::table::LOCAL, vec![not_written()]);
    press(cx, window, "activity");
    let mut vcx = VisualTestContext::from_window(window, cx);
    let words = vcx.debug_bounds("activity-0").expect("the row");
    for selector in ["activity-0-act-0", "activity-0-act-1"] {
        let button = vcx.debug_bounds(selector).expect("its button");
        assert!(button.top() >= words.bottom(), "{selector} is under the words");
    }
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
    press(cx, window, "activity");
    press(cx, window, "activity-0-act-0");
    assert!(!has(cx, window, "activity-list"), "the list makes way");
    let settings = settings_window(cx);
    let title = VisualTestContext::from_window(settings, cx)
        .update(|_, cx| shell::shell(cx).read(cx).settings_window().map(|(_, view)| view.read(cx).section()));
    assert_eq!(title, Some(crate::gui::settings::Section::Devices));
    assert!(has(cx, settings, "setting-pointed"), "the row is marked");
    assert!(has(cx, settings, "status-net-listen-wlan0:7600-0"), "the reason is under the row");
    assert!(!has(cx, settings, "status-net-listen-wlan0:7600-0-act-0"), "no Show setting where it is");
    assert!(has(cx, settings, "dot-devices"));
    assert!(has(cx, settings, "dot-host-0"));
}

/// A setting's row says what is wrong with it, with Open file; the
/// page's item in the sidebar carries the dot.
#[gpui_kit::test]
fn a_settings_row_says_its_condition(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    say(cx, crate::gui::table::LOCAL, vec![bad_value(&["terminal", "scrollback"], Kind::Action)]);
    let settings = open_settings(cx, window, "nav-sessions");
    assert!(has(cx, settings, "status-terminal-scrollback-0"));
    assert!(has(cx, settings, "status-terminal-scrollback-0-act-0"), "Open file");
    assert!(has(cx, settings, "dot-sessions"));
    assert!(!has(cx, settings, "dot-devices"));
    say(cx, crate::gui::table::LOCAL, Vec::new());
    assert!(!has(cx, settings, "status-terminal-scrollback-0"), "gone with the condition");
    assert!(!has(cx, settings, "dot-sessions"));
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
    say(cx, devbox, vec![bad_value(&["tray"], Kind::Action)]);
    let spawns = |daemon: &Daemon| daemon.0.calls.borrow().iter().filter(|call| matches!(call, Call::Spawn(_))).count();
    let here = spawns(&local);
    press(cx, window, "activity");
    press(cx, window, "activity-0-act-0");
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
