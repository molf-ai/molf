//! What a click with the modifier follows in a terminal (T8, D449): an
//! address, to the browser — over a program that has the mouse as well —
//! and a Markdown file, into the window's preview, read on the session's
//! host. And where a link in shown Markdown goes.

use std::sync::Arc;

use gpui_kit::{Bounds, Pixels};
use molf_proto::{Line, Span};

use super::*;
use crate::gui::preview::PreviewPanel;

fn line(text: &str) -> Line {
    Arc::from(vec![Span::plain(text)])
}

/// Session 1's screen as its daemon sends it: `rows` from the top of an
/// 80×24 screen, the mouse the program's when `mouse`.
fn screen(cx: &mut TestAppContext, generation: u64, rows: Vec<Line>, mouse: bool) {
    let delta = molf_proto::ScreenDelta {
        session: molf_proto::SessionId(1),
        incarnation: 0,
        generation,
        cols: Some(80),
        rows_total: Some(24),
        full: true,
        scroll: 0,
        rows: rows.into_iter().enumerate().map(|(index, line)| molf_proto::Row(index as u16, line)).collect(),
        around: Vec::new(),
        cursor: None,
        colours: None,
        scrollback: None,
        history_revision: None,
        mouse: Some(mouse),
        bracketed_paste: None,
    };
    let update = Update::Screen { delta };
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.on_update(crate::gui::table::LOCAL, update, cx)));
    cx.run_until_parked();
}

fn terminal(cx: &mut TestAppContext) -> gpui_kit::Entity<crate::gui::terminal::TerminalView> {
    cx.update(|cx| shell::shell(cx).read(cx).view(SessionId::new(0, 1)).cloned().expect("a view"))
}

/// Where a cell of session 1's screen is drawn.
fn cell(cx: &mut TestAppContext, window: AnyWindowHandle, col: u16, row: u16) -> Point<gpui_kit::Pixels> {
    VisualTestContext::from_window(window, cx).run_until_parked();
    let view = terminal(cx);
    cx.update(|cx| view.read(cx).cell_center(col, row))
}

fn click(cx: &mut TestAppContext, window: AnyWindowHandle, at: Point<gpui_kit::Pixels>, modifiers: Modifiers) {
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.simulate_click(at, modifiers);
    vcx.run_until_parked();
}

fn mouse_reports(cx: &mut TestAppContext) -> usize {
    let view = terminal(cx);
    cx.update(|cx| view.read(cx).mouse_reports())
}

fn hovered(cx: &mut TestAppContext) -> Option<molf_client::links::Target> {
    let view = terminal(cx);
    cx.update(|cx| view.read(cx).hovered().map(|found| found.target.clone()))
}

fn read_files(daemon: &Daemon) -> Vec<String> {
    let calls = daemon.0.calls.borrow();
    calls
        .iter()
        .filter_map(|call| if let Call::ReadFile { path, .. } = call { Some(path.clone()) } else { None })
        .collect()
}

/// The preview of the one window, while open.
fn preview(cx: &mut TestAppContext) -> Option<gpui_kit::Entity<PreviewPanel>> {
    cx.update(|cx| {
        let shell = shell::shell(cx).read(cx);
        let (_, view) = shell.layout.windows.values().next().expect("a window");
        view.read(cx).preview().cloned()
    })
}

