//! Files into a session (D315): dropped, pasted, chosen — the path of a
//! file here into a session here, a copy and its path into a session on
//! another host.

use gpui_kit::{ClipboardEntry, ClipboardItem, ExternalPaths, FileDropEvent, Image, ImageFormat};

use super::*;

fn pasted(cx: &mut TestAppContext, session: SessionId) -> Vec<String> {
    cx.update(|cx| shell::shell(cx).read(cx).view(session).expect("a view").read(cx).pasted.borrow().clone())
}

fn files_begun(daemon: &Daemon) -> Vec<String> {
    let calls = daemon.0.calls.borrow();
    calls
        .iter()
        .filter_map(|call| match call {
            Call::FileBegin { name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect()
}

/// Files from a file manager held over the terminal and let go.
fn drop_on_terminal(cx: &mut TestAppContext, window: AnyWindowHandle, paths: &[&std::path::Path]) {
    let mut vcx = VisualTestContext::from_window(window, cx);
    let body = body_selector(&model(&mut vcx), 0);
    let at = center(&mut vcx, body);
    let paths = ExternalPaths(paths.iter().map(|path| path.to_path_buf()).collect());
    vcx.simulate_event(FileDropEvent::Entered { position: at, paths });
    vcx.simulate_event(FileDropEvent::Pending { position: at });
    vcx.simulate_event(FileDropEvent::Submit { position: at });
    vcx.run_until_parked();
}

/// A session of devbox in the one window, in front.
fn devbox_session(cx: &mut TestAppContext) -> (Daemon, AnyWindowHandle) {
    let (devbox, window) = with_devbox(cx);
    let id = cx.update(|cx| shell::shell(cx).read(cx).model().windows()[0].id);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| shell.spawn_at(devbox, PathBuf::from("/srv"), Place::Window(id), cx))
    });
    cx.run_until_parked();
    (Others::get(cx, "devbox"), window)
}

/// T5a: a file dropped on a session of this machine is there already
/// — its path goes in, quoted as a shell needs, and nothing is copied.
#[gpui_kit::test]
fn a_file_dropped_here_pastes_its_path(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 1, daemon.clone());
    let dir = tempfile::tempdir().unwrap();
    let (plain, spaced) = (dir.path().join("shot.png"), dir.path().join("my shot.png"));
    std::fs::write(&plain, b"png").unwrap();
    std::fs::write(&spaced, b"png").unwrap();
    drop_on_terminal(cx, window, &[&plain, &spaced]);
    let expected = format!("{} '{}' ", plain.display(), spaced.display());
    assert_eq!(pasted(cx, SessionId::new(0, 1)), [expected]);
    assert_eq!(files_begun(&daemon), Vec::<String>::new(), "nothing copied");
}

/// T5a: on a session of devbox the file goes there and the
/// path devbox answered goes in; a folder stays here, said why.
#[gpui_kit::test]
fn a_file_dropped_on_another_host_goes_there(cx: &mut TestAppContext) {
    let (devbox, window) = devbox_session(cx);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("shot.png");
    std::fs::write(&file, vec![1u8; 300 * 1024]).unwrap();
    let folder = dir.path().join("logs");
    std::fs::create_dir(&folder).unwrap();
    drop_on_terminal(cx, window, &[&file, &folder]);
    assert_eq!(files_begun(&devbox), ["shot.png"]);
    let calls = devbox.0.calls.borrow().clone();
    let pieces: Vec<u64> = calls
        .iter()
        .filter_map(|call| match call {
            Call::FileChunk { data, .. } => Some(data.len() as u64),
            _ => None,
        })
        .collect();
    assert_eq!(pieces.iter().sum::<u64>(), 300 * 1024, "all of it");
    assert!(pieces.len() > 1 && pieces.iter().all(|piece| *piece <= molf_client::upload::PIECE as u64), "in pieces");
    assert!(calls.iter().any(|call| matches!(call, Call::FileEnd { .. })));
    assert_eq!(pasted(cx, SessionId::new(1, 1)), ["/r/files/shot.png "]);
    let said = cx.update(|cx| shell::shell(cx).read(cx).said.clone());
    assert_eq!(said, ["Folders can't be sent to devbox."]);
}

/// D343: files held over a session of devbox tint the panel — no
/// frame, no words, the same as here; let go elsewhere, the tint is gone.
#[gpui_kit::test]
fn files_held_over_a_session_tint_its_panel(cx: &mut TestAppContext) {
    let (_devbox, window) = devbox_session(cx);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let body = body_selector(&model(&mut vcx), 0);
    let at = center(&mut vcx, body);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("drop-hint").is_none(), "nothing held yet");
    let paths = ExternalPaths([PathBuf::from("/tmp/shot.png")].into_iter().collect());
    vcx.simulate_event(FileDropEvent::Entered { position: at, paths });
    vcx.simulate_event(FileDropEvent::Pending { position: at });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("drop-hint").is_some(), "the tint over the terminal");
    vcx.simulate_event(FileDropEvent::Exited);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("drop-hint").is_none(), "gone with the files");
}

