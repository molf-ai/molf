//! Pictures in a terminal (T16, D363), from a screen that names one to the
//! frame that draws it: asked for, turned into what GPUI draws, a frame
//! while it is on its way, and let go.

use molf_proto::{CellPixels, ImageFormat, Placement, ScreenDelta, Scrollbar};

use super::*;

/// A screen of five blank rows whose first is absolute row `offset`.
fn screen(session: u64, generation: u64, offset: u64, images: Option<Vec<Placement>>) -> Update {
    let blank: molf_proto::Line = std::sync::Arc::from(Vec::new());
    Update::Screen {
        delta: ScreenDelta {
            session: molf_proto::SessionId(session),
            incarnation: 1,
            generation,
            cols: Some(80),
            rows_total: Some(5),
            full: true,
            scroll: 0,
            rows: (0..5).map(|row| molf_proto::Row(row, blank.clone())).collect(),
            around: Vec::new(),
            cursor: Some(molf_proto::Cursor::Hidden),
            colours: Some((None, None)),
            scrollback: Some(Scrollbar { total: 50, offset, len: 5 }),
            history_revision: Some(1),
            mouse: Some(false),
            marks: None,
            images,
        },
    }
}

/// Picture `image` over four cells by two, from absolute row `row`.
fn placed(image: u64, row: i64) -> Placement {
    Placement {
        image,
        row,
        col: 2,
        cols: 4,
        rows: 2,
        offset: (0, 0),
        size: (40, 40),
        source: (0, 0, 2, 1),
        z: 0,
        cell: CellPixels(10, 20),
    }
}

fn send(cx: &mut TestAppContext, update: Update) {
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.on_update(crate::gui::table::LOCAL, update, cx)));
    cx.run_until_parked();
}

/// What the frame of `session` would draw of its pictures.
fn drawn(cx: &mut TestAppContext, window: AnyWindowHandle, session: u64) -> Vec<(u64, String)> {
    VisualTestContext::from_window(window, cx).update(|window, cx| {
        let view = shell::shell(cx).read(cx).view(SessionId::new(0, session)).unwrap().clone();
        view.update(cx, |view, cx| view.pictures_drawn(window, cx))
    })
}

/// The calls about pictures the daemon was made, a word each.
fn asked(daemon: &Daemon) -> Vec<String> {
    daemon
        .0
        .calls
        .borrow()
        .iter()
        .filter_map(|call| match call {
            Call::ImageBegin { session, image } => Some(format!("begin {image} of {}", session.0)),
            Call::ImageChunk { image, offset, len, .. } => Some(format!("piece {image} {offset}+{len}")),
            _ => None,
        })
        .collect()
}

/// The picture the shell holds under `image`, if it holds one.
fn held(cx: &mut TestAppContext, image: u64) -> Option<std::sync::Arc<gpui_kit::RenderImage>> {
    cx.update(|cx| match shell::shell(cx).read(cx).picture(crate::gui::table::LOCAL, image) {
        molf_client::images::Look::Held(picture) => Some(picture.clone()),
        _ => None,
    })
}

/// Whether `window`'s atlas has the texture, after a frame.
fn in_atlas(cx: &mut TestAppContext, window: AnyWindowHandle, picture: &gpui_kit::RenderImage) -> bool {
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
    vcx.update(|window, _| window.has_image_atlas_entry(picture))
}

