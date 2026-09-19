//! The sealed environment both tasks run the application in: a display, a
//! session bus and an accessibility bus that belong to this run alone.
//!
//! All three, also for scenarios that never look at the accessibility tree.
//! A private session bus *without* an accessibility stack is not neutral: the
//! bus activates `org.a11y.Bus` from the machine's service files on the first
//! request, the launcher it starts cannot bring up a registry, and AccessKit
//! panics on the error inside the application (seen with the first scenario
//! run on a bare bus). With our own launcher and registry already on the bus
//! nothing is activated and nothing of the person's desktop is touched.

use std::process::Command;

use anyhow::Result;

use crate::{bus::Bus, display::Display};

/// Who the application is told is watching.
#[derive(Clone, Copy, PartialEq)]
pub enum Audience {
    /// Accessibility is available and explicitly idle: both flags are written
    /// `false`, so the window is told nobody is looking. Explicitly, because
    /// left alone the flags follow the person's desktop settings (see
    /// `a11y`). What scenarios run under. This removes the *known* cost of a
    /// published tree from a measurement; it is not a claim that accessibility
    /// then costs nothing (TS7 forbids that promise) — measure it.
    Nobody,
    /// The flags of a running screen reader are set, so the window publishes
    /// its tree. What the live tests need (TS3).
    ScreenReader,
}

pub struct Environment {
    // Dropped in this order: the display goes after everything that drew on
    // it, the bus after everything that talked on it.
    #[cfg(target_os = "linux")]
    _accessibility: crate::a11y::Accessibility,
    pub bus: Bus,
    pub display: Display,
}

impl Environment {
    pub fn start(width: u32, height: u32, audience: Audience) -> Result<Environment> {
        let display = Display::start(width, height)?;
        let bus = Bus::start()?;
        #[cfg(target_os = "linux")]
        let _accessibility = crate::a11y::Accessibility::start(&bus, &display, audience)?;
        #[cfg(not(target_os = "linux"))]
        let _ = audience;
        Ok(Environment {
            #[cfg(target_os = "linux")]
            _accessibility,
            bus,
            display,
        })
    }

    /// Points a process at this environment and away from the person's own.
    pub fn apply(&self, command: &mut Command) {
        command
            .env("DISPLAY", &self.display.name)
            // GPUI prefers Wayland whenever this is set; the person's own
            // compositor must not get the window.
            .env_remove("WAYLAND_DISPLAY")
            .env("DBUS_SESSION_BUS_ADDRESS", &self.bus.address)
            // A shortcut past the session bus straight to the desktop's
            // accessibility bus, if the person's session exports one.
            .env_remove("AT_SPI_BUS_ADDRESS");
    }
}
