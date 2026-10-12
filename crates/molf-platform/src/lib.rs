//! The foundation every molf crate may sit on: what the operating system
//! gives and how molf uses it, with neither GPUI nor a pty.
//!
//! Only things more than one role needs belong here, and only things that
//! are about the platform rather than about molf's model.

pub mod atomic;
pub mod fds;
pub mod logging;
pub mod paths;
pub mod persist;
pub mod running;
pub mod system;
pub mod wake;

pub use paths::Dirs;

/// Which platform's defaults and paths apply. A value rather than `cfg!`, so
/// both sets are loaded and tested on one machine — otherwise the macOS half
/// is only ever exercised on macOS, which is how it rots. Windows, if it ever
/// appears, shares the Linux keymap (K8) and gets its own paths then.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Platform {
    Linux,
    MacOs,
}

impl Platform {
    pub const ALL: [Platform; 2] = [Platform::Linux, Platform::MacOs];

    pub fn current() -> Self {
        if cfg!(target_os = "macos") { Platform::MacOs } else { Platform::Linux }
    }
}
