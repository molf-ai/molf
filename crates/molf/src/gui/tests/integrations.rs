//! Integrations in the window (D400, D405): Settings → Integrations sends
//! the typed token to the host's daemon and keeps it nowhere, and every way
//! to publish is there only while the host has a paste service connected —
//! the palette's command, the terminal's menu — and ends with the page's
//! address on the clipboard and a toast to open it. The stand-in daemon
//! speaks no HTTP; the token is a fake.

use gpui_kit::ClipboardItem;
use molf_proto::{IntegrationInfo, PASTEDEV, PasteSource};

use super::*;
use crate::gui::{table::LOCAL, terminal::MenuItem};

const TOKEN: &str = "pds_test_x";

/// A daemon whose host has paste.dev.su connected already.
fn connected() -> Daemon {
    let daemon = Daemon::default();
    *daemon.0.pastedev.borrow_mut() = Some(IntegrationInfo {
        id: PASTEDEV.into(),
        connected: true,
        account: Some("tester".into()),
        base_url: Some("https://paste.dev.su".into()),
        unverified: false,
        problem: None,
    });
    daemon
}

/// Every `ConnectIntegration` the daemon heard: the token and the address.
fn connects(daemon: &Daemon) -> Vec<(String, Option<String>)> {
    let calls = daemon.0.calls.borrow();
    calls
        .iter()
        .filter_map(|call| match call {
            Call::ConnectIntegration { token, base_url, .. } => Some((token.expose().to_string(), base_url.clone())),
            _ => None,
        })
        .collect()
}

fn published(daemon: &Daemon) -> Vec<PasteSource> {
    let calls = daemon.0.calls.borrow();
    calls
        .iter()
        .filter_map(|call| match call {
            Call::PublishPaste { source, .. } => Some(source.clone()),
            _ => None,
        })
        .collect()
}

fn close_dialog(cx: &mut TestAppContext, window: AnyWindowHandle) {
    use gpui_kit::component::WindowExt as _;
    VisualTestContext::from_window(window, cx).update(|window, cx| window.close_dialog(cx));
    cx.run_until_parked();
    assert!(!dialog_open(cx, window));
}

fn ready(cx: &mut TestAppContext) -> bool {
    cx.update(|cx| shell::shell(cx).read(cx).paste_ready(LOCAL))
}

#[gpui_kit::test]
fn the_page_connects_with_the_typed_token_and_disconnects_after_asking(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 1, daemon.clone());
    let settings = open_settings(cx, window, "nav-integrations");
    assert!(has(cx, settings, "integration-connect-pastedev"), "not connected: Connect");
    assert!(!has(cx, settings, "integration-disconnect-pastedev"));
    assert!(!ready(cx));

    press(cx, settings, "integration-connect-pastedev");
    assert!(dialog_open(cx, settings));
    assert!(has(cx, settings, "integration-token") && has(cx, settings, "integration-base-url"));
    // The keyboard is in the token's field.
    cx.simulate_input(settings, TOKEN);
    press(cx, settings, "integration-confirm");
    // To the daemon, once, with the usual address left to it.
    assert_eq!(connects(&daemon), [(TOKEN.to_string(), None)]);
    assert!(!dialog_open(cx, settings), "connected: the sheet closes");
    assert!(has(cx, settings, "integration-disconnect-pastedev"));
    let account = cx.update(|cx| shell::shell(cx).read(cx).pastedev_of(LOCAL).and_then(|i| i.account.clone()));
    assert_eq!(account.as_deref(), Some("tester"), "what the daemon said back");
    assert!(ready(cx));

    // Nowhere in the window's own files.
    let dirs = cx.update(|cx| shell::shell(cx).read(cx).dirs().clone());
    for file in [dirs.settings_file(), dirs.keymap_file(), dirs.windows_state_file()] {
        assert!(!std::fs::read_to_string(&file).unwrap_or_default().contains(TOKEN), "{}", file.display());
    }

    press(cx, settings, "integration-disconnect-pastedev");
    assert!(dialog_open(cx, settings), "asked first");
    let disconnects = |daemon: &Daemon| {
        daemon.0.calls.borrow().iter().filter(|c| matches!(c, Call::DisconnectIntegration { .. })).count()
    };
    assert_eq!(disconnects(&daemon), 0);
    press(cx, settings, "integration-disconnect-confirm");
    assert_eq!(disconnects(&daemon), 1);
    assert!(has(cx, settings, "integration-connect-pastedev"));
    assert!(!ready(cx));
}

#[gpui_kit::test]
fn an_empty_token_is_not_sent_and_another_address_is(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 1, daemon.clone());
    let settings = open_settings(cx, window, "nav-integrations");
    press(cx, settings, "integration-connect-pastedev");
    press(cx, settings, "integration-confirm");
    assert!(has(cx, settings, "integration-failed"), "said in the sheet");
    assert!(connects(&daemon).is_empty(), "nothing sent");

    cx.simulate_input(settings, TOKEN);
    cx.simulate_keystrokes(settings, "tab");
    cx.simulate_input(settings, "https://paste.example.org/");
    cx.simulate_keystrokes(settings, "enter");
    cx.run_until_parked();
    assert_eq!(connects(&daemon), [(TOKEN.to_string(), Some("https://paste.example.org".to_string()))]);
}

