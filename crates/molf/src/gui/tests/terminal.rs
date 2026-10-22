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

/// A window with `here` as this machine's stand-in and devbox beside it,
/// a terminal of devbox's in front: devbox, the window, and that session.
fn far_terminal(cx: &mut TestAppContext, here: Daemon) -> (Daemon, AnyWindowHandle, SessionId) {
    launch_with_settings(cx, here, Some(r#"{ "hosts": ["devbox"] }"#));
    let devbox = Others::get(cx, "devbox");
    *devbox.0.machine.borrow_mut() = Some(crate::gui::host::driver::unknown("devbox"));
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_host(1, false, cx)));
    cx.run_until_parked();
    let id = cx.update(|cx| shell::shell(cx).read(cx).model().windows()[0].id);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| shell.spawn_at(1, PathBuf::from("/srv"), Place::Window(id), cx))
    });
    cx.run_until_parked();
    (devbox, cx.windows()[0], SessionId::new(1, 1))
}

/// The middle of the terminal in front of the island.
fn screen(cx: &mut TestAppContext, window: AnyWindowHandle) -> Point<gpui_kit::Pixels> {
    let ws = model(cx);
    let island = ws.windows()[0].groups().find(|g| !g.only_list()).expect("the island's group").id;
    let mut vcx = VisualTestContext::from_window(window, cx);
    center(&mut vcx, leak(format!("body-{}", island.0)))
}

/// Files from the system's file manager, dropped on the terminal in front.
fn drop_files(cx: &mut TestAppContext, window: AnyWindowHandle, paths: &[PathBuf]) {
    let position = screen(cx, window);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let paths = gpui_kit::ExternalPaths(paths.iter().cloned().collect());
    vcx.simulate_event(gpui_kit::FileDropEvent::Entered { position, paths });
    vcx.simulate_event(gpui_kit::FileDropEvent::Pending { position });
    vcx.simulate_event(gpui_kit::FileDropEvent::Submit { position });
    vcx.simulate_event(gpui_kit::FileDropEvent::Ended);
    cx.run_until_parked();
}

/// `item` on the clipboard, pasted into the terminal in front by its key.
fn paste_item(cx: &mut TestAppContext, window: AnyWindowHandle, item: gpui_kit::ClipboardItem) {
    let position = screen(cx, window);
    VisualTestContext::from_window(window, cx).simulate_click(position, Modifiers::default());
    cx.write_to_clipboard(item);
    cx.simulate_keystrokes(window, "ctrl-shift-v");
    cx.run_until_parked();
}

/// What the terminal of `session` pasted into its program.
fn pasted(cx: &mut TestAppContext, session: SessionId) -> Vec<String> {
    cx.update(|cx| shell::shell(cx).read(cx).view(session).expect("a view").read(cx).pasted_for_tests())
}

fn uploads(daemon: &Daemon) -> Vec<molf_proto::Upload> {
    daemon
        .0
        .calls
        .borrow()
        .iter()
        .filter_map(|call| match call {
            Call::Upload(piece) => Some(piece.clone()),
            _ => None,
        })
        .collect()
}

fn png() -> Vec<u8> {
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(3, 2).write_to(&mut png, image::ImageFormat::Png).unwrap();
    png.into_inner()
}

/// D451: a file dropped on a terminal of another host goes there, and what
/// is pasted is its path there — once it is there, never the path on this
/// machine. While it is on its way, the terminal says so.
#[gpui_kit::test]
fn a_file_dropped_on_a_far_terminal_is_pasted_as_its_path_there(cx: &mut TestAppContext) {
    let here = Daemon::default();
    let (devbox, window, session) = far_terminal(cx, here.clone());
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("build log.txt");
    std::fs::write(&file, b"error[E0308]: mismatched types").unwrap();
    devbox.0.hold_uploads.set(true);
    *devbox.0.upload_path.borrow_mut() = Some("/remote runtime/upload\'s/build log.txt".into());
    drop_files(cx, window, std::slice::from_ref(&file));

    let sent = uploads(&devbox);
    assert_eq!(sent.len(), 1, "one piece, to devbox");
    assert_eq!(sent[0].name, "build log.txt");
    assert_eq!(sent[0].bytes, b"error[E0308]: mismatched types");
    assert_eq!(sent[0].session, molf_proto::SessionId(1));
    assert!(uploads(&here).is_empty(), "nothing to this machine's daemon");
    assert!(has(cx, window, "terminal-upload"), "on its way, and said so");
    assert!(pasted(cx, session).is_empty(), "nothing pasted before it is there");

    let replies: Vec<_> = devbox.0.upload_replies.borrow_mut().drain(..).collect();
    for reply in replies {
        reply();
    }
    cx.run_until_parked();
    assert_eq!(pasted(cx, session), [r"/remote\ runtime/upload\'s/build\ log.txt"], "the host path, shell escaped");
    assert!(!has(cx, window, "terminal-upload"));
}

