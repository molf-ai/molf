//! Layer 3 (TS3): one test binary, one module per scenario. Linux drives the
//! window under Xvfb; macOS (TS9) drives the daemon and watches the desktop;
//! Windows (spec/windows.md, slice 3) runs on the stand's desktop.

#[cfg(target_os = "linux")]
mod agent;
#[cfg(target_os = "linux")]
mod clipboard;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "linux")]
mod other_build;
#[cfg(target_os = "linux")]
mod pictures;
#[cfg(target_os = "linux")]
mod reboot;
#[cfg(target_os = "linux")]
mod remote;
#[cfg(target_os = "linux")]
mod restore;
#[cfg(target_os = "linux")]
mod smoke;
#[cfg(target_os = "linux")]
mod stand_far;
#[cfg(target_os = "linux")]
mod tearoff;
#[cfg(target_os = "linux")]
mod tray;
#[cfg(target_os = "linux")]
mod voice;
#[cfg(target_os = "linux")]
mod wheel;
#[cfg(windows)]
mod windows;
