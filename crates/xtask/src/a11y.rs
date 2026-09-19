//! The accessibility third of the environment (TS3): the AT-SPI bus launcher,
//! its registry, and — for the live tests — the two flags that make a window
//! publish a tree at all.
//!
//! The order follows xa11y's own harness step for step; the waits between the
//! steps are ours. Each daemon is asked for by name on the bus instead of
//! being given a second to get up — a second is both too long for every run
//! and too short for a loaded CI machine.

use std::{
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use zbus::blocking::{Connection, connection::Builder};

use crate::{bus::Bus, display::Display, environment::Audience, procs::Group};

const READY: Duration = Duration::from_secs(15);

pub struct Accessibility {
    _registry: Group,
    _launcher: Group,
}

impl Accessibility {
    pub fn start(bus: &Bus, display: &Display, audience: Audience) -> Result<Accessibility> {
        let libexec = PathBuf::from(
            std::env::var_os("MOLF_ATSPI_LIBEXEC")
                .ok_or_else(|| anyhow!("MOLF_ATSPI_LIBEXEC is not set — run inside `nix develop` (A14)"))?,
        );
        let daemon = |name: &str, args: &[&str]| -> Result<Group> {
            Group::spawn(
                name,
                Command::new(libexec.join(name))
                    .args(args)
                    .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
                    .env("DISPLAY", &display.name)
                    .env_remove("WAYLAND_DISPLAY")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null()),
            )
        };

        let session = Builder::address(bus.address.as_str())?.build().context("could not connect to the private bus")?;

        let launcher = daemon("at-spi-bus-launcher", &["--launch-immediately"])?;
        wait_for_name(&session, "org.a11y.Bus")?;

        let registry = daemon("at-spi2-registryd", &[])?;
        let address: String = session
            .call_method(Some("org.a11y.Bus"), "/org/a11y/bus", Some("org.a11y.Bus"), "GetAddress", &())
            .context("org.a11y.Bus.GetAddress")?
            .body()
            .deserialize()?;
        let accessibility =
            Builder::address(address.as_str())?.build().context("could not connect to the accessibility bus")?;
        wait_for_name(&accessibility, "org.a11y.atspi.Registry")?;

        // The two properties AccessKit watches: a window publishes a tree
        // only while they say somebody is looking.
        //
        // Both are written in *both* directions, never left as found. The
        // launcher takes its initial values from the person's desktop
        // settings, and on a machine with accessibility switched on they
        // start out `true` — measured: a scenario meant to run unobserved was
        // publishing a live tree, and a live run "worked" before anything here
        // had set a flag. The value is read back, because a write that the
        // launcher ignores would bring the same two mistakes back silently.
        let watched = audience == Audience::ScreenReader;
        for property in ["IsEnabled", "ScreenReaderEnabled"] {
            session
                .call_method(
                    Some("org.a11y.Bus"),
                    "/org/a11y/bus",
                    Some("org.freedesktop.DBus.Properties"),
                    "Set",
                    &("org.a11y.Status", property, zbus::zvariant::Value::Bool(watched)),
                )
                .with_context(|| format!("could not set org.a11y.Status.{property}"))?;
            let reply = session
                .call_method(
                    Some("org.a11y.Bus"),
                    "/org/a11y/bus",
                    Some("org.freedesktop.DBus.Properties"),
                    "Get",
                    &("org.a11y.Status", property),
                )
                .with_context(|| format!("could not read org.a11y.Status.{property} back"))?;
            let body = reply.body();
            let value: zbus::zvariant::Value = body.deserialize()?;
            if value != zbus::zvariant::Value::Bool(watched) {
                bail!("org.a11y.Status.{property} is {value:?} after being set to {watched}");
            }
        }

        Ok(Accessibility { _registry: registry, _launcher: launcher })
    }
}

fn wait_for_name(connection: &Connection, name: &str) -> Result<()> {
    let started = Instant::now();
    loop {
        let owned: bool = connection
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "NameHasOwner",
                &(name,),
            )?
            .body()
            .deserialize()?;
        if owned {
            return Ok(());
        }
        if started.elapsed() > READY {
            bail!("{name} did not appear on the bus within {READY:?}");
        }
        thread::sleep(Duration::from_millis(50));
    }
}
