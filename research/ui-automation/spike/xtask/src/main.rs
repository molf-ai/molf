//! Project tasks that are too involved for a command line.
//!
//! The one task today is `live`: build the application, put a private
//! accessibility session around it and run the live tests inside. On Linux
//! that means a display, a bus, two daemons and two property writes; on macOS
//! and Windows it means nothing at all, and the same command still works.
//!
//! Written in Rust rather than shell for exactly that reason — the differences
//! between the three platforms are `cfg`, not three scripts.

use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    thread,
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};

/// Everything we started, so it dies with us even if a test panics.
#[derive(Default)]
struct Session {
    children: Vec<Child>,
}

impl Session {
    fn spawn(&mut self, command: &mut Command) -> Result<u32> {
        let child = command
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("could not start {:?}", command.get_program()))?;
        let pid = child.id();
        self.children.push(child);
        Ok(pid)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        for child in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// A session bus of our own: the live desktop takes no part, and it dies with
/// this process. `dbus-run-session` would do the same, but only by wrapping
/// us — and then every later step would live inside a shell.
fn private_bus(session: &mut Session) -> Result<String> {
    let mut daemon = Command::new("dbus-daemon")
        .args(["--session", "--print-address=1", "--nofork"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("could not start dbus-daemon")?;

    let stdout = daemon.stdout.take().ok_or_else(|| anyhow!("no output from dbus-daemon"))?;
    let address = BufReader::new(stdout)
        .lines()
        .next()
        .ok_or_else(|| anyhow!("dbus-daemon printed no address"))??;

    session.children.push(daemon);
    Ok(address)
}

/// The two properties AccessKit watches. Without them a window publishes
/// nothing, and every test times out with no explanation.
fn announce_assistive_technology(bus: &str) -> Result<()> {
    futures_lite::future::block_on(async {
        let connection = zbus::connection::Builder::address(bus)?.build().await?;
        for property in ["IsEnabled", "ScreenReaderEnabled"] {
            connection
                .call_method(
                    Some("org.a11y.Bus"),
                    "/org/a11y/bus",
                    Some("org.freedesktop.DBus.Properties"),
                    "Set",
                    &("org.a11y.Status", property, zbus::zvariant::Value::Bool(true)),
                )
                .await
                .with_context(|| format!("could not set org.a11y.Status.{property}"))?;
        }
        Ok(())
    })
}

fn live(extra: Vec<String>) -> Result<()> {
    let status = Command::new("cargo")
        .args(["build", "--release", "-p", "molf-a11y-demo"])
        .status()?;
    if !status.success() {
        bail!("the application did not build");
    }

    let mut tests = Command::new("cargo");
    tests
        .args(["test", "-p", "molf-live", "--release", "--", "--test-threads=1"])
        .args(&extra)
        .env("MOLF_APP_BIN", std::env::current_dir()?.join("target/release/molf-a11y-demo"));

    let mut session = Session::default();

    #[cfg(target_os = "linux")]
    {
        let display = ":99";
        session.spawn(
            Command::new("Xvfb").args([display, "-screen", "0", "1280x1024x24", "-ac"]),
        )?;
        thread::sleep(Duration::from_secs(1));

        let bus = private_bus(&mut session)?;
        let libexec = std::env::var("MOLF_ATSPI_LIBEXEC")
            .unwrap_or_else(|_| "/usr/libexec".to_string());

        for daemon in ["at-spi-bus-launcher", "at-spi2-registryd"] {
            let mut command = Command::new(format!("{libexec}/{daemon}"));
            command.env("DBUS_SESSION_BUS_ADDRESS", &bus).env("DISPLAY", display);
            if daemon.ends_with("launcher") {
                command.arg("--launch-immediately");
            }
            session.spawn(&mut command)?;
            thread::sleep(Duration::from_secs(1));
        }

        announce_assistive_technology(&bus)?;

        tests
            .env("DISPLAY", display)
            .env("WAYLAND_DISPLAY", "")
            .env("DBUS_SESSION_BUS_ADDRESS", &bus)
            .env("MOLF_A11Y_READY", "1");
    }

    let status = tests.status()?;
    if !status.success() {
        bail!("live tests failed");
    }
    Ok(())
}

fn main() -> Result<()> {
    match std::env::args().nth(1).as_deref() {
        // A bare `--` may arrive from the shell as well as from the alias;
        // libtest would take it for a filter.
        Some("live") => live(std::env::args().skip(2).filter(|arg| arg != "--").collect()),
        Some(other) => bail!("unknown task {other:?}; known tasks: live"),
        None => bail!("usage: cargo xtask live"),
    }
}
