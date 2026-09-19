//! A virtual display of our own.
//!
//! The number is chosen by the server (`-displayfd`), not by us: a fixed `:99`
//! collides with the next run of the same command, and the scripts this
//! replaces each carried a number of their own for exactly that reason.

use std::{
    process::{Command, Stdio},
    time::Duration,
};

use anyhow::{Context, Result};

use crate::procs::{self, Group};

pub struct Display {
    /// `:N`, ready to be put into `DISPLAY`.
    pub name: String,
    _server: Group,
}

impl Display {
    pub fn start(width: u32, height: u32) -> Result<Display> {
        let mut server = Group::spawn(
            "Xvfb",
            Command::new("Xvfb")
                // Fd 1: the server picks the first free display and writes its
                // number there once it accepts connections. No `sleep 1`.
                .args(["-displayfd", "1"])
                .args(["-screen", "0", &format!("{width}x{height}x24")])
                // No cookie to hand around; the display is private anyway.
                .args(["-ac", "-nolisten", "tcp"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null()),
        )?;
        let number = procs::first_line(&mut server, Duration::from_secs(15))?;
        let number: u32 = number.parse().with_context(|| format!("Xvfb printed {number:?}, not a display number"))?;
        Ok(Display { name: format!(":{number}"), _server: server })
    }
}
