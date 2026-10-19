//! The window's half of a terminal (T1–T11): a copy of the screen, its own
//! `Element`, and what a person does to it by hand. The pty, the engine and the
//! history are in the daemon; what the copy means — columns, words, links,
//! matches — is `molf_proto::screen`'s, shared with every other client.

mod element;
mod glyphs;
pub(crate) mod keys;
mod view;

#[cfg(test)]
pub(in crate::gui) use view::MenuItem;
pub use view::{TerminalEvent, TerminalView};
