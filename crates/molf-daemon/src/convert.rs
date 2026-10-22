//! Wire types to the session crate's own and back, all of them here. The
//! session crate does not know the protocol, and the protocol does not know
//! the engine (T12); this file is the only place that knows both.

use std::sync::Arc;

use molf_proto::{
    Cell, Cells, Cursor, CursorShape, KeyAction, MouseButton, MouseInput, MouseKind, Screen, Scrollbar, Span,
};

pub fn mirror_frame(item: molf_session::Mirrored) -> molf_proto::MirrorFrame {
    match item {
        molf_session::Mirrored::Snapshot(data) => molf_proto::MirrorFrame::Snapshot { data },
        molf_session::Mirrored::Output(data) => molf_proto::MirrorFrame::Output { data },
        molf_session::Mirrored::Resize { cols, rows } => molf_proto::MirrorFrame::Resize { cols, rows },
    }
}

pub fn reports_only(bytes: &[u8]) -> bool {
    let Some(rest) = bytes.strip_prefix(b"\x1b[") else { return false };
    match rest {
        b"I" | b"O" => true,
        [b'M', _, _, _] => true,
        [b'<', body @ .., b'M' | b'm'] | [body @ .., b'M'] => {
            !body.is_empty() && body.iter().all(|b| b.is_ascii_digit() || *b == b';')
        }
        _ => false,
    }
}

pub fn to_rgb(value: u32) -> molf_session::Rgb {
    molf_session::Rgb { r: (value >> 16) as u8, g: (value >> 8) as u8, b: value as u8 }
}

fn rgb(colour: molf_session::Rgb) -> u32 {
    ((colour.r as u32) << 16) | ((colour.g as u32) << 8) | colour.b as u32
}

pub fn scrollbar(bar: molf_session::Scrollbar) -> Scrollbar {
    Scrollbar { total: bar.total, offset: bar.offset, len: bar.len }
}

pub fn key_action(action: KeyAction) -> molf_session::KeyAction {
    match action {
        KeyAction::Press => molf_session::KeyAction::Press,
        KeyAction::Repeat => molf_session::KeyAction::Repeat,
        KeyAction::Release => molf_session::KeyAction::Release,
    }
}

pub fn scroll(to: molf_proto::ScrollTo) -> molf_session::Scroll {
    match to {
        molf_proto::ScrollTo::Top => molf_session::Scroll::Top,
        molf_proto::ScrollTo::Bottom => molf_session::Scroll::Bottom,
        molf_proto::ScrollTo::By { rows } => molf_session::Scroll::By(rows),
        molf_proto::ScrollTo::Row { row } => molf_session::Scroll::Row(row),
    }
}

pub fn direction(direction: molf_proto::SearchDirection) -> molf_session::Direction {
    match direction {
        molf_proto::SearchDirection::Backward => molf_session::Direction::Backward,
        molf_proto::SearchDirection::Forward => molf_session::Direction::Forward,
    }
}

pub fn mouse(input: MouseInput) -> molf_session::Mouse {
    molf_session::Mouse {
        kind: match input.kind {
            MouseKind::Press => molf_session::MouseKind::Press,
            MouseKind::Release => molf_session::MouseKind::Release,
            MouseKind::Motion => molf_session::MouseKind::Motion,
        },
        button: match input.button {
            MouseButton::None => molf_session::MouseButton::None,
            MouseButton::Left => molf_session::MouseButton::Left,
            MouseButton::Middle => molf_session::MouseButton::Middle,
            MouseButton::Right => molf_session::MouseButton::Right,
            MouseButton::WheelUp => molf_session::MouseButton::WheelUp,
            MouseButton::WheelDown => molf_session::MouseButton::WheelDown,
            MouseButton::WheelLeft => molf_session::MouseButton::WheelLeft,
            MouseButton::WheelRight => molf_session::MouseButton::WheelRight,
        },
        mods: input.mods,
        x: input.x,
        y: input.y,
        cell_width: input.cell_width,
        cell_height: input.cell_height,
    }
}

/// Takes the frame by value: its text moves into the wire spans instead of
/// being copied, which on a busy screen is most of what a frame weighs.
pub fn to_screen(snapshot: molf_session::Snapshot) -> Screen {
    let molf_session::Snapshot { frame, scrollbar: bar, revision: history_revision, above, below } = snapshot;
    let line = |row: Vec<molf_session::Span>| row.into_iter().map(span).collect::<Arc<[Span]>>();
    let cursor = match frame.cursor {
        None => Cursor::Hidden,
        Some((col, row)) => Cursor::Shown {
            at: Cell { col, row },
            // The engine cannot tell its own default from a block the program
            // asked for, so a block is sent as "no preference" and the
            // window's setting applies to it (T13).
            shape: match frame.cursor_shape {
                molf_session::CursorShape::Block => None,
                molf_session::CursorShape::Bar => Some(CursorShape::Bar),
                molf_session::CursorShape::Underline => Some(CursorShape::Underline),
            },
            blink: frame.cursor_blink,
        },
    };
    Screen {
        rows: frame.rows.into_iter().map(line).collect(),
        cols: frame.cols,
        cursor,
        fg: rgb(frame.fg),
        bg: rgb(frame.bg),
        accents: Default::default(),
        scrollback: scrollbar(bar),
        history_revision,
        mouse: frame.mouse,
        above: above.into_iter().map(line).collect(),
        below: below.into_iter().map(line).collect(),
    }
}

// Attribute bits pass through as they are, so the two crates must number
// them alike; a drift is a build error, not a screen in the wrong style.
const _: () = {
    use molf_proto::attrs as wire;
    use molf_session::attrs as engine;
    assert!(engine::BOLD == wire::BOLD && engine::ITALIC == wire::ITALIC && engine::UNDERLINE == wire::UNDERLINE);
    assert!(engine::STRIKETHROUGH == wire::STRIKETHROUGH && engine::FAINT == wire::FAINT);
};

fn span(span: molf_session::Span) -> Span {
    Span {
        text: span.text,
        fg: span.fg.map(rgb),
        bg: span.bg.map(rgb),
        attrs: span.attrs,
        link: span.link,
        cells: match span.cells {
            molf_session::Cells::Narrow => Cells::Narrow,
            molf_session::Cells::Wide => Cells::Wide,
            molf_session::Cells::Cluster { wide } => Cells::Cluster { wide },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::reports_only;

    #[test]
    fn mouse_and_focus_reports_are_not_typing() {
        for report in [&b"\x1b[<0;12;5M"[..], b"\x1b[<35;1;1m", b"\x1b[M #!", b"\x1b[32;10;4M", b"\x1b[I", b"\x1b[O"] {
            assert!(reports_only(report), "{report:?}");
        }
        for typed in [&b"a"[..], b"\r", b"\x1b[A", b"\x1b[1;5C", b"\x1b[13;2u", b"\x1b[200~x\x1b[201~", b"\x1b[M"] {
            assert!(!reports_only(typed), "{typed:?}");
        }
    }
}
