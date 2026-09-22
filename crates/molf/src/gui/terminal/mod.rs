//! The window's half of a terminal (T1–T11): a copy of the screen, its own
//! `Element`, and what a person does to it by hand. The pty, the engine and the
//! history are in the daemon.

pub mod element;
pub mod grid;
pub mod keys;
pub mod links;
pub mod selection;
pub mod view;

pub use view::{TerminalEvent, TerminalView};
