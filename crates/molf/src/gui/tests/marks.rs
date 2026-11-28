//! Marks on rows of history (D330): the caption goes where the daemon
//! says the row is, and moves with it as the picture scrolls.

use molf_proto::{Mark, MarkKind, ScreenDelta, Scrollbar};

use super::*;

fn screen(generation: u64, offset: u64, marks: Option<Vec<Mark>>) -> Update {
    let blank: molf_proto::Line = std::sync::Arc::from(Vec::new());
    Update::Screen {
        delta: ScreenDelta {
            session: molf_proto::SessionId(1),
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
            marks,
            images: None,
        },
    }
}

fn captions(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<(u64, String)> {
    VisualTestContext::from_window(window, cx).update(|window, cx| {
        let view = shell::shell(cx).read(cx).view(SessionId::new(0, 1)).unwrap().clone();
        view.update(cx, |view, cx| view.captions(window, cx))
    })
}

#[gpui_kit::test]
fn the_caption_is_on_its_row_after_scrolling(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let send = |cx: &mut TestAppContext, update| {
        cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.on_update(crate::gui::table::LOCAL, update, cx)));
        cx.run_until_parked();
    };
    let restored = Mark(47, MarkKind::Restored { written: None });
    send(cx, screen(1, 45, Some(vec![restored])));
    assert_eq!(captions(cx, window), [(2, "Earlier output could not be restored.".to_string())]);
    // Two rows back: the row and its caption two rows lower.
    send(cx, screen(2, 43, None));
    assert_eq!(captions(cx, window), [(4, "Earlier output could not be restored.".to_string())]);
    send(cx, screen(3, 43, Some(Vec::new())));
    assert!(captions(cx, window).is_empty(), "gone with the set");
}
