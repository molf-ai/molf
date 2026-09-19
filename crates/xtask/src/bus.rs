//! A session bus of our own.
//!
//! The live desktop takes no part: without this the application under test
//! would publish its accessibility tree to the person's real screen reader and
//! send its notifications to their real desktop. `dbus-run-session` would do
//! the same, but only by wrapping us — and then every later step would live
//! inside a shell.

use std::{
    process::{Command, Stdio},
    time::Duration,
};

use anyhow::Result;

use crate::procs::{self, Group};

pub struct Bus {
    /// Ready to be put into `DBUS_SESSION_BUS_ADDRESS`.
    pub address: String,
    _daemon: Group,
}

impl Bus {
    pub fn start() -> Result<Bus> {
        let mut daemon = Group::spawn(
            "dbus-daemon",
            Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address=1"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null()),
        )?;
        let address = procs::first_line(&mut daemon, Duration::from_secs(15))?;
        Ok(Bus { address, _daemon: daemon })
    }
}