/// D449: a URL in the text and an OSC 8 link open in the system's browser
/// with the modifier, and a click without it is a selection, as before.
/// Claude Code asks for the mouse: the click with the modifier is still the
/// terminal's, and never reaches the program; one without it does.
#[gpui_kit::test]
fn a_click_with_the_modifier_opens_a_link_even_over_a_program_with_the_mouse(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let osc8 = Span {
        text: "the artifact".into(),
        link: Some("https://claude.ai/code/artifact/abc".into()),
        ..Span::default()
    };
    let rows = vec![line("see https://example.com/docs for more"), Arc::from(vec![Span::plain("open "), osc8])];
    screen(cx, 1, rows.clone(), false);

    let url = cell(cx, window, 10, 0);
    click(cx, window, url, Modifiers::default());
    assert_eq!(cx.opened_url(), None, "a plain click selects");
    click(cx, window, url, Modifiers::secondary_key());
    assert_eq!(cx.opened_url().as_deref(), Some("https://example.com/docs"));
    let linked = cell(cx, window, 8, 1);
    click(cx, window, linked, Modifiers::secondary_key());
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://claude.ai/code/artifact/abc"),
        "where it goes, not what it says"
    );

    // The program has the mouse now.
    screen(cx, 2, rows, true);
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.simulate_mouse_move(url, None, Modifiers::secondary_key());
    vcx.run_until_parked();
    let before = mouse_reports(cx);
    assert_eq!(
        hovered(cx),
        Some(molf_client::links::Target::Url("https://example.com/docs".into())),
        "underlined under the modifier over the program too"
    );
    click(cx, window, url, Modifiers::secondary_key());
    assert_eq!(cx.opened_url().as_deref(), Some("https://example.com/docs"));
    assert_eq!(mouse_reports(cx), before, "neither the press nor the release went to the program");
    click(cx, window, linked, Modifiers::default());
    assert_eq!(cx.opened_url().as_deref(), Some("https://example.com/docs"), "a plain click is the program's");
    assert_eq!(mouse_reports(cx), before + 2, "its press and its release");
}

/// D449: an address the screen wrapped at its right edge is followed whole
/// from either of its rows.
#[gpui_kit::test]
fn a_wrapped_url_opens_whole_from_its_second_row(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let url = format!("https://example.com/{}", "a1b2c3d4".repeat(10));
    let printed = format!("see {url} done");
    let (first, rest) = printed.split_at(80);
    screen(cx, 1, vec![line(first), line(rest)], false);
    let second = cell(cx, window, 3, 1);
    click(cx, window, second, Modifiers::secondary_key());
    assert_eq!(cx.opened_url(), Some(url));
}

/// D449: a Markdown file a terminal names opens in the window's preview,
/// read on the session's host by the path the terminal shows; a file that
/// is not there is said, other paths are no links, and a plain click asks
/// for nothing.
#[gpui_kit::test]
fn a_click_with_the_modifier_on_a_markdown_path_previews_it(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 1, daemon.clone());
    let cwd = cx.update(|cx| shell::shell(cx).read(cx).session(SessionId::new(0, 1)).expect("session 1").cwd.clone());
    let readme = cwd.as_path().join("docs/readme.md");
    let text = "# Read me\n\nSee [usage](usage.md) and [the site](https://example.com).\n";
    daemon.0.files.borrow_mut().insert(readme.clone(), text.into());
    let rows = vec![line("  ⎿  Wrote 3 lines to docs/readme.md"), line("  and src/main.rs, and docs/missing.md:12.")];
    screen(cx, 1, rows, true);

    let path = cell(cx, window, 26, 0);
    click(cx, window, path, Modifiers::default());
    assert!(read_files(&daemon).is_empty(), "a plain click asks for nothing");
    assert!(!has(cx, window, "preview-panel"));
    click(cx, window, path, Modifiers::secondary_key());
    assert_eq!(read_files(&daemon), ["docs/readme.md"]);
    assert!(has(cx, window, "preview-panel"), "the preview opens");
    assert!(has(cx, window, "preview-title"));
    let panel = preview(cx).expect("a preview");
    let shown = cx.update(|cx| panel.read(cx).shown().clone());
    assert_eq!(shown.path.as_path(), readme, "where the host found it");
    assert!(shown.text.starts_with("# Read me"), "with its heading: {:?}", shown.text);

    let code = cell(cx, window, 8, 1);
    click(cx, window, code, Modifiers::secondary_key());
    assert_eq!(read_files(&daemon).len(), 1, "a path of another kind is no link");
    let missing = cell(cx, window, 30, 1);
    click(cx, window, missing, Modifiers::secondary_key());
    assert_eq!(read_files(&daemon)[1], "docs/missing.md", "without its line");
    let informed = cx.update(|cx| shell::shell(cx).read(cx).informed.clone());
    let gone = cwd.as_path().join("docs/missing.md").display().to_string();
    assert!(informed.contains(&crate::t!("preview-not-found", path = gone.as_str())), "{informed:?}");
    assert!(has(cx, window, "preview-panel"), "what is shown stays");

    // A link in it: the next file beside it, read there; an address to the
    // browser; any other scheme nowhere.
    let key = SessionId::new(0, 1);
    let dir = readme.parent().expect("a folder").to_path_buf();
    cx.update(|cx| crate::gui::preview::follow_link(key, Some(&dir), "usage.md#setup", cx));
    cx.run_until_parked();
    assert_eq!(read_files(&daemon)[2], dir.join("usage.md").display().to_string());
    cx.update(|cx| crate::gui::preview::follow_link(key, Some(&dir), "javascript:alert(1)", cx));
    assert_eq!(cx.opened_url(), None);
    cx.update(|cx| crate::gui::preview::follow_link(key, Some(&dir), "https://example.com", cx));
    assert_eq!(cx.opened_url().as_deref(), Some("https://example.com"));

    press(cx, window, "preview-close");
    assert!(!has(cx, window, "preview-panel"), "Close closes it");
}