/// With nothing connected nothing offers to publish: not the palette, not
/// the terminal's menu, and the command does nothing if run anyway.
#[gpui_kit::test]
fn nothing_offers_to_publish_while_nothing_is_connected(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 1, daemon.clone());
    cx.simulate_keystrokes(window, "ctrl-shift-p");
    cx.run_until_parked();
    cx.simulate_input(window, "publish clipboard");
    cx.run_until_parked();
    assert!(!has(cx, window, "palette-row-integrations::PublishClipboard"), "not in the palette");
    close_dialog(cx, window);

    let items = cx.update(|cx| {
        let view = shell::shell(cx).read(cx).view(SessionId::new(0, 1)).cloned().expect("a terminal");
        view.read(cx).menu_items(false, cx)
    });
    assert_eq!(items, [MenuItem::Copy, MenuItem::Paste], "no Publish in the terminal's menu");

    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string("hello".into())));
    cx.dispatch_action(window, molf_keymap::actions::integrations::PublishClipboard);
    cx.run_until_parked();
    assert!(published(&daemon).is_empty());
}

/// D405: the clipboard published from the palette's command; the address
/// replaces it, and a toast says so with Open.
#[gpui_kit::test]
fn the_clipboard_is_published_and_its_address_takes_its_place(cx: &mut TestAppContext) {
    let daemon = connected();
    let window = start_with(cx, 1, daemon.clone());
    assert!(ready(cx));
    cx.simulate_keystrokes(window, "ctrl-shift-p");
    cx.run_until_parked();
    cx.simulate_input(window, "publish clipboard");
    cx.run_until_parked();
    assert!(has(cx, window, "palette-row-integrations::PublishClipboard"), "offered once connected");
    close_dialog(cx, window);

    let items = cx.update(|cx| {
        let view = shell::shell(cx).read(cx).view(SessionId::new(0, 1)).cloned().expect("a terminal");
        view.read(cx).menu_items(false, cx)
    });
    assert_eq!(items, [MenuItem::Copy, MenuItem::Paste, MenuItem::Publish]);

    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string("fn main() {}".into())));
    cx.dispatch_action(window, molf_keymap::actions::integrations::PublishClipboard);
    cx.run_until_parked();
    assert_eq!(published(&daemon), [PasteSource::Text { content: "fn main() {}".into() }]);
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()).as_deref(),
        Some("http://127.0.0.1:1/c/abc"),
        "the address is on the clipboard"
    );
    assert!(has(cx, window, "paste-open"), "the toast offers to open it");
    let said = cx.update(|cx| shell::shell(cx).read(cx).said.clone());
    assert!(said.iter().any(|line| line.ends_with("http://127.0.0.1:1/c/abc")), "{said:?}");
}

/// Publishing through a host that lost its token meanwhile is said as the
/// daemon's refusal, in words — never a silent nothing.
#[gpui_kit::test]
fn a_refusal_is_said(cx: &mut TestAppContext) {
    let daemon = connected();
    let window = start_with(cx, 1, daemon.clone());
    // The daemon forgot it; the window has not heard yet.
    *daemon.0.pastedev.borrow_mut() = None;
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string("x".into())));
    cx.dispatch_action(window, molf_keymap::actions::integrations::PublishClipboard);
    cx.run_until_parked();
    let said = cx.update(|cx| shell::shell(cx).read(cx).said.clone());
    assert_eq!(said, [crate::t!("integration-not-connected")]);
}

/// The Changes panel of session 1 showing a changed file: whether it
/// offers "Share diff".
fn changes_offer_to_share(cx: &mut TestAppContext, daemon: Daemon) -> bool {
    use molf_proto::{GitChange, GitFile, GitState, GitStatus};
    let window = start_with(cx, 1, daemon);
    cx.simulate_keystrokes(window, "ctrl-shift-g");
    cx.run_until_parked();
    let dirty = GitState::Repository(GitStatus {
        branch: Some("feature".into()),
        files: vec![GitFile { path: "src/a.rs".into(), unstaged: Some(GitChange::Modified), ..GitFile::default() }],
        ..GitStatus::default()
    });
    let update = Update::GitStatus { session: molf_proto::SessionId(1), state: dirty };
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.on_update(LOCAL, update, cx)));
    cx.run_until_parked();
    assert!(has(cx, window, "changes-panel"));
    has(cx, window, "changes-share")
}

/// "Share diff" sits in the Changes panel's header only while the
/// session's host can publish.
#[gpui_kit::test]
fn the_changes_panel_offers_no_share_without_a_service(cx: &mut TestAppContext) {
    assert!(!changes_offer_to_share(cx, Daemon::default()));
}

#[gpui_kit::test]
fn the_changes_panel_offers_to_share_with_one(cx: &mut TestAppContext) {
    assert!(changes_offer_to_share(cx, connected()));
}