/// D451: several files go one after another and are pasted together, each
/// path its own word; what cannot go stops them all before anything leaves,
/// and a file the host refuses pastes nothing — the person is told why.
#[gpui_kit::test]
fn files_that_cannot_all_go_paste_nothing_and_say_why(cx: &mut TestAppContext) {
    let (devbox, window, session) = far_terminal(cx, Daemon::default());
    let temp = tempfile::tempdir().unwrap();
    let (one, two) = (temp.path().join("one.rs"), temp.path().join("two.md"));
    std::fs::write(&one, b"fn main() {}").unwrap();
    std::fs::write(&two, b"# Two").unwrap();
    drop_files(cx, window, &[one.clone(), two.clone()]);
    let sent = uploads(&devbox);
    assert_eq!(sent.iter().map(|piece| piece.name.as_str()).collect::<Vec<_>>(), ["one.rs", "two.md"]);
    assert_eq!(pasted(cx, session), [format!("/r/uploads/1/{}.rs /r/uploads/1/{}.md", sent[0].upload, sent[1].upload)]);

    let said = |cx: &mut TestAppContext| cx.update(|cx| shell::shell(cx).read(cx).said.clone());
    drop_files(cx, window, &[one.clone(), temp.path().to_path_buf()]);
    assert_eq!(uploads(&devbox).len(), 2, "a folder among them: nothing leaves");
    let folder = temp.path().file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(said(cx), [crate::t!("terminal-upload-folder", name = folder.as_str(), host = "devbox")]);

    devbox.0.refuse_upload.set(true);
    drop_files(cx, window, std::slice::from_ref(&one));
    let reason = crate::t!("error-too-large");
    assert_eq!(
        said(cx).last().cloned(),
        Some(crate::t!("terminal-upload-failed", name = "one.rs", host = "devbox", reason = reason.as_str()))
    );
    assert_eq!(pasted(cx, session).len(), 1, "only the first drop was pasted");
}

/// D451, D365: a picture on the clipboard — a screenshot taken to it — has
/// no path anywhere: it goes to the session's host and is pasted as the
/// path it got there, alone, which Claude Code turns into `[Image #N]`.
#[gpui_kit::test]
fn a_picture_pasted_into_a_far_terminal_is_pasted_as_its_path_there(cx: &mut TestAppContext) {
    let here = Daemon::default();
    let (devbox, window, session) = far_terminal(cx, here.clone());
    let picture = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, png());
    paste_item(cx, window, gpui_kit::ClipboardItem::new_image(&picture));
    let sent = uploads(&devbox);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].bytes, png(), "a PNG goes as it is");
    assert!(uploads(&here).is_empty());
    assert_eq!(pasted(cx, session), [format!("/r/uploads/1/{}.png", sent[0].upload)]);
}

/// D451: text on the clipboard is pasted as it always was, whatever the
/// host; real text wins even alongside files or pictures. Without text,
/// a copied file goes to the session host.
#[gpui_kit::test]
fn a_text_paste_is_as_it_was_and_copied_files_go_as_a_drop(cx: &mut TestAppContext) {
    let (devbox, window, session) = far_terminal(cx, Daemon::default());
    paste_item(cx, window, gpui_kit::ClipboardItem::new_string("cargo test -p molf".into()));
    assert_eq!(pasted(cx, session), ["cargo test -p molf"]);
    assert!(uploads(&devbox).is_empty(), "text goes nowhere first");

    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("Screenshot.png");
    std::fs::write(&file, png()).unwrap();
    let mut copied = gpui_kit::ClipboardItem::new_string("Screenshot.png".into());
    let paths = gpui_kit::ExternalPaths([file].into_iter().collect());
    copied.entries.insert(0, gpui_kit::ClipboardEntry::ExternalPaths(paths.clone()));
    paste_item(cx, window, copied);
    assert_eq!(pasted(cx, session)[1], "Screenshot.png");
    assert!(uploads(&devbox).is_empty(), "real text retains its old priority");

    let mut mixed = gpui_kit::ClipboardItem::new_image(&gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, png()));
    mixed.entries.extend(gpui_kit::ClipboardItem::new_string("caption".into()).entries);
    paste_item(cx, window, mixed);
    assert_eq!(pasted(cx, session)[2], "caption");
    assert!(uploads(&devbox).is_empty());

    paste_item(cx, window, gpui_kit::ClipboardItem { entries: vec![gpui_kit::ClipboardEntry::ExternalPaths(paths)] });
    let sent = uploads(&devbox);
    assert_eq!(sent.len(), 1);
    assert_eq!(pasted(cx, session)[3], format!("/r/uploads/1/{}.png", sent[0].upload));

    paste_item(cx, window, gpui_kit::ClipboardItem::new_string("first line\nsecond line".into()));
    assert!(dialog_open(cx, window), "multiline text still asks");
    assert_eq!(pasted(cx, session).len(), 4, "nothing pasted before confirmation");
    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();
    assert!(!dialog_open(cx, window));
    assert_eq!(pasted(cx, session).len(), 4, "cancel still pastes nothing");
    assert_eq!(uploads(&devbox).len(), 1, "text does not become an upload");
}

