//! What a client does with its copy of a screen, without drawing it: the
//! replica the daemon's diffs keep, the scroller that asks for history,
//! columns and text ([`grid`]), selection, links, and matches of a search.
//! A window, the phone and a browser client need the same answers, and none
//! of it needs a display to be tested. The wire types are `molf-proto`'s.

pub mod grid;
pub mod links;
mod replica;
mod scroller;
pub mod search;
pub mod selection;

pub use replica::{Changes, Gap, ScreenReplica};
pub use scroller::{Scroller, View, overscan};

/// Screens for tests, here and in the daemon's: the daemon's tracker and this
/// replica are the two ends of one wire, and their tests must build the same
/// pictures. Behind `testing`, so that no product links them.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use std::sync::Arc;

    use molf_proto::{Cell, Cursor, Line, Screen, Span};

    pub fn line(text: &str) -> Line {
        Arc::from(vec![Span::plain(text)])
    }

    pub fn screen(lines: &[&str]) -> Screen {
        Screen {
            rows: lines.iter().map(|l| line(l)).collect(),
            cols: 80,
            cursor: Cursor::Shown { at: Cell::default(), shape: None, blink: false },
            fg: None,
            bg: None,
            scrollback: Default::default(),
            history_revision: 0,
            mouse: false,
            above: Vec::new(),
            below: Vec::new(),
            marks: Vec::new(),
            images: Vec::new(),
        }
    }
}