/// A screen names a picture: the window asks for it, in the engine's own
/// bytes from a daemon on this machine, draws it, and — no screen naming
/// it any more and nothing to keep it for — lets its texture go.
#[gpui_kit::test]
fn a_picture_a_screen_names_is_fetched_drawn_and_let_go(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    daemon.0.pictures.borrow_mut().insert(7, (2, 1, ImageFormat::Rgba, vec![1, 2, 3, 255, 4, 5, 6, 255]));
    // Nothing kept beyond what is on screen.
    launch_with_settings(cx, daemon.clone(), Some(r#"{ "terminal": { "images_cache_mb": 0 } }"#));
    let window = cx.windows()[0];

    send(cx, screen(1, 1, 10, Some(vec![placed(7, 11)])));
    assert_eq!(asked(&daemon), ["begin 7 of 1", "piece 7 0+8"]);
    assert_eq!(drawn(cx, window, 1), [(7, "picture 2x1".to_string())]);
    let picture = held(cx, 7).expect("held");
    assert!(in_atlas(cx, window, &picture), "painted: the atlas has it");

    // The same screen again asks for nothing.
    send(cx, screen(1, 2, 10, None));
    assert_eq!(asked(&daemon).len(), 2);

    // Deleted there: the screen names none.
    send(cx, screen(1, 3, 10, Some(Vec::new())));
    assert!(drawn(cx, window, 1).is_empty());
    assert!(held(cx, 7).is_none());
    assert!(!in_atlas(cx, window, &picture), "and its texture is out of the atlas");
}

/// Over a slow link: nothing for the first moment, then a frame where the
/// picture will be, a bar as its bytes come, and the picture.
#[gpui_kit::test]
fn a_picture_on_its_way_has_a_frame_and_a_bar(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    // 200 by 120 of grey: 24 000 bytes, two pieces.
    daemon.0.pictures.borrow_mut().insert(7, (200, 120, ImageFormat::Gray, vec![9; 24_000]));
    daemon.0.slow_pictures.set(true);
    let window = start_with(cx, 1, daemon.clone());

    send(cx, screen(1, 1, 10, Some(vec![placed(7, 11)])));
    assert_eq!(asked(&daemon), ["begin 7 of 1"]);
    assert!(drawn(cx, window, 1).is_empty(), "not yet: on this machine it would be here already");

    cx.executor().advance_clock(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(drawn(cx, window, 1), [(7, "coming".to_string())], "a frame, and no bar before its size is known");

    daemon.let_pictures(1);
    cx.run_until_parked();
    assert_eq!(asked(&daemon)[1..], ["piece 7 0+16384", "piece 7 16384+7616"]);
    assert_eq!(drawn(cx, window, 1), [(7, "coming 0%".to_string())]);
    daemon.let_pictures(1);
    cx.run_until_parked();
    assert_eq!(drawn(cx, window, 1), [(7, "coming 68%".to_string())]);
    daemon.let_pictures(1);
    cx.run_until_parked();
    assert_eq!(drawn(cx, window, 1), [(7, "picture 200x120".to_string())]);
}

/// `terminal.show_images: false`: this window neither asks nor draws.
#[gpui_kit::test]
fn pictures_not_shown_here_are_not_asked_for(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    daemon.0.pictures.borrow_mut().insert(7, (2, 1, ImageFormat::Gray, vec![1, 2]));
    launch_with_settings(cx, daemon.clone(), Some(r#"{ "terminal": { "show_images": false } }"#));
    let window = cx.windows()[0];
    send(cx, screen(1, 1, 10, Some(vec![placed(7, 11)])));
    assert!(asked(&daemon).is_empty());
    assert!(drawn(cx, window, 1).is_empty());
}

/// Only what is seen is asked for: a tab behind another names nothing
/// until it is shown — and then asks at once.
#[gpui_kit::test]
fn a_tab_out_of_sight_asks_for_no_pictures(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    daemon.0.pictures.borrow_mut().insert(7, (2, 1, ImageFormat::Gray, vec![1, 2]));
    let window = start_with(cx, 2, daemon.clone());
    // Session 1 is behind session 2.
    send(cx, screen(1, 1, 10, Some(vec![placed(7, 11)])));
    assert!(asked(&daemon).is_empty());

    cx.simulate_keystrokes(window, "ctrl-1");
    cx.run_until_parked();
    assert_eq!(asked(&daemon), ["begin 7 of 1", "piece 7 0+2"]);
    assert_eq!(drawn(cx, window, 1), [(7, "picture 2x1".to_string())]);
}

/// What the daemon no longer has is drawn as nothing; what came and is no
/// picture, as an empty frame — and neither is asked for again while the
/// screen names it.
#[gpui_kit::test]
fn a_picture_gone_draws_nothing_and_one_unusable_an_empty_frame(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    // Eight bytes that claim to be three pixels of RGBA.
    daemon.0.pictures.borrow_mut().insert(8, (3, 1, ImageFormat::Rgba, vec![0; 8]));
    let window = start_with(cx, 1, daemon.clone());
    send(cx, screen(1, 1, 10, Some(vec![placed(7, 11), placed(8, 12)])));
    assert_eq!(asked(&daemon), ["begin 7 of 1", "begin 8 of 1"]);
    assert_eq!(drawn(cx, window, 1), [(8, "unusable".to_string())]);
    send(cx, screen(1, 2, 9, None));
    assert_eq!(asked(&daemon).len(), 2);
}

/// A full-screen program came and went between two frames of this window:
/// the daemon, asked in between, said the picture was gone — and then told
/// the pictures anew. The set still names it, and the window asks again;
/// the same set a second time is not a reason to.
#[gpui_kit::test]
fn a_picture_called_gone_is_asked_for_again_when_the_screen_is_told_anew(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 1, daemon.clone());
    send(cx, screen(1, 1, 10, Some(vec![placed(7, 11)])));
    assert_eq!(asked(&daemon), ["begin 7 of 1"], "answered: gone");
    assert!(drawn(cx, window, 1).is_empty());
    // A screen that says nothing of pictures is not their being told.
    send(cx, screen(1, 2, 10, None));
    assert_eq!(asked(&daemon).len(), 1);

    daemon.0.pictures.borrow_mut().insert(7, (2, 1, ImageFormat::Gray, vec![1, 2]));
    send(cx, screen(1, 3, 10, Some(vec![placed(7, 11)])));
    assert_eq!(asked(&daemon)[1..], ["begin 7 of 1", "piece 7 0+2"]);
    assert_eq!(drawn(cx, window, 1), [(7, "picture 2x1".to_string())]);
}

/// What is held outlives a connection that broke and is good for the same
/// start of the daemon; another start means other pictures under the same
/// keys, and those held go — out of the atlas too.
#[gpui_kit::test]
fn held_pictures_outlive_a_broken_connection_but_not_the_daemons_run(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    daemon.0.pictures.borrow_mut().insert(7, (2, 1, ImageFormat::Gray, vec![1, 2]));
    let window = start_with(cx, 1, daemon.clone());
    let on_shell = |cx: &mut TestAppContext, f: fn(&mut Shell, &mut gpui_kit::Context<Shell>)| {
        cx.update(|cx| shell::shell(cx).update(cx, f));
        cx.run_until_parked();
    };
    on_shell(cx, |shell, cx| shell.pictures_connected(crate::gui::table::LOCAL, Some("run-a".into()), cx));
    send(cx, screen(1, 1, 10, Some(vec![placed(7, 11)])));
    let picture = held(cx, 7).expect("held");
    assert!(in_atlas(cx, window, &picture));

    on_shell(cx, |shell, _| shell.pictures_interrupted(crate::gui::table::LOCAL));
    assert!(held(cx, 7).is_some(), "drawn while the link is down");
    on_shell(cx, |shell, cx| shell.pictures_connected(crate::gui::table::LOCAL, Some("run-a".into()), cx));
    assert!(held(cx, 7).is_some(), "the same start of the daemon: the same picture");
    assert_eq!(asked(&daemon).len(), 2, "and nothing asked again");

    on_shell(cx, |shell, cx| shell.pictures_connected(crate::gui::table::LOCAL, Some("run-b".into()), cx));
    assert!(held(cx, 7).is_none(), "another start: key 7 is another picture");
    assert!(!in_atlas(cx, window, &picture));
}

/// What a connection that broke took with it is asked for again over the
/// next, not left as it was: the pieces on their way, and the wait.
#[gpui_kit::test]
fn a_picture_on_its_way_when_the_connection_broke_is_asked_for_anew(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    daemon.0.pictures.borrow_mut().insert(7, (2, 1, ImageFormat::Gray, vec![1, 2]));
    daemon.0.slow_pictures.set(true);
    let window = start_with(cx, 1, daemon.clone());
    send(cx, screen(1, 1, 10, Some(vec![placed(7, 11)])));
    assert_eq!(asked(&daemon), ["begin 7 of 1"]);

    cx.update(|cx| shell::shell(cx).update(cx, |shell, _| shell.pictures_interrupted(crate::gui::table::LOCAL)));
    // The old connection's answer, late: nobody's.
    daemon.let_pictures(1);
    cx.run_until_parked();
    assert_eq!(asked(&daemon).len(), 1, "no piece asked on the word of a connection that is gone");

    daemon.0.slow_pictures.set(false);
    // The next connection shows the screen again.
    send(cx, screen(1, 2, 10, Some(vec![placed(7, 11)])));
    assert_eq!(asked(&daemon)[1..], ["begin 7 of 1", "piece 7 0+2"]);
    assert_eq!(drawn(cx, window, 1), [(7, "picture 2x1".to_string())]);
}

/// A picture scrolled past while it was on its way is cancelled: the
/// daemon is told, so that it makes nothing for nobody.
#[gpui_kit::test]
fn a_picture_no_longer_named_while_on_its_way_is_cancelled(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    daemon.0.pictures.borrow_mut().insert(7, (2, 1, ImageFormat::Gray, vec![1, 2]));
    daemon.0.slow_pictures.set(true);
    start_with(cx, 1, daemon.clone());
    let cancelled = |daemon: &Daemon| {
        daemon.0.calls.borrow().iter().filter(|call| matches!(call, Call::ImageCancel { image: 7, .. })).count()
    };
    send(cx, screen(1, 1, 10, Some(vec![placed(7, 11)])));
    assert_eq!(asked(&daemon), ["begin 7 of 1"]);
    assert_eq!(cancelled(&daemon), 0);
    send(cx, screen(1, 2, 10, Some(Vec::new())));
    assert_eq!(cancelled(&daemon), 1);
    // And one that was held is not: there is nothing to take back.
    daemon.let_pictures(1);
    cx.run_until_parked();
    assert_eq!(cancelled(&daemon), 1);
}
