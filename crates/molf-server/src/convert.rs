//! Wire types to the session crate's own and back, all of them here. The
//! session crate does not know the protocol, and the protocol does not know
//! the engine; this file is the only place that knows both.

use std::sync::Arc;

use molf_proto::{
    Cell, CellPixels, Cells, Colour, Cursor, CursorShape, KeyAction, Mark, MarkKind, MouseButton, MouseInput,
    MouseKind, Placement, Screen, Scrollbar, Span,
};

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
    let molf_session::Snapshot {
        frame,
        scrollbar: bar,
        revision: history_revision,
        above,
        below,
        marks,
        images,
        cell,
        pictures: _,
    } = snapshot;
    let cell = CellPixels(cell.width, cell.height);
    let line = |row: Vec<molf_session::Span>| row.into_iter().map(span).collect::<Arc<[Span]>>();
    let cursor = match frame.cursor {
        None => Cursor::Hidden,
        Some((col, row)) => Cursor::Shown {
            at: Cell { col, row },
            // The engine cannot tell its own default from a block the program
            // asked for, so a block is sent as "no preference" and the
            // window's setting applies to it (T11).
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
        fg: frame.fg.map(rgb),
        bg: frame.bg.map(rgb),
        scrollback: scrollbar(bar),
        history_revision,
        mouse: frame.mouse,
        above: above.into_iter().map(line).collect(),
        below: below.into_iter().map(line).collect(),
        marks: marks.into_iter().map(|(row, kind)| Mark(row, mark_kind(kind))).collect(),
        images: images.into_iter().map(|image| placement(image, cell)).collect(),
    }
}

/// A picture's placement as the wire carries it: with the cell its pixels
/// are counted in, since a client's own cell is another.
fn placement(image: molf_session::ImagePlacement, cell: CellPixels) -> Placement {
    let source = image.source;
    Placement {
        image: image.image,
        row: image.row,
        col: image.col,
        cols: image.cols,
        rows: image.rows,
        offset: (image.x_offset, image.y_offset),
        size: (image.width, image.height),
        source: (source.x, source.y, source.width, source.height),
        z: image.z,
        cell,
    }
}

fn mark_kind(kind: molf_session::MarkKind) -> MarkKind {
    match kind {
        molf_session::MarkKind::Restored { written } => MarkKind::Restored { written },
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

fn colour(colour: molf_session::Colour) -> Colour {
    match colour {
        molf_session::Colour::Ansi(index) => Colour::Ansi(index),
        molf_session::Colour::Foreground => Colour::Foreground,
        molf_session::Colour::Background => Colour::Background,
        molf_session::Colour::Rgb(value) => Colour::Rgb(rgb(value)),
    }
}

fn span(span: molf_session::Span) -> Span {
    Span {
        text: span.text,
        fg: span.fg.map(colour),
        bg: span.bg.map(colour),
        attrs: span.attrs,
        link: span.link,
        cells: match span.cells {
            molf_session::Cells::Narrow => Cells::Narrow,
            molf_session::Cells::Wide => Cells::Wide,
            molf_session::Cells::Cluster { wide } => Cells::Cluster { wide },
        },
    }
}
