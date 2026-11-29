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

// ------------------------------------------------------------ the viewer

/// The same screen with the program holding the mouse.
fn with_mouse(mut update: Update) -> Update {
    if let Update::Screen { delta } = &mut update {
        delta.mouse = Some(true);
    }
    update
}

/// The modifier of a link: `cmd` on a Mac, `ctrl` elsewhere.
fn modifier() -> Modifiers {
    if cfg!(target_os = "macos") { Modifiers::command() } else { Modifiers::control() }
}

/// The middle of a cell of session 1's terminal.
fn cell(cx: &mut TestAppContext, col: u16, row: u16) -> Point<gpui_kit::Pixels> {
    cx.update(|cx| shell::shell(cx).read(cx).view(SessionId::new(0, 1)).expect("a view").read(cx).cell_center(col, row))
}

/// How many mouse events session 1's program was sent.
fn mice(cx: &mut TestAppContext) -> u32 {
    cx.update(|cx| shell::shell(cx).read(cx).view(SessionId::new(0, 1)).expect("a view").read(cx).mice.get())
}

fn click_with(cx: &mut TestAppContext, window: AnyWindowHandle, at: Point<gpui_kit::Pixels>, modifiers: Modifiers) {
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.simulate_mouse_down(at, MouseButton::Left, modifiers);
    vcx.simulate_mouse_up(at, MouseButton::Left, modifiers);
    vcx.run_until_parked();
}

/// Whether a picture is open over the first window, as the shell has it.
fn viewing(cx: &mut TestAppContext) -> bool {
    cx.update(|cx| {
        let shell = shell::shell(cx).read(cx);
        shell.viewed_picture(shell.model().windows()[0].id).is_some()
    })
}

/// Where the open picture lies in its viewer: x, y, width, height.
fn viewed_at(cx: &mut TestAppContext) -> (f32, f32, f32, f32) {
    cx.update(|cx| {
        let view = shell::shell(cx).read(cx).layout.windows.values().next().expect("a window").1.clone();
        view.read(cx).viewed_at().expect("a picture laid out")
    })
}

/// D365, T9: with the modifier, a click on a picture opens it even while
/// the program has the mouse, and the program hears neither the press nor
/// its release; `Escape` closes it and the terminal has the keyboard
/// again. Anywhere else the same click is the program's.
#[gpui_kit::test]
fn a_picture_opens_like_a_link_while_the_program_has_the_mouse(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    daemon.0.pictures.borrow_mut().insert(7, (2, 1, ImageFormat::Rgba, vec![1, 2, 3, 255, 4, 5, 6, 255]));
    let window = start_with(cx, 1, daemon.clone());
    send(cx, with_mouse(screen(1, 1, 10, Some(vec![placed(7, 11)]))));
    assert_eq!(drawn(cx, window, 1), [(7, "picture 2x1".to_string())]);

    // The picture stands on columns 2 to 5 of rows 1 and 2.
    let on = cell(cx, 3, 1);
    click_with(cx, window, on, Modifiers::default());
    assert!(!viewing(cx), "without the modifier a click is the program's");
    assert_eq!(mice(cx), 2);

    click_with(cx, window, on, modifier());
    assert!(viewing(cx));
    assert!(has(cx, window, "Picture"), "the layer is over the window");
    assert_eq!(mice(cx), 2, "the program heard nothing of it");
    assert!(!terminal_focused(window, 1, cx), "the keyboard is the viewer's");

    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();
    assert!(!viewing(cx));
    assert!(!has(cx, window, "Picture"));
    assert!(terminal_focused(window, 1, cx), "and the terminal's again");
    assert_eq!(mice(cx), 2);

    let off = cell(cx, 20, 3);
    click_with(cx, window, off, modifier());
    assert!(!viewing(cx));
    assert_eq!(mice(cx), 4, "off the picture, press and release are the program's");
}

