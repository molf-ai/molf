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

use molf_platform::user_session::UserManager;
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

/// The desktop as the user's service manager has it
/// (`molf_platform::user_session`, D322): systemd on Linux; elsewhere the
/// system keeps none, and only a window says where the desktop is.
pub struct ManagerDesktop(UserManager);

impl ManagerDesktop {
    /// The manager this process's environment names, as it is now: taken
    /// before the daemon's environment becomes the login shell's (D208),
    /// which names none.
    pub fn from_start() -> Self {
        Self(UserManager::from_env())
    }

    /// The session bus the manager is on: the person's login session, the
    /// keyring's too (plan restore.md, step 3).
    pub fn bus(&self) -> Option<String> {
        self.0.bus()
    }
}

impl DesktopSource for ManagerDesktop {
    fn desktop(&self) -> Option<Vec<(String, String)>> {
        let environment = self
            .0
            .environment()
            .inspect_err(|error| tracing::debug!("desktop: no word from the user's service manager: {error}"))
            .ok()??;
        of_manager(environment)
    }
}

/// The desktop in the manager's environment: the variables of the list.
///
/// Only a session with a display is a desktop: a manager that runs with no
/// graphical login (a server, a login over ssh with lingering) still has a
/// runtime directory and a bus, and a session told of them would be told
/// of a desktop that is not there. And not the agent: the desk's agent
/// belongs to the person at the desk, which a window says (D215); with no
/// window the agent stays the newest ssh connection's, so that a forwarded
/// agent is not replaced by the keys of a machine nobody sits at.
fn of_manager(environment: Vec<(String, String)>) -> Option<Vec<(String, String)>> {
    let desktop: Vec<(String, String)> = environment
        .into_iter()
        .filter(|(name, value)| DESKTOP_VARS.contains(&name.as_str()) && !name.starts_with("SSH_") && !value.is_empty())
        .collect();
    desktop.iter().any(|(name, _)| matches!(name.as_str(), "WAYLAND_DISPLAY" | "DISPLAY")).then_some(desktop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(lines: &str) -> Vec<(String, String)> {
        lines.lines().filter_map(|line| line.split_once('=')).map(|(n, v)| (n.into(), v.into())).collect()
    }

    /// The owner's niri session, as the manager held it on 2026-10-24,
    /// abridged.
    const NIRI: &str = "\
BROWSER=firefox
DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus
DISPLAY=:0
NIRI_SOCKET=/run/user/1000/niri.wayland-1.2257.sock
SSH_AUTH_SOCK=/run/user/1000/gcr/ssh
WAYLAND_DISPLAY=wayland-1
XDG_CURRENT_DESKTOP=niri
XDG_RUNTIME_DIR=/run/user/1000
XDG_SESSION_TYPE=wayland
";

    #[test]
    fn the_desktop_is_what_the_manager_names_of_the_list_without_the_agent() {
        let desktop = of_manager(pairs(NIRI)).unwrap();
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
        assert_eq!(of_manager(pairs(after)), None);
        assert_eq!(of_manager(pairs("WAYLAND_DISPLAY=\n")), None);
        assert_eq!(of_manager(Vec::new()), None);
    }
}