/// Where the preview's file is, while it is open.
fn shown_path(cx: &mut TestAppContext) -> Option<PathBuf> {
    let panel = preview(cx)?;
    Some(cx.update(|cx| panel.read(cx).shown().path.as_path().to_path_buf()))
}

/// The daemon answers a read it held: the first one asked, or the last.
fn answer(cx: &mut TestAppContext, daemon: &Daemon, last: bool) {
    let reply = {
        let mut replies = daemon.0.read_replies.borrow_mut();
        if last { replies.pop_back() } else { replies.pop_front() }
    };
    reply.expect("a read on its way")();
    cx.run_until_parked();
}

/// Session 1's folder, with `docs/readme.md` and `docs/usage.md` in it.
fn two_files(cx: &mut TestAppContext, daemon: &Daemon) -> (PathBuf, PathBuf) {
    let cwd = cx.update(|cx| shell::shell(cx).read(cx).session(SessionId::new(0, 1)).expect("session 1").cwd.clone());
    let (readme, usage) = (cwd.as_path().join("docs/readme.md"), cwd.as_path().join("docs/usage.md"));
    daemon.0.files.borrow_mut().insert(readme.clone(), "# Read me\n".into());
    daemon.0.files.borrow_mut().insert(usage.clone(), "# Usage\n".into());
    (readme, usage)
}

/// D449 after review: the daemon answers each read on a thread of its own,
/// and an answer may come after the person moved on. A file read again —
/// on the window's return, or by Reload — refreshes only the file still
/// shown and never opens a panel closed meanwhile; a file asked for before
/// another never replaces it, whichever answer comes first.
#[gpui_kit::test]
fn a_late_read_neither_reopens_the_preview_nor_shows_an_older_file(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 1, daemon.clone());
    let (readme, usage) = two_files(cx, &daemon);
    screen(cx, 1, vec![line("see docs/readme.md and docs/usage.md")], false);
    let (readme_at, usage_at) = (cell(cx, window, 8, 0), cell(cx, window, 28, 0));
    click(cx, window, readme_at, Modifiers::secondary_key());
    assert_eq!(shown_path(cx), Some(readme.clone()));

    // Back from the browser, the file is read again; Close goes first.
    daemon.0.hold_reads.set(true);
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.deactivate_window();
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    assert_eq!(read_files(&daemon).len(), 2, "read again on the return");
    press(cx, window, "preview-close");
    assert_eq!(shown_path(cx), None);
    answer(cx, &daemon, false);
    assert_eq!(shown_path(cx), None, "the answer opens nothing");
    assert!(!has(cx, window, "preview-panel"));

    // Reload still refreshes the file shown.
    daemon.0.hold_reads.set(false);
    click(cx, window, readme_at, Modifiers::secondary_key());
    daemon.0.files.borrow_mut().insert(readme.clone(), "# Read me again\n".into());
    press(cx, window, "preview-reload");
    let panel = preview(cx).expect("a preview");
    let text = cx.update(|cx| panel.read(cx).shown().text.clone());
    assert_eq!(&*text, "# Read me again\n");

    // Reload on its way, then another file asked for: that one's answer
    // first, the reload's after it.
    daemon.0.hold_reads.set(true);
    press(cx, window, "preview-reload");
    click(cx, window, usage_at, Modifiers::secondary_key());
    answer(cx, &daemon, true);
    assert_eq!(shown_path(cx), Some(usage.clone()));
    answer(cx, &daemon, false);
    assert_eq!(shown_path(cx), Some(usage.clone()), "the file read again is shown no longer");

    // Two files asked for, answered the other way round.
    click(cx, window, usage_at, Modifiers::secondary_key());
    click(cx, window, readme_at, Modifiers::secondary_key());
    answer(cx, &daemon, true);
    assert_eq!(shown_path(cx), Some(readme.clone()));
    answer(cx, &daemon, false);
    assert_eq!(shown_path(cx), Some(readme), "an answer to an earlier ask is late");
}