/// With the modifier held the picture under the pointer is marked, as a
/// link is underlined — and under a link it is the link that is marked and
/// opened.
#[gpui_kit::test]
fn a_link_over_a_picture_wins(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    daemon.0.pictures.borrow_mut().insert(7, (2, 1, ImageFormat::Gray, vec![1, 2]));
    let window = start_with(cx, 1, daemon.clone());
    let mut update = screen(1, 1, 10, Some(vec![placed(7, 11)]));
    if let Update::Screen { delta } = &mut update {
        // On the picture's second row, from its third column on.
        let row: molf_proto::Line = std::sync::Arc::from(vec![molf_proto::Span::plain("    https://example.com")]);
        delta.rows[2] = molf_proto::Row(2, row);
    }
    send(cx, update);
    let hovered = |cx: &mut TestAppContext, at| {
        let mut vcx = VisualTestContext::from_window(window, cx);
        vcx.simulate_mouse_move(at, None, modifier());
        vcx.run_until_parked();
        vcx.update(|_, cx| shell::shell(cx).read(cx).view(SessionId::new(0, 1)).expect("a view").read(cx).hovered())
    };
    let (picture, link, neither) = (cell(cx, 3, 1), cell(cx, 5, 2), cell(cx, 20, 4));
    assert_eq!(hovered(cx, picture), (false, Some(7)));
    assert_eq!(hovered(cx, link), (true, None), "the link, though the picture is under it");
    assert_eq!(hovered(cx, neither), (false, None));

    // Opened, a picture is marked no more: the viewer hears the pointer
    // from then on, and the mark would stay when it closes.
    assert_eq!(hovered(cx, picture), (false, Some(7)));
    click_with(cx, window, picture, modifier());
    assert!(viewing(cx));
    let marked =
        cx.update(|cx| shell::shell(cx).read(cx).view(SessionId::new(0, 1)).expect("a view").read(cx).hovered());
    assert_eq!(marked, (false, None));
    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();

    click_with(cx, window, link, modifier());
    assert!(!viewing(cx));
    let vcx = VisualTestContext::from_window(window, cx);
    assert_eq!(vcx.opened_url().as_deref(), Some("https://example.com"));
}

