//! What a click with the modifier follows in a terminal (T8, D449): an
//! address, to the browser — over a program that has the mouse as well —
//! and a Markdown file, into the window's preview, read on the session's
//! host. And where a link in shown Markdown goes.

use std::sync::Arc;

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