/// D451: a terminal of this machine is handed the paths here, escaped for
/// its shell, and nothing is sent anywhere.
#[gpui_kit::test]
fn a_terminal_here_is_handed_the_paths_here(cx: &mut TestAppContext) {
    let here = Daemon::default();
    let window = start_with(cx, 1, here.clone());
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("Screenshot 1.png");
    std::fs::write(&file, png()).unwrap();
    drop_files(cx, window, std::slice::from_ref(&file));
    let path = file.to_string_lossy().replace(' ', r"\ ");
    assert_eq!(pasted(cx, SessionId::new(0, 1)), [path], "the path here");
    assert!(uploads(&here).is_empty(), "nothing sent");
    assert!(terminal_focused(window, 1, cx), "the keyboard is where the file went");
    let image = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, png());
    paste_item(cx, window, gpui_kit::ClipboardItem::new_image(&image));
    assert_eq!(pasted(cx, SessionId::new(0, 1)).len(), 1, "local image-only paste is unchanged");
    let local = file.to_string_lossy().into_owned();
    paste_item(
        cx,
        window,
        gpui_kit::ClipboardItem {
            entries: vec![gpui_kit::ClipboardEntry::ExternalPaths(gpui_kit::ExternalPaths(
                [file].into_iter().collect(),
            ))],
        },
    );
    assert_eq!(pasted(cx, SessionId::new(0, 1))[1], local, "local clipboard paths retain their old text handling");
    assert!(uploads(&here).is_empty());
}

/// The platform exposes clipboard file URLs as ExternalPaths. Images are
/// normalized to PNG; other files keep their bytes, exactly as a drop does.
#[gpui_kit::test]
fn clipboard_tiff_and_file_urls_reach_the_remote_host(cx: &mut TestAppContext) {
    let (devbox, window, session) = far_terminal(cx, Daemon::default());
    let mut tiff = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(3, 2).write_to(&mut tiff, image::ImageFormat::Tiff).unwrap();
    let tiff = tiff.into_inner();
    let image = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Tiff, tiff.clone());
    paste_item(cx, window, gpui_kit::ClipboardItem::new_image(&image));

    let temp = tempfile::tempdir().unwrap();
    let picture = temp.path().join("Screenshot 2.tiff");
    let document = temp.path().join("notes 2.txt");
    std::fs::write(&picture, &tiff).unwrap();
    std::fs::write(&document, b"notes from here").unwrap();
    for path in [&picture, &document] {
        paste_item(
            cx,
            window,
            gpui_kit::ClipboardItem {
                entries: vec![gpui_kit::ClipboardEntry::ExternalPaths(gpui_kit::ExternalPaths(
                    [path.clone()].into_iter().collect(),
                ))],
            },
        );
    }
    let sent = uploads(&devbox);
    assert_eq!(sent.len(), 3);
    for piece in &sent[..2] {
        assert_eq!(piece.name, "clipboard.png");
        assert_eq!(image::guess_format(&piece.bytes).unwrap(), image::ImageFormat::Png);
        assert_eq!(image::load_from_memory(&piece.bytes).unwrap().width(), 3);
    }
    assert_eq!(sent[2].bytes, b"notes from here");
    assert_eq!(
        pasted(cx, session),
        [
            format!("/r/uploads/1/{}.png", sent[0].upload),
            format!("/r/uploads/1/{}.png", sent[1].upload),
            format!("/r/uploads/1/{}.txt", sent[2].upload),
        ]
    );
    assert_eq!(std::fs::read(&picture).unwrap(), tiff, "the original is never converted in place");
}