/// The viewer's keys and gestures are `View`'s operations: `=` and `-`
/// about the middle, `0` whole again, the wheel about the pointer, a
/// double click between whole and closer, a drag while it is larger than
/// the window — and a click beside the picture closes.
#[gpui_kit::test]
fn the_viewer_zooms_drags_and_closes_on_a_click_beside(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    // 40 by 20 of grey: fitted, it touches the window's sides.
    daemon.0.pictures.borrow_mut().insert(7, (40, 20, ImageFormat::Gray, vec![9; 800]));
    let window = start_with(cx, 1, daemon.clone());
    send(cx, screen(1, 1, 10, Some(vec![placed(7, 11)])));
    let on = cell(cx, 3, 1);
    click_with(cx, window, on, modifier());
    assert!(has(cx, window, "Picture"));

    let layer = VisualTestContext::from_window(window, cx).debug_bounds("Picture").expect("the layer");
    assert!(layer.origin.y > px(0.), "under the top bar, which stays the window's");
    let fitted = viewed_at(cx);
    assert!(fitted.0.abs() < 1e-3, "whole: from side to side");
    assert!((fitted.2 / fitted.3 - 2.0).abs() < 1e-3, "in its own shape");
    let keys = |cx: &mut TestAppContext, keys: &str| {
        cx.simulate_keystrokes(window, keys);
        cx.run_until_parked();
        viewed_at(cx)
    };
    let closer = keys(cx, "=");
    assert!((closer.2 / fitted.2 - 1.25).abs() < 1e-3, "a step closer");
    assert!((closer.0 + closer.2 / 2.0 - fitted.2 / 2.0).abs() < 1e-2, "about the middle");
    assert_eq!(keys(cx, "0"), fitted, "whole again");
    // How far out `-` goes from whole is `View`'s rule, not the window's.
    let further = keys(cx, "-");
    assert!(further.2 <= fitted.2 + 1e-2, "no closer, at least");
    assert_eq!(keys(cx, "0"), fitted);

    // The wheel, about the pointer: the left edge stays where it is.
    let mut vcx = VisualTestContext::from_window(window, cx);
    let middle = layer.center();
    let left = gpui_kit::point(layer.origin.x, middle.y);
    vcx.simulate_event(gpui_kit::ScrollWheelEvent {
        position: left,
        // One notch, as the platform tells it.
        delta: gpui_kit::ScrollDelta::Lines(gpui_kit::point(0.0, if cfg!(target_os = "macos") { 1.0 } else { 3.0 })),
        ..Default::default()
    });
    vcx.run_until_parked();
    let wheeled = viewed_at(&mut vcx);
    assert!((wheeled.2 / fitted.2 - 1.2).abs() < 1e-3);
    assert!(wheeled.0.abs() < 1e-2, "the edge under the pointer stayed");

    // Larger than the window: dragged left by a hundred of the window's
    // pixels, and no further than its own edge.
    let scale = vcx.update(|window, _| window.scale_factor());
    vcx.simulate_mouse_down(middle, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_move(middle - gpui_kit::point(px(100.), px(0.)), MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();
    assert!((viewed_at(&mut vcx).0 + 100.0 * scale).abs() < 1e-2);
    // On across the whole window: further than the picture has to go.
    let far_left = gpui_kit::point(layer.origin.x + px(4.), middle.y);
    vcx.simulate_mouse_move(
        far_left + gpui_kit::point(layer.size.width - px(8.), px(0.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    vcx.simulate_mouse_move(far_left, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(far_left, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();
    let dragged = viewed_at(&mut vcx);
    assert!((dragged.0 + dragged.2 - fitted.2).abs() < 1e-2, "its right edge at the window's");
    assert!(viewing(&mut vcx), "a release on the picture closes nothing");

    // A double click: back to whole, and from whole closer — how close
    // is `View`'s rule.
    let double = |vcx: &mut VisualTestContext| {
        for click_count in [1, 2] {
            vcx.simulate_event(gpui_kit::MouseDownEvent {
                position: middle,
                modifiers: Modifiers::default(),
                button: MouseButton::Left,
                click_count,
                first_mouse: false,
            });
            vcx.simulate_mouse_up(middle, MouseButton::Left, Modifiers::default());
        }
        vcx.run_until_parked();
    };
    double(&mut vcx);
    assert_eq!(viewed_at(&mut vcx), fitted);
    double(&mut vcx);
    let close = viewed_at(&mut vcx);
    assert!((close.2 - fitted.2).abs() > 1.0, "whole no more");

    double(&mut vcx);
    assert_eq!(viewed_at(&mut vcx), fitted);

    // Beside the picture is the ground: a click there closes.
    let beside = gpui_kit::point(middle.x, layer.origin.y + px(4.));
    vcx.simulate_mouse_down(beside, MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(beside, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();
    assert!(!viewing(&mut vcx));
    assert!(terminal_focused(window, 1, &mut vcx));
}

/// An open viewer keeps its picture: the program deleted it and nothing
/// is kept beyond the screen, and it is still painted — its texture goes
/// when the viewer closes, and not before.
#[gpui_kit::test]
fn an_open_viewer_keeps_its_picture_until_it_closes(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    daemon.0.pictures.borrow_mut().insert(7, (2, 1, ImageFormat::Gray, vec![1, 2]));
    launch_with_settings(cx, daemon.clone(), Some(r#"{ "terminal": { "images_cache_mb": 0 } }"#));
    let window = cx.windows()[0];
    send(cx, screen(1, 1, 10, Some(vec![placed(7, 11)])));
    let picture = held(cx, 7).expect("held");
    let on = cell(cx, 3, 1);
    click_with(cx, window, on, modifier());
    assert!(viewing(cx));

    send(cx, screen(1, 2, 10, Some(Vec::new())));
    assert!(held(cx, 7).is_none(), "the screen names it no more, and the store let it go");
    assert!(viewing(cx), "the viewer shows what it holds");
    assert!(in_atlas(cx, window, &picture), "and paints it");

    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();
    assert!(!viewing(cx));
    assert!(!in_atlas(cx, window, &picture), "closed: its texture is out of the atlas");
}

/// `terminal.show_images: false`: there is no picture to open, and the
/// click with the modifier is the program's like any other.
#[gpui_kit::test]
fn pictures_not_shown_here_do_not_open(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    daemon.0.pictures.borrow_mut().insert(7, (2, 1, ImageFormat::Gray, vec![1, 2]));
    launch_with_settings(cx, daemon.clone(), Some(r#"{ "terminal": { "show_images": false } }"#));
    let window = cx.windows()[0];
    send(cx, with_mouse(screen(1, 1, 10, Some(vec![placed(7, 11)]))));
    let on = cell(cx, 3, 1);
    click_with(cx, window, on, modifier());
    assert!(!viewing(cx));
    assert_eq!(mice(cx), 2);
}

/// A picture the frame draws nothing for hides nothing: one the daemon has
/// no more, placed over one that is here, leaves that one to be opened.
#[gpui_kit::test]
fn a_picture_that_is_not_drawn_does_not_hide_the_one_under_it(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    daemon.0.pictures.borrow_mut().insert(7, (2, 1, ImageFormat::Gray, vec![1, 2]));
    let window = start_with(cx, 1, daemon.clone());
    // 8 is drawn after 7 on the same cells, and the daemon has none such.
    send(cx, screen(1, 1, 10, Some(vec![placed(7, 11), placed(8, 11)])));
    assert_eq!(drawn(cx, window, 1), [(7, "picture 2x1".to_string())]);
    let on = cell(cx, 3, 1);
    click_with(cx, window, on, modifier());
    assert!(viewing(cx));
}

/// A double click with the modifier: its second press lands on the viewer
/// the first one opened, and is neither a double click on the picture nor
/// a click beside it — the picture stays open and whole.
#[gpui_kit::test]
fn the_second_press_of_the_click_that_opened_a_picture_is_not_the_viewers(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    daemon.0.pictures.borrow_mut().insert(7, (40, 20, ImageFormat::Gray, vec![9; 800]));
    let window = start_with(cx, 1, daemon.clone());
    send(cx, screen(1, 1, 10, Some(vec![placed(7, 11)])));
    let on = cell(cx, 3, 1);
    click_with(cx, window, on, modifier());
    let fitted = viewed_at(cx);
    let second = |cx: &mut TestAppContext, at| {
        let mut vcx = VisualTestContext::from_window(window, cx);
        vcx.simulate_event(gpui_kit::MouseDownEvent {
            position: at,
            modifiers: modifier(),
            button: MouseButton::Left,
            click_count: 2,
            first_mouse: false,
        });
        vcx.simulate_mouse_up(at, MouseButton::Left, modifier());
        vcx.run_until_parked();
    };
    let layer = VisualTestContext::from_window(window, cx).debug_bounds("Picture").expect("the layer");
    second(cx, layer.center());
    assert!(viewing(cx));
    assert_eq!(viewed_at(cx), fitted, "on the picture: no zoom");
    // The same from a fresh viewer, where the click fell beside it.
    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();
    click_with(cx, window, on, modifier());
    second(cx, gpui_kit::point(layer.center().x, layer.origin.y + px(4.)));
    assert!(viewing(cx), "beside the picture: not closed");
    assert_eq!(mice(cx), 0);
}

/// The viewer is of the pane it was opened from: another tab in front
/// there closes it, and the keyboard goes where the layout says — to the
/// new terminal, not back to the one that is hidden.
#[gpui_kit::test]
fn a_viewer_closes_when_its_pane_shows_something_else(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    daemon.0.pictures.borrow_mut().insert(7, (2, 1, ImageFormat::Gray, vec![1, 2]));
    let window = start_with(cx, 1, daemon.clone());
    send(cx, screen(1, 1, 10, Some(vec![placed(7, 11)])));
    let on = cell(cx, 3, 1);
    click_with(cx, window, on, modifier());
    assert!(viewing(cx));

    // As the tray or another `molf` would: a new terminal in this window.
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let id = shell.model().windows()[0].id;
            shell.spawn_at(crate::gui::table::LOCAL, PathBuf::from("/"), Place::Window(id), cx);
        })
    });
    cx.run_until_parked();
    assert!(!viewing(cx));
    assert!(!has(cx, window, "Picture"));
    assert!(terminal_focused(window, 2, cx), "the keyboard is in the terminal in front");
}

/// `ssh` asks while a picture is open: the viewer goes, the sheet is seen
/// and has the keyboard — what is typed is the answer, not a line in the
/// shell.
#[gpui_kit::test]
fn a_question_closes_the_viewer_and_keeps_the_keyboard(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    daemon.0.pictures.borrow_mut().insert(7, (2, 1, ImageFormat::Gray, vec![1, 2]));
    launch_with_settings(cx, daemon.clone(), Some(r#"{ "hosts": ["slow-devbox"] }"#));
    let window = cx.windows()[0];
    send(cx, screen(1, 1, 10, Some(vec![placed(7, 11)])));
    let on = cell(cx, 3, 1);
    click_with(cx, window, on, modifier());
    assert!(viewing(cx));

    let _askpass = super::hosts::ask(cx, 1, "slow-devbox");
    assert!(has(cx, window, "ask-sheet"));
    assert!(!has(cx, window, "Picture"), "nothing is asked under a picture");
    assert!(!viewing(cx));
    assert!(!terminal_focused(window, 1, cx), "the keyboard is the question's");
}

/// The window's zoom keys are the picture's while it is open: the
/// terminals under it keep their size.
#[gpui_kit::test]
fn the_windows_zoom_keys_zoom_the_picture_while_it_is_open(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    daemon.0.pictures.borrow_mut().insert(7, (40, 20, ImageFormat::Gray, vec![9; 800]));
    let window = start_with(cx, 1, daemon.clone());
    send(cx, screen(1, 1, 10, Some(vec![placed(7, 11)])));
    let on = cell(cx, 3, 1);
    click_with(cx, window, on, modifier());
    let fitted = viewed_at(cx);
    let zoom = |cx: &mut TestAppContext| cx.update(|cx| shell::shell(cx).read(cx).settings().appearance.zoom.get());
    let before = zoom(cx);
    let (closer, whole) = if cfg!(target_os = "macos") { ("cmd-=", "cmd-0") } else { ("ctrl-=", "ctrl-0") };
    cx.simulate_keystrokes(window, closer);
    cx.run_until_parked();
    assert!((viewed_at(cx).2 / fitted.2 - 1.25).abs() < 1e-3, "the picture, a step closer");
    cx.simulate_keystrokes(window, whole);
    cx.run_until_parked();
    assert_eq!(viewed_at(cx), fitted);
    assert!((zoom(cx) - before).abs() < f32::EPSILON, "and the window as it was");
}
