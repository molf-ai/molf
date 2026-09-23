//! The foundation every molf crate may sit on: what the operating system
//! gives and how molf uses it, with neither GPUI nor a pty.
//!
//! Only things more than one role needs belong here, and only things that
//! are about the platform rather than about molf's model.

pub mod names;
pub mod persist;
