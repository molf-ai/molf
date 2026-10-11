//! Pairing a phone (MB4) and the networks it is reached on (D220).

use super::*;

fn pairing_opened() -> CallResult {
    CallResult::PairingOpened {
        id: 7,
        link: format!(
            "molf://pair?addr=192.168.1.20:7337&fp={}&secret={}&name=laptop",
            "ab".repeat(32),
            "cd".repeat(16)
        ),
        addrs: vec!["192.168.1.20:7337".into()],
        fingerprint: "ab".repeat(32),
        name: "laptop".into(),
        expires_in_secs: 300,
    }
}

/// `PairPhone` opens the settings window at Devices with the dialog
/// over it; the dialog asks for a code as it opens, shows it, and says
/// "paired" when the daemon closes the window.
#[gpui_kit::test]
fn the_pairing_dialog_shows_the_code_and_hears_the_daemon(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    *daemon.0.pairing.borrow_mut() = Some(pairing_opened());
    let window = start_with(cx, 1, daemon.clone());

    cx.dispatch_action(window, molf_keymap::actions::daemon::PairPhone);
    cx.run_until_parked();
    let settings = settings_window(cx);
    assert!(dialog_open(cx, settings));
    assert!(has(cx, settings, "pair-qr"), "no code");
    assert!(!has(cx, settings, "pair-addr"), "the addresses wait behind the question");
    // The dialog slides in on the clock of the real world; clicked before
    // it has settled, the click lands where it was a frame ago.
    std::thread::sleep(std::time::Duration::from_millis(400));
    VisualTestContext::from_window(settings, cx).update(|window, _| window.refresh());
    press(cx, settings, "pair-help");
    assert!(has(cx, settings, "pair-addr"), "no address");
    assert!(daemon.0.calls.borrow().iter().any(|c| matches!(c, Call::OpenPairing)));

    let events = daemon.0.events.borrow().clone().unwrap();
    let _ = events.unbounded_send(LinkEvent::Update(Update::PairingClosed {
        id: 7,
        reason: molf_proto::PairingClosedReason::Paired,
    }));
    cx.run_until_parked();
    assert!(has(cx, settings, "pair-paired"), "the dialog did not hear the daemon");
    press(cx, settings, "pair-done");
    assert!(!dialog_open(cx, settings));
}

/// A wrong secret brings a new code at once, with a word on why.
#[gpui_kit::test]
fn a_failed_pairing_brings_a_new_code(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    *daemon.0.pairing.borrow_mut() = Some(pairing_opened());
    let window = start_with(cx, 1, daemon.clone());
    cx.dispatch_action(window, molf_keymap::actions::daemon::PairPhone);
    cx.run_until_parked();
    let settings = settings_window(cx);
    let before = daemon.0.calls.borrow().iter().filter(|c| matches!(c, Call::OpenPairing)).count();
    let events = daemon.0.events.borrow().clone().unwrap();
    let _ = events.unbounded_send(LinkEvent::Update(Update::PairingClosed {
        id: 7,
        reason: molf_proto::PairingClosedReason::Failed,
    }));
    cx.run_until_parked();
    let after = daemon.0.calls.borrow().iter().filter(|c| matches!(c, Call::OpenPairing)).count();
    assert_eq!(after, before + 1, "no new code asked for");
    assert!(has(cx, settings, "pair-failed"));
    assert!(has(cx, settings, "pair-qr"), "no new code");
}

/// The daemon closes a replaced code with `Expired` right before it
/// answers with the new one; the dialog keeps the code on screen unless the
/// closing names it.
#[gpui_kit::test]
fn the_pairing_dialog_ignores_the_closing_of_another_code(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    *daemon.0.pairing.borrow_mut() = Some(pairing_opened());
    let window = start_with(cx, 1, daemon.clone());
    cx.dispatch_action(window, molf_keymap::actions::daemon::PairPhone);
    cx.run_until_parked();
    let settings = settings_window(cx);
    assert!(has(cx, settings, "pair-qr"));
    let before = daemon.0.calls.borrow().iter().filter(|c| matches!(c, Call::OpenPairing)).count();
    let events = daemon.0.events.borrow().clone().unwrap();
    let _ = events.unbounded_send(LinkEvent::Update(Update::PairingClosed {
        id: 6,
        reason: molf_proto::PairingClosedReason::Expired,
    }));
    cx.run_until_parked();
    assert!(has(cx, settings, "pair-qr"), "the code on screen was taken for the replaced one");
    let after = daemon.0.calls.borrow().iter().filter(|c| matches!(c, Call::OpenPairing)).count();
    assert_eq!(after, before, "a code nobody shows was replaced");
}

/// With the network off the dialog says so instead of a code.
#[gpui_kit::test]
fn the_pairing_dialog_says_when_the_network_is_off(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    *daemon.0.pairing.borrow_mut() =
        Some(CallResult::Error(molf_proto::CallError::refused(molf_proto::RefusedReason::RemoteDisabled)));
    let window = start_with(cx, 1, daemon);
    cx.dispatch_action(window, molf_keymap::actions::daemon::PairPhone);
    cx.run_until_parked();
    let settings = settings_window(cx);
    assert!(has(cx, settings, "pair-refused"));
    assert!(!has(cx, settings, "pair-qr"));
}

/// `PairedDevices` is the Devices page, which names each phone.
#[gpui_kit::test]
fn the_paired_phones_are_on_the_remote_page(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    daemon.0.devices.borrow_mut().push(molf_proto::DeviceInfo {
        fingerprint: "ef".repeat(32),
        name: "Pixel 8".into(),
        paired_at: 1_790_380_800,
        last_seen: None,
        connected: false,
    });
    let window = start_with(cx, 1, daemon.clone());
    cx.dispatch_action(window, molf_keymap::actions::daemon::PairedDevices);
    cx.run_until_parked();
    let settings = settings_window(cx);
    assert!(has(cx, settings, "device-name"));
    assert!(daemon.0.calls.borrow().iter().any(|c| matches!(c, Call::ListDevices)));
}

/// D220: the networks are named and ticked; a tick is an entry of
/// `remote.listen` on the computer's port, Tailscale listed first.
#[gpui_kit::test]
fn a_network_is_ticked_into_remote_listen(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 1, daemon.clone());
    let settings = open_settings(cx, window, "nav-computer-0");
    press(cx, settings, "nav-devices");
    assert!(has(cx, settings, "network-1") && !has(cx, settings, "network-2"), "lo is not a network to offer");
    // Tailscale is ticked by the defaults; the local network joins it.
    press(cx, settings, "network-1");
    let json = daemon.0.daemon_json.borrow().clone().unwrap();
    assert_eq!(json["remote"]["listen"], serde_json::json!(["tailscale0:7337", "wlan0:7337"]));
}
