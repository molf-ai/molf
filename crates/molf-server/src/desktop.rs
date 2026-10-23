//! Where the person's desktop is when no window of this machine has said
//! (D321): what the session manager holds.
//!
//! A window brings its desktop with its hello (D208, D215), as a tmux client
//! does with `update-environment`. Before any window has come — the daemon
//! started over ssh or from a TTY, a phone opening a session, the tray
//! asked for a window — the desktop is the graphical session's, and the
//! place it is written down is the user's service manager: the compositor
//! puts `WAYLAND_DISPLAY` and its sockets there when it starts and takes
//! them out when it ends (`niri-session`, GNOME, Plasma), and that is where
//! the portals and every other program started outside the session find
//! the display. The environment the daemon itself was started with is
//! never asked: it is the one place nobody keeps up to date.

use std::ffi::OsString;

use molf_proto::DESKTOP_VARS;

/// Where the desktop is, from somewhere other than a window.
pub trait DesktopSource: Send + Sync {
    /// The values of [`DESKTOP_VARS`] the session names; `None` when there
    /// is no graphical session to name.
    fn desktop(&self) -> Option<Vec<(String, String)>>;
}

/// No desktop but a window's: a daemon inside a test, which must not find
/// the person's own session.
pub struct NoDesktop;

impl DesktopSource for NoDesktop {
    fn desktop(&self) -> Option<Vec<(String, String)>> {
        None
    }
}

/// How long the service manager may take to answer. A local socket answers
/// in milliseconds; this is for a manager that hangs, so that a session
/// still starts.
#[cfg(target_os = "linux")]
const ANSWER: std::time::Duration = std::time::Duration::from_secs(1);

/// The user's systemd, through `systemctl --user show-environment`: its
/// documented way to say the manager's environment, and no D-Bus in the
/// daemon (A2 — the binary is static and has none). On a system without
/// systemd — macOS, Windows, another init — there is no answer, and only a
/// window says where the desktop is.
pub struct SessionManager {
    /// What `systemctl` finds the user's manager by: the runtime directory
    /// and the session bus of the environment the daemon was started with,
    /// taken before it became the login shell's (D208), which has neither.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    reach: Vec<(&'static str, OsString)>,
}

impl SessionManager {
    /// Taken from this process's environment as it is now: call before the
    /// daemon's becomes the login shell's.
    pub fn from_start() -> Self {
        let reach = ["XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"]
            .into_iter()
            .filter_map(|name| Some((name, std::env::var_os(name)?)))
            .collect();
        Self { reach }
    }
}

impl DesktopSource for SessionManager {
    #[cfg(target_os = "linux")]
    fn desktop(&self) -> Option<Vec<(String, String)>> {
        use std::{
            process::{Command, Stdio},
            time::{Duration, Instant},
        };
        let mut systemctl = Command::new("systemctl");
        systemctl
            .args(["--user", "show-environment"])
            .env_clear()
            .envs(self.reach.iter().map(|(name, value)| (name, value)))
            .envs(std::env::var_os("PATH").map(|path| ("PATH", path)))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child =
            systemctl.spawn().map_err(|error| tracing::debug!("desktop: systemctl not run: {error}")).ok()?;
        // The answer is a few kilobytes, below what a pipe holds: waiting
        // for the exit before reading cannot block the writer.
        let deadline = Instant::now() + ANSWER;
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => break,
                Ok(Some(status)) => {
                    tracing::debug!("desktop: systemctl --user show-environment: {status}");
                    return None;
                }
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
                Ok(None) | Err(_) => {
                    tracing::warn!("desktop: the user's systemd did not answer in {ANSWER:?}");
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        }
        let mut out = String::new();
        std::io::Read::read_to_string(&mut child.stdout.take()?, &mut out).ok()?;
        of_manager(&out)
    }

    #[cfg(not(target_os = "linux"))]
    fn desktop(&self) -> Option<Vec<(String, String)>> {
        None
    }
}

/// The desktop in `systemctl show-environment`'s answer: `NAME=value` a
/// line, a value with what a shell would read specially written
/// `NAME=$'…'`. None of the desktop's values needs that — names of sockets
/// and paths — and one that does is left out rather than unquoted by hand.
///
/// Only a session with a display is a desktop: a manager that runs with no
/// graphical login (a server, a login over ssh with lingering) still has a
/// runtime directory and a bus, and a session told of them would be told
/// of a desktop that is not there. And not the agent: the desk's agent
/// belongs to the person at the desk, which a window says (D215); with no
/// window the agent stays the newest ssh connection's, so that a forwarded
/// agent is not replaced by the keys of a machine nobody sits at.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn of_manager(answer: &str) -> Option<Vec<(String, String)>> {
    let desktop: Vec<(String, String)> = answer
        .lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(name, value)| {
            DESKTOP_VARS.contains(name) && !name.starts_with("SSH_") && !value.is_empty() && !value.starts_with("$'")
        })
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();
    desktop.iter().any(|(name, _)| matches!(name.as_str(), "WAYLAND_DISPLAY" | "DISPLAY")).then_some(desktop)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The owner's niri session, as `systemctl --user show-environment`
    /// printed it on 2026-10-24, abridged.
    const NIRI: &str = "\
BROWSER=firefox
DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus
DISPLAY=:0
GTK_PATH=$'/a b'
NIRI_SOCKET=/run/user/1000/niri.wayland-1.2257.sock
SSH_AUTH_SOCK=/run/user/1000/gcr/ssh
WAYLAND_DISPLAY=wayland-1
XDG_CURRENT_DESKTOP=niri
XDG_RUNTIME_DIR=/run/user/1000
XDG_SESSION_TYPE=wayland
";

    #[test]
    fn the_desktop_is_what_the_manager_names_of_the_list_without_the_agent() {
        let desktop = of_manager(NIRI).unwrap();
        let names: Vec<&str> = desktop.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            [
                "DBUS_SESSION_BUS_ADDRESS",
                "DISPLAY",
                "NIRI_SOCKET",
                "WAYLAND_DISPLAY",
                "XDG_CURRENT_DESKTOP",
                "XDG_RUNTIME_DIR",
                "XDG_SESSION_TYPE",
            ]
        );
        assert!(desktop.contains(&("WAYLAND_DISPLAY".into(), "wayland-1".into())));
    }

    /// After `niri-session` took its variables out again, or on a server.
    #[test]
    fn a_manager_without_a_display_names_no_desktop() {
        let after = "DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus\nXDG_RUNTIME_DIR=/run/user/1000\n";
        assert_eq!(of_manager(after), None);
        assert_eq!(of_manager("WAYLAND_DISPLAY=\n"), None);
        assert_eq!(of_manager("WAYLAND_DISPLAY=$'odd name'\n"), None);
        assert_eq!(of_manager(""), None);
    }
}
