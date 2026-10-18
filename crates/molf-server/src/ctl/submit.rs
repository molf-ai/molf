//! Putting text into a session and pressing Enter: the one place a submit
//! is put together.
//!
//! The protocol has no submit of its own yet, so it is two inputs from here —
//! a paste, which the engine wraps in bracketed-paste marks when the program
//! asked for them (and strips an end mark hidden in the text), then Enter
//! after `delay`. Two inputs from one connection reach the pty in order;
//! the delay is for the program, not for the wire: Claude Code reads an
//! Enter that arrives in the same read as the end of a paste as part of the
//! paste now and then, and the text stays in its input box. When the daemon
//! learns a submit of its own, this function is what changes — its callers
//! do not.
//!
//! `typed` sends the text as keystrokes instead of a paste: what a menu
//! acts on — a permission prompt takes the digit of its choice as a key, and
//! may take a paste for nothing.

use std::time::Duration;

use molf_proto::{InputEvent, SessionInfo};

use super::{Failure, conn::Conn};

pub fn submit(
    conn: &Conn,
    info: &SessionInfo,
    text: &[u8],
    typed: bool,
    enter: bool,
    delay: Duration,
) -> Result<(), Failure> {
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
