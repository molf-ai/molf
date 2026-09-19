//! The parts of molf's model that need neither GPUI nor a pty.
//!
//! The interface renders what comes from here, the daemon persists it, and the
//! tests exercise it without a window.

pub mod names;
pub mod persist;
pub mod project;