#[gpui_kit::test]
fn huge_missing_empty_and_invalid_files_paste_nothing(cx: &mut TestAppContext) {
    let (devbox, window, session) = far_terminal(cx, Daemon::default());
    let temp = tempfile::tempdir().unwrap();
    let huge = temp.path().join("too big.bin");
    std::fs::File::create(&huge).unwrap().set_len(molf_proto::UPLOAD_MAX + 1).unwrap();
    let empty = temp.path().join("empty");
    std::fs::write(&empty, []).unwrap();
    for path in [huge, empty, temp.path().join("missing")] {
        drop_files(cx, window, &[path]);
    }
    let broken = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, b"not a picture".to_vec());
    paste_item(cx, window, gpui_kit::ClipboardItem::new_image(&broken));
    assert!(uploads(&devbox).is_empty());
    assert!(pasted(cx, session).is_empty());
    assert!(!has(cx, window, "terminal-upload"));
    let said = cx.update(|cx| shell::shell(cx).read(cx).said.clone());
    assert_eq!(
        said,
        [
            crate::t!("terminal-upload-too-large", name = "too big.bin", megabytes = "20"),
            crate::t!("terminal-upload-empty", name = "empty"),
            crate::t!("terminal-upload-unreadable", name = "missing"),
            crate::t!("terminal-upload-picture-unreadable"),
        ]
    );
}

/// D364, D458: a file goes in pieces, one after another; a link not yet
/// measured has [`FIRST`](molf_core::upload::FIRST) bytes of it on the
/// way, in two pieces, and one that answers at once gets the rest.
#[gpui_kit::test]
fn uploads_are_chunked_and_a_failed_later_file_pastes_no_paths(cx: &mut TestAppContext) {
    let (devbox, window, session) = far_terminal(cx, Daemon::default());
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("big.bin");
    let second = temp.path().join("second.txt");
    let bytes = vec![42; molf_proto::UPLOAD_PIECE * 5 + 7];
    std::fs::write(&file, &bytes).unwrap();
    std::fs::write(&second, b"second").unwrap();
    devbox.0.hold_uploads.set(true);
    drop_files(cx, window, &[file, second]);
    let first = uploads(&devbox);
    assert_eq!(first.len(), 2, "two pieces on their way");
    assert_eq!(first.iter().map(|piece| piece.bytes.len()).sum::<usize>(), molf_core::upload::FIRST);
    assert!(pasted(cx, session).is_empty());
    let sent_all =
        |devbox: &Daemon| uploads(devbox).iter().map(|piece| piece.bytes.len()).sum::<usize>() == bytes.len();
    for _ in 0..64 {
        if sent_all(&devbox) {
            break;
        }
        for reply in devbox.0.upload_replies.take() {
            reply();
        }
        cx.run_until_parked();
    }
    let sent = uploads(&devbox);
    assert!(sent.iter().all(|piece| piece.upload == sent[0].upload && piece.size == bytes.len() as u64));
    assert_eq!(sent.iter().flat_map(|piece| piece.bytes.clone()).collect::<Vec<_>>(), bytes);
    let mut offset = 0;
    for piece in &sent {
        assert_eq!(piece.offset, offset, "each where the one before ended");
        assert!(piece.bytes.len() <= molf_proto::UPLOAD_PIECE);
        offset += piece.bytes.len() as u64;
    }
    devbox.0.refuse_upload.set(true);
    devbox.0.hold_uploads.set(false);
    for reply in devbox.0.upload_replies.take() {
        reply();
    }
    cx.run_until_parked();
    assert_eq!(uploads(&devbox).len(), sent.len() + 1, "the second file was attempted");
    assert!(pasted(cx, session).is_empty(), "the first file's path is also withheld");
    assert!(!has(cx, window, "terminal-upload"));
}

/// A queued drop belongs to the process it was made for; skipping an old
/// drop must still allow one made after the restart to reach the new shell.
#[gpui_kit::test]
fn a_restart_discards_old_upload_paths_but_keeps_new_drops(cx: &mut TestAppContext) {
    let (devbox, window, session) = far_terminal(cx, Daemon::default());
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("note.txt");
    std::fs::write(&file, b"note").unwrap();
    devbox.0.hold_uploads.set(true);
    drop_files(cx, window, std::slice::from_ref(&file));
    drop_files(cx, window, std::slice::from_ref(&file));
    assert_eq!(uploads(&devbox).len(), 1, "the second drop waits");
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let mut info = shell.session(session).unwrap().clone();
            info.incarnation += 1;
            shell.on_update(1, Update::SessionChanged { session: info }, cx);
        })
    });
    cx.run_until_parked();
    drop_files(cx, window, std::slice::from_ref(&file));
    for reply in devbox.0.upload_replies.take() {
        reply();
    }
    cx.run_until_parked();
    assert_eq!(uploads(&devbox).len(), 2, "the new drop follows, the stale queued drop never uploads");
    assert!(pasted(cx, session).is_empty(), "the in-flight old drop never pastes");
    for reply in devbox.0.upload_replies.take() {
        reply();
    }
    cx.run_until_parked();
    let sent = uploads(&devbox);
    assert_eq!(pasted(cx, session), [format!("/r/uploads/1/{}.txt", sent[1].upload)]);
    assert!(!has(cx, window, "terminal-upload"));
}