/// T5a: a picture in the clipboard goes to the session's computer as a
/// file — this one's too, where it has no file yet — and its path goes in.
/// Text in the clipboard is pasted as text, as ever.
#[gpui_kit::test]
fn a_pasted_picture_goes_in_as_a_file(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 1, daemon.clone());
    let image = Image::from_bytes(ImageFormat::Png, b"\x89PNG".to_vec());
    cx.write_to_clipboard(ClipboardItem { entries: vec![ClipboardEntry::Image(image)] });
    cx.simulate_keystrokes(window, "ctrl-shift-v");
    cx.run_until_parked();
    let begun = files_begun(&daemon);
    assert_eq!(begun.len(), 1);
    assert!(begun[0].starts_with("pasted-") && begun[0].ends_with(".png"), "{begun:?}");
    assert_eq!(pasted(cx, SessionId::new(0, 1)), [format!("/r/files/{} ", begun[0])]);

    cx.write_to_clipboard(ClipboardItem::new_string("echo hi".into()));
    cx.simulate_keystrokes(window, "ctrl-shift-v");
    cx.run_until_parked();
    assert_eq!(pasted(cx, SessionId::new(0, 1)).last().map(String::as_str), Some("echo hi"));
    assert_eq!(files_begun(&daemon).len(), 1, "text is no file");
}

/// T5a, D341: files copied in a file manager come with their names as text
/// beside them (Finder, Nautilus); the files win, and go to devbox.
#[gpui_kit::test]
fn copied_files_go_as_files_not_as_their_names(cx: &mut TestAppContext) {
    let (devbox, window) = devbox_session(cx);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("shot.png");
    std::fs::write(&file, b"png").unwrap();
    let mut entries = vec![ClipboardEntry::ExternalPaths(ExternalPaths([file].into_iter().collect()))];
    entries.extend(ClipboardItem::new_string("shot.png".into()).entries);
    cx.write_to_clipboard(ClipboardItem { entries });
    cx.simulate_keystrokes(window, "ctrl-shift-v");
    cx.run_until_parked();
    assert_eq!(files_begun(&devbox), ["shot.png"]);
    assert_eq!(pasted(cx, SessionId::new(1, 1)), ["/r/files/shot.png "]);
}

/// A file that takes its time is an Activity entry after half a second,
/// with how far it got, and its Stop stops it: deleted over there, nothing
/// pasted (D343).
#[gpui_kit::test]
fn a_slow_file_is_an_entry_and_stops_on_stop(cx: &mut TestAppContext) {
    let (devbox, window) = devbox_session(cx);
    devbox.0.slow_files.set(true);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("video.mp4");
    std::fs::write(&file, vec![0u8; 2_000_000]).unwrap();
    drop_on_terminal(cx, window, &[&file]);
    let session = SessionId::new(1, 1);
    let sending =
        |cx: &mut TestAppContext| cx.update(|cx| shell::shell(cx).read(cx).view(session).unwrap().read(cx).sending());
    assert_eq!(sending(cx), Some(("video.mp4".into(), 0, 2_000_000, false)), "no entry yet");
    assert!(!has(cx, window, "activity"));
    cx.executor().advance_clock(std::time::Duration::from_millis(600));
    cx.run_until_parked();
    assert_eq!(sending(cx).map(|s| s.3), Some(true));
    press(cx, window, "activity");
    press(cx, window, "activity-0-act-0");
    cx.run_until_parked();
    assert_eq!(sending(cx), None);
    assert!(!has(cx, window, "activity"), "the entry went with it");
    assert!(devbox.0.calls.borrow().iter().any(|call| matches!(call, Call::FileCancel { .. })), "deleted there");
    assert_eq!(pasted(cx, session), Vec::<String>::new());
}

/// A file that does not arrive is a failure the person caused (D343): a
/// toast that says so, kept in Activity with Retry; Retry sends the whole
/// batch again, and its paths go in once it arrives.
#[gpui_kit::test]
fn a_file_that_did_not_arrive_is_sent_again_on_retry(cx: &mut TestAppContext) {
    let (devbox, window) = devbox_session(cx);
    devbox.0.refuse_files.set(true);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("shot.png");
    std::fs::write(&file, b"png").unwrap();
    drop_on_terminal(cx, window, &[&file]);
    let session = SessionId::new(1, 1);
    let said = cx.update(|cx| shell::shell(cx).read(cx).said.clone());
    let expected = format!(
        "{} / {}",
        crate::t!("file-not-sent", name = "shot.png", host = "devbox"),
        crate::t!("file-not-sent-lost")
    );
    assert_eq!(said, [expected], "said once, as a toast");
    assert_eq!(pasted(cx, session), Vec::<String>::new(), "nothing pasted");

    devbox.0.refuse_files.set(false);
    press(cx, window, "activity");
    press(cx, window, "activity-0-act-0");
    cx.run_until_parked();
    assert_eq!(files_begun(&devbox), ["shot.png", "shot.png"], "the batch again");
    assert_eq!(pasted(cx, session), ["/r/files/shot.png "]);
    assert!(!has(cx, window, "activity"), "the entry went with the retry");
}
