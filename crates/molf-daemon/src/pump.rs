//! Turning engines into pictures (DM9).
//!
//! A screen is computed once per session per frame no matter how many clients
//! watch it: walking the cells is the expensive part, and doing it per viewer
//! is how a daemon ends up slower than the terminal it serves. The pump sleeps
//! on a condition until some pty has produced output; an idle daemon computes
//! nothing and wakes nobody (A8).

use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use molf_proto::{Screen, Scrollbar, Span};

use crate::hub::Hub;

/// One frame at sixty hertz. Producing pictures faster than a client can draw
/// them is paying for pictures nobody sees.
pub const FRAME: Duration = Duration::from_millis(16);

pub fn run(hub: Arc<Hub>) {
    loop {
        hub.wait_for_pump();
        pump_once(&hub);
        std::thread::sleep(FRAME);
    }
}

/// One pass over the sessions that changed.
pub fn pump_once(hub: &Hub) {
    for entry in hub.entries() {
        if !entry.dirty.swap(false, Ordering::AcqRel) {
            continue;
        }
        let Some(session) = entry.live() else { continue };
        let (frame, bar, revision) = session.frame_snapshot();
        entry.publish(to_screen(&frame, bar, revision));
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

pub fn to_screen(frame: &molf_session::Frame, bar: molf_session::Scrollbar, history_revision: u64) -> Screen {
    Screen {
        rows: frame
            .rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|span| Span(span.text.clone(), span.fg.map(rgb), span.bg.map(rgb), span.attrs, span.link.clone()))
                    .collect()
            })
            .collect(),
        cursor: frame.cursor,
        // The engine cannot tell its own default from a block the program asked
        // for, so a block is sent as "no preference" and the window's setting
        // applies to it (T13).
        cursor_shape: match frame.cursor_shape {
            molf_session::CursorShape::Block => 0,
            molf_session::CursorShape::Bar => 2,
            molf_session::CursorShape::Underline => 3,
        },
        cursor_blink: frame.cursor_blink,
        fg: rgb(frame.fg),
        bg: rgb(frame.bg),
        scrollback: scrollbar(bar),
        history_revision,
    }
}
