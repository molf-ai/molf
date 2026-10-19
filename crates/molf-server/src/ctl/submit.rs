//! Putting text into a session and pressing Enter: the one place a submit
//! is put together.
//!
//! Text with Enter is the daemon's own `Submit` (D291): it pastes, waits
//! for the pty to take it and for the program to settle, then presses Enter
//! itself, so neither a slow link nor this process's timing can split the
//! two — Claude Code holds an Enter that comes while it still takes a paste
//! in, and a paste that follows joins the first (D440); the daemon waits
//! for an agent to take each message. Without Enter, or typed, it is plain
//! input: a paste the engine wraps in bracketed-paste marks when the
//! program asked for them, or keystrokes.
//!
//! `typed` sends the text as keystrokes instead of a paste: what a menu
//! acts on — a permission prompt takes the digit of its choice as a key, and
//! may take a paste for nothing.

use std::time::Duration;

use molf_proto::{Call, InputEvent, SessionInfo};

use super::{Failure, conn::Conn};

pub fn submit(
    conn: &Conn,
    info: &SessionInfo,
    text: &[u8],
    typed: bool,
    enter: bool,
    delay: Duration,
) -> Result<(), Failure> {
    if enter && !typed && !text.is_empty() {
        let text = String::from_utf8_lossy(text).into_owned();
        conn.ok(Call::Submit { session: info.id, incarnation: info.incarnation, text, attachments: Vec::new() })?;
        return conn.delivered(info.id);
    }
    if !text.is_empty() {
        let event = if typed {
            InputEvent::Text { text: String::from_utf8_lossy(text).into_owned() }
        } else {
            InputEvent::Paste { data: text.to_vec() }
        };
        conn.client.input(info.id, info.incarnation, event);
        if enter {
            // Delivered first: the delay starts once the text is in the
            // pty, not while it waits in a socket buffer.
            conn.delivered(info.id)?;
            std::thread::sleep(delay);
        }
    }
    if enter {
        conn.press(info, "enter");
    }
    conn.delivered(info.id)
}
