//! Whose the mouse is, and where on its screen a program hears of it.

use molf_proto::{MouseInput, MouseKind};

use super::{
    pictures::{cell, screen, send, with_mouse},
    *,
};

/// What session 1's program was sent since the last look.
fn heard(cx: &mut TestAppContext) -> Vec<(MouseKind, f32, f32)> {
    let sent: Vec<MouseInput> =
        cx.update(|cx| shell::shell(cx).read(cx).view(SessionId::new(0, 1)).expect("a view").read(cx).mice.take());
    // To a tenth of a cell: where in it is told by fractions.
    let tenth = |at: f32| (at * 10.0).round() / 10.0;
    sent.into_iter().map(|mouse| (mouse.kind, tenth(mouse.col), tenth(mouse.row))).collect()
}

fn selected(cx: &mut TestAppContext) -> bool {
    cx.update(|cx| shell::shell(cx).read(cx).view(SessionId::new(0, 1)).expect("a view").read(cx).has_selection())
}

/// A drag the program has goes on past the terminal's edge and ends there;
/// what is pressed elsewhere is never the program's, let go over it or not.
#[gpui_kit::test]
fn a_press_is_the_programs_to_its_end_and_no_other_is(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    send(cx, with_mouse(screen(1, 1, 10, None)));
    let on = cell(cx, 3, 1);
    let outside = cell(cx, 0, 1) - point(px(30.), px(0.));

    act(cx, window, |window, cx| window.pointer_down(on, MouseButton::Left, cx));
    act(cx, window, |window, cx| window.pointer_move(outside, Some(MouseButton::Left), cx));
    act(cx, window, |window, cx| window.pointer_up(outside, MouseButton::Left, cx));
    let heard_of = heard(cx);
    assert_eq!(
        heard_of.iter().map(|(kind, ..)| *kind).collect::<Vec<_>>(),
        [MouseKind::Press, MouseKind::Motion, MouseKind::Release]
    );
    assert_eq!(heard_of[0], (MouseKind::Press, 3.5, 1.5));
    assert!(heard_of[2].1 < 0.0, "left of the screen: {heard_of:?}");

    act(cx, window, |window, cx| window.pointer_down(outside, MouseButton::Left, cx));
    act(cx, window, |window, cx| window.pointer_move(on, Some(MouseButton::Left), cx));
    act(cx, window, |window, cx| window.pointer_up(on, MouseButton::Left, cx));
    assert_eq!(heard(cx), []);
}

/// Shift takes the press for a selection, and let go before the button it
/// takes nothing back: the program never hears of the release.
#[gpui_kit::test]
fn a_selection_begun_with_shift_ends_as_one(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    send(cx, with_mouse(screen(1, 1, 10, None)));
    let (from, to) = (cell(cx, 3, 1), cell(cx, 9, 2));
    act(cx, window, |window, cx| window.change_modifiers(Modifiers::shift(), cx));
    act(cx, window, |window, cx| window.pointer_down(from, MouseButton::Left, cx));
    act(cx, window, |window, cx| window.change_modifiers(Modifiers::default(), cx));
    act(cx, window, |window, cx| window.pointer_move(to, Some(MouseButton::Left), cx));
    act(cx, window, |window, cx| window.pointer_up(to, MouseButton::Left, cx));
    assert_eq!(heard(cx), []);
    assert!(selected(cx));
}

/// Scrolled back two rows, the first row of the program's screen is the third
/// one drawn: a click there is on its row, and one above it, in the history,
/// is a selection.
#[gpui_kit::test]
fn scrolled_back_a_click_is_on_the_row_it_is_seen_on(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let mut update = with_mouse(screen(1, 1, 10, None));
    if let molf_proto::Update::Screen { delta } = &mut update {
        delta.scrollback = Some(molf_proto::Scrollbar { total: 17, offset: 10, len: 5 });
    }
    send(cx, update);
    let (on_screen, in_history) = (cell(cx, 3, 3), cell(cx, 3, 1));
    click_at(cx, window, on_screen, Modifiers::default());
    assert_eq!(heard(cx), [(MouseKind::Press, 3.5, 1.5), (MouseKind::Release, 3.5, 1.5)]);
    click_at(cx, window, in_history, Modifiers::default());
    assert_eq!(heard(cx), []);
}
