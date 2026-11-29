//! The window's half of a terminal (T1–T11): a copy of the screen, its own
//! `Element`, and what a person does to it by hand. The pty, the engine and the
//! history are in the daemon; what the copy means — columns, words, links,
//! matches — is `molf_proto::screen`'s, shared with every other client.

mod element;
mod keys;
mod mark;
mod picture;
mod view;

pub use picture::EDGE as picture_edge;
pub use view::{TerminalEvent, TerminalView};
