//! The foundation every molf crate may sit on: what the operating system
//! gives and how molf uses it, with neither GPUI nor a pty.
//!
//! Only things more than one role needs belong here, and only things that
//! are about the platform rather than about molf's model.

pub mod atomic;
pub mod bundle;
#[cfg(unix)]
pub mod fds;
pub mod install;
pub mod logging;
pub mod net;
pub mod paths;
pub mod persist;
pub mod process;
pub mod running;
pub mod socket;
pub mod system;
pub mod user_session;
pub mod wake;
#[cfg(windows)]
pub mod windows;

pub use paths::Dirs;

/// Which platform's defaults and paths apply. A value rather than `cfg!`, so
/// both sets are loaded and tested on one machine — otherwise the macOS half
/// is only ever exercised on macOS, which is how it rots. Windows shares the
/// Linux keymap (K8) and has paths of its own (spec/windows.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Platform {
    Linux,
    MacOs,
    Windows,
}

impl Platform {
    pub const ALL: [Platform; 3] = [Platform::Linux, Platform::MacOs, Platform::Windows];

    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Platform::MacOs
        } else if cfg!(windows) {
            Platform::Windows
        } else {
            Platform::Linux
        }
    }
}
