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
                .update(cx, |shell, cx| shell.on_update(crate::gui::table::LOCAL, molf_proto::Update::Meta(meta), cx));
        })
    };
    ring(1, cx);
    ring(2, cx);
    assert!(!bell(2, cx), "the tab being looked at only flashes");
    assert!(bell(1, cx), "the tab behind has a dot");
    cx.simulate_keystrokes(window, "ctrl-1");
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
        cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.on_update(crate::gui::table::LOCAL, update, cx)));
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

/// A `file://` link opens by the session's own host, whichever one
/// the settings window is about.
#[gpui_kit::test]
fn a_file_link_is_judged_by_the_sessions_host(cx: &mut TestAppContext) {
    let (devbox, _) = with_devbox(cx);
    let id = cx.update(|cx| shell::shell(cx).read(cx).model().windows()[0].id);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.spawn_at(devbox, PathBuf::from("/srv"), Place::Window(id), cx);
            shell.set_settings_host(devbox, cx);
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
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.set_settings_host(0, cx)));
    assert!(!opens(cx, SessionId::new(devbox, 1)), "nor with the settings here");
}

/// T8, T9: with the modifier, a click on a link opens it even while the
/// program has the mouse — as agents that take it for the whole session do —
/// and the program hears neither the press nor its release. Anywhere else the
/// same click is the program's.
#[gpui_kit::test]
fn a_link_opens_while_the_program_has_the_mouse(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let text = "see https://example.com now";
    let row: molf_proto::Line = std::sync::Arc::from(vec![molf_proto::Span::plain(text)]);
    let blank: molf_proto::Line = std::sync::Arc::from(Vec::new());
    let update = Update::Screen {
        delta: molf_proto::ScreenDelta {
            session: molf_proto::SessionId(1),
            incarnation: 1,
            generation: 1,
            cols: Some(80),
            rows_total: Some(5),
            full: true,
            scroll: 0,
            rows: (0..5).map(|r| molf_proto::Row(r, if r == 0 { row.clone() } else { blank.clone() })).collect(),
            around: Vec::new(),
            cursor: Some(molf_proto::Cursor::Hidden),
            colours: Some((None, None)),
            scrollback: None,
            history_revision: Some(1),
            mouse: Some(true),
            marks: None,
            images: None,
        },
    };
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.on_update(crate::gui::table::LOCAL, update, cx)));
    cx.run_until_parked();
    let at = |col: u16, cx: &mut TestAppContext| {
        cx.update(|cx| {
            let view = shell::shell(cx).read(cx).view(SessionId::new(0, 1)).expect("a view").clone();
            view.read(cx).cell_center(col, 0)
        })
    };
    let mice = |cx: &mut TestAppContext| {
        cx.update(|cx| shell::shell(cx).read(cx).view(SessionId::new(0, 1)).expect("a view").read(cx).mice.get())
    };
    let modifier = if cfg!(target_os = "macos") { Modifiers::command() } else { Modifiers::control() };
    let mut vcx = VisualTestContext::from_window(window, cx);

    let link = at(text.find("example").unwrap() as u16, &mut vcx);
    vcx.simulate_mouse_down(link, MouseButton::Left, modifier);
    vcx.simulate_mouse_up(link, MouseButton::Left, modifier);
    vcx.run_until_parked();
    assert_eq!(vcx.opened_url().as_deref(), Some("https://example.com"));
    assert_eq!(mice(&mut vcx), 0, "the program heard nothing of it");

    let word = at(1, &mut vcx);
    vcx.simulate_mouse_down(word, MouseButton::Left, modifier);
    vcx.simulate_mouse_up(word, MouseButton::Left, modifier);
    vcx.run_until_parked();
    assert_eq!(mice(&mut vcx), 2, "off the link, press and release are the program's");
}

/// Whether a session's view takes screens, and how often it let go of them
/// for being out of sight (T2a).
fn on_view(cx: &mut TestAppContext, session: u64) -> (bool, u32) {
    cx.update(|cx| {
        let view = shell::shell(cx).read(cx).view(SessionId::new(0, session)).expect("a view").clone();
        let view = view.read(cx);
        (view.on_view(), view.let_go)
    })
}

fn wait(cx: &mut TestAppContext, seconds: u64) {
    cx.executor().advance_clock(std::time::Duration::from_secs(seconds));
    cx.run_until_parked();
}

/// T2a: a tab behind another lets go of its screens after a while; a quick
/// look away and back costs nothing, and shown again it takes them anew.
#[gpui_kit::test]
fn a_tab_out_of_sight_lets_go_of_its_screens(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    assert_eq!(on_view(cx, 2), (true, 0));
    assert!(!on_view(cx, 1).0, "behind the selected tab");

    // Back and forth within the grace: nothing is let go.
    cx.simulate_keystrokes(window, "ctrl-1");
    cx.run_until_parked();
    wait(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-2");
    cx.run_until_parked();
    wait(cx, 2);
    assert_eq!(on_view(cx, 1), (false, 0), "a glance away keeps the screens");
    assert_eq!(on_view(cx, 2), (true, 0));

    wait(cx, 4);
    assert_eq!(on_view(cx, 1), (false, 1), "out of sight long enough, it lets go");
    assert_eq!(on_view(cx, 2), (true, 0), "the tab on view keeps them");

    cx.simulate_keystrokes(window, "ctrl-1");
    cx.run_until_parked();
    assert_eq!(on_view(cx, 1), (true, 1), "shown again, it takes them");
}

/// T2a: a window nobody can see — minimized, covered — lets go of the
/// screens of the tab on view in it too, and takes them again once seen.
#[gpui_kit::test]
fn a_window_out_of_sight_lets_go_of_its_screens(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    assert_eq!(on_view(cx, 1), (true, 0));

    cx.simulate_window_visibility_change(window, gpui_kit::WindowVisibility::Hidden);
    cx.run_until_parked();
    wait(cx, 6);
    assert_eq!(on_view(cx, 1), (false, 1), "out of sight, the window lets go");

    cx.simulate_window_visibility_change(window, gpui_kit::WindowVisibility::Visible);
    cx.run_until_parked();
    assert_eq!(on_view(cx, 1), (true, 1), "seen again, it takes them back");
}