/// The island, the preview and the Changes panel, as drawn.
fn bounds(vcx: &mut VisualTestContext) -> (Bounds<Pixels>, Bounds<Pixels>, Bounds<Pixels>) {
    vcx.run_until_parked();
    let mut get = |selector: &'static str| vcx.debug_bounds(selector).unwrap_or_else(|| panic!("{selector} is drawn"));
    (get("island"), get("preview-panel"), get("changes-panel"))
}

/// D449 after review: the preview and Changes side by side take together
/// no more than their share of the island, each in proportion, so the
/// terminal keeps the rest in a narrow window — each alone took up to 60%,
/// both 120%, and the terminal, squeezed to nothing, made Claude Code
/// reflow into a few columns. A drag of the preview's edge stops at what
/// Changes leaves of the share, and short of it the edge is where the
/// pointer let go.
#[gpui_kit::test]
fn the_preview_and_changes_together_leave_the_terminal_its_share(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 1, daemon.clone());
    two_files(cx, &daemon);
    cx.simulate_window_resize(window, gpui_kit::size(px(900.), px(700.)));
    cx.run_until_parked();
    screen(cx, 1, vec![line("see docs/readme.md")], false);
    let readme_at = cell(cx, window, 8, 0);
    click(cx, window, readme_at, Modifiers::secondary_key());
    cx.simulate_keystrokes(window, "ctrl-shift-g");
    cx.run_until_parked();

    let mut vcx = VisualTestContext::from_window(window, cx);
    let (island, preview, changes) = bounds(&mut vcx);
    let width = f32::from(island.size.width);
    let (p, c) = (f32::from(preview.size.width), f32::from(changes.size.width));
    assert!(p + c <= width * 0.6 + 1., "{p} + {c} in an island {width} wide");
    assert!((p / c - 520. / 440.).abs() < 0.02, "each in proportion: {p} and {c}");
    assert!(preview.right() <= changes.left() + px(0.5) && changes.right() <= island.right(), "side by side, inside");
    let terminal = f32::from(preview.left() - island.left());
    assert!(terminal >= width * 0.4 - 2., "the terminal keeps {terminal} of {width}");

    // A wider window, and the preview's edge dragged far to the left.
    cx.simulate_window_resize(window, gpui_kit::size(px(1600.), px(700.)));
    let mut vcx = VisualTestContext::from_window(window, cx);
    let (island, preview, _) = bounds(&mut vcx);
    let width = f32::from(island.size.width);
    let grab = point(preview.left() + px(2.), preview.center().y);
    drag(&mut vcx, grab, point(island.left() + px(20.), grab.y));
    let (_, preview, changes) = bounds(&mut vcx);
    let terminal = f32::from(preview.left() - island.left());
    assert!(terminal >= width * 0.4 - 2., "the drag stops at the share: {terminal} of {width}");
    let total = f32::from(changes.right() - preview.left());
    assert!(total <= width * 0.6 + 1., "{total} of {width}");

    // Let go short of it: the edge stays under the pointer.
    let to = changes.left() - px(340.);
    let grab = point(preview.left() + px(2.), preview.center().y);
    drag(&mut vcx, grab, point(to, grab.y));
    let (_, preview, _) = bounds(&mut vcx);
    assert!(f32::from(preview.left() - to).abs() <= 2., "{:?} let go at {to:?}", preview.left());
}
