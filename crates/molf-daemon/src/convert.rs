//! Wire types to the session crate's own. The session crate does not know the
//! protocol, and the protocol does not know the engine (T15).

use molf_proto::{MouseButton, MouseInput, MouseKind};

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
