//! What reaches a terminal from its program: the bell, the clipboard, links.

use super::*;

/// Acceptance 10 of terminal.md: a bell in a tab that is not looked at puts
/// a dot on it until the tab is activated.
#[gpui_kit::test]
fn a_bell_marks_the_tab_until_it_is_looked_at(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    let bell = |session: u64, cx: &mut TestAppContext| {
        cx.update(|cx| shell::shell(cx).read(cx).bell(SessionId::new(0, session)))
    };
    let ring = |session: u64, cx: &mut TestAppContext| {
        cx.update(|cx| {
            let meta = molf_proto::SessionMeta {
                session: molf_proto::SessionId(session),
                incarnation: 1,
                bell: true,
                ..Default::default()
            };
            shell::shell(cx)
                .update(cx, |shell, cx| shell.on_update(crate::gui::table::HERE, molf_proto::Update::Meta(meta), cx));
        })
    };
    ring(1, cx);
    ring(2, cx);
    assert!(!bell(2, cx), "the tab being looked at only flashes");
    assert!(bell(1, cx), "the tab behind has a dot");
    cx.simulate_keystrokes(window, "alt-1");
    cx.run_until_parked();
    assert!(!bell(1, cx), "looked at, the dot goes");
}

/// T5: what a program copies (OSC 52) lands in the clipboard, unless
/// `clipboard_write` is off.
#[gpui_kit::test]
fn a_program_copies_to_the_clipboard(cx: &mut TestAppContext) {
    start(cx, 1);
    let copy = |text: &str, cx: &mut TestAppContext| {
        let update =
            molf_proto::Update::Clipboard { session: molf_proto::SessionId(1), primary: false, text: text.into() };
        cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.on_update(crate::gui::table::HERE, update, cx)));
    };
    copy("from opencode", cx);
    assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some("from opencode"));

    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.edit_settings(vec![molf_settings::Edit::set(&["terminal", "clipboard_write"], false)], cx)
        })
    });
    cx.run_until_parked();
    copy("refused", cx);
    assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some("from opencode"));
}

/// A `file://` link opens by the session's own computer, whichever one
/// the settings window is about.
#[gpui_kit::test]
fn a_file_link_is_judged_by_the_sessions_computer(cx: &mut TestAppContext) {
    let (devbox, _) = with_devbox(cx);
    let id = cx.update(|cx| shell::shell(cx).read(cx).model().windows()[0].id);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.spawn_at(devbox, PathBuf::from("/srv"), Place::Window(id), cx);
            shell.set_settings_computer(devbox, cx);
        })
    });
    cx.run_until_parked();
    let opens = |cx: &mut TestAppContext, session: SessionId| {
        cx.update(|cx| {
            let view = shell::shell(cx).read(cx).view(session).cloned().expect("a view");
            view.read(cx).opens_here("file:///etc/hosts", cx)
        })
    };
    assert!(opens(cx, SessionId::new(0, 1)), "this machine's session, with the settings on devbox");
    assert!(!opens(cx, SessionId::new(devbox, 1)), "devbox's file is not this machine's");
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.set_settings_computer(0, cx)));
    assert!(!opens(cx, SessionId::new(devbox, 1)), "nor with the settings here");
}
