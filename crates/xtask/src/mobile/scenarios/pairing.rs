use std::{path::Path, time::Duration};

use molf_proto::PairingClosedReason;

use super::{desk_name, pair_fresh};
use crate::mobile::{daemon::Daemon, emulator::Emulator};

/// With nothing paired yet the app opens on its first-launch screen.
pub(crate) fn hosts(emulator: &Emulator, out: &Path) -> Result<(), String> {
    emulator.fresh_install()?;
    emulator.adb(&["shell", "am", "start", "-W", "-n", "molf.app/.MainActivity"])?;
    emulator.wait_for_text("Connect your host")?;
    emulator.screenshot(&out.join("hosts.png"))?;
    Ok(())
}

/// A real daemon, pairing by the link (the QR's contents by `adb`),
/// the list as the window sees it, a second link of the same daemon, a
/// `cd` that renames a row, and a daemon restarted under the phone.
pub(crate) fn sessions(emulator: &Emulator, out: &Path, workspace: &Path) -> Result<(), String> {
    let daemon = Daemon::start(workspace, out)?;
    // Pairing: the link, with the daemon's loopback seen from the emulator.
    let desk = pair_fresh(emulator, &daemon)?;
    if desk.devices()? != 1 {
        return Err("one pairing, one device expected".into());
    }

    // The list follows the window.
    let folder = daemon.folder();
    desk.spawn(&folder, Some("alpha"))?;
    desk.spawn(&folder, Some("beta"))?;
    emulator.wait_for_text("alpha")?;
    emulator.wait_for_text("beta")?;
    emulator.screenshot(&out.join("sessions.png"))?;

    // A second link of the same daemon: addresses refreshed, no new device.
    let again = desk.open_pairing()?.replace("127.0.0.1", "10.0.2.2");
    emulator.open_link(&again)?;
    std::thread::sleep(Duration::from_secs(3));
    if desk.devices()? != 1 {
        return Err("the second link paired the phone twice".into());
    }
    emulator.wait_for_text("alpha")?;

    // `cd` in a session without a name of its own renames its row.
    let plain = desk.spawn(&folder, None)?;
    emulator.wait_for_text(&plain.name)?;
    desk.type_line(&plain, "cd /tmp")?;
    emulator.wait_for_text("tmp")?;

    // The daemon stopped and started again: it brings its sessions back from
    // disk, and the phone is back on its own, on the new run's list — with
    // the rows it had, and with a session started since.
    let connections = daemon.log_count("phone connected")?;
    daemon.stop()?;
    let daemon = Daemon::start_again(daemon)?;
    let desk = daemon.connect()?;
    desk.subscribe()?;
    daemon.wait_for_log("phone connected", connections + 1)?;
    desk.spawn(&folder, Some("delta"))?;
    emulator.wait_for_text("delta")?;
    emulator.wait_for_text("alpha")?;
    emulator.wait_for_text("beta")?;
    emulator.screenshot(&out.join("sessions-restored.png"))?;

    // A second host: pairing it makes it current; the bar's
    // name drops the list of hosts, a pick there switches back, and
    // the app started anew opens on the one picked last.
    // Called "second" in its own daemon.json: the name a host gives
    // itself is the one shown, and two on one machine would
    // otherwise both be its host's.
    let second = Daemon::start_named(workspace, out, "second")?;
    let other = second.connect()?;
    other.subscribe()?;
    let link = other.open_pairing()?.replace("127.0.0.1", "10.0.2.2");
    emulator.open_link(&link)?;
    other.wait_for_pairing(PairingClosedReason::Paired)?;
    other.spawn(&second.folder(), Some("gamma"))?;
    emulator.wait_for_text("gamma")?;
    emulator.wait_for_no_text("alpha")?;
    emulator.tap_tag("switch-host")?;
    emulator.wait_for_tag("hosts")?;
    emulator.screenshot(&out.join("hosts.png"))?;
    let first_name = desk_name(emulator)?;
    emulator.tap_text(&first_name)?;
    emulator.wait_for_text("alpha")?;
    emulator.adb(&["shell", "am", "force-stop", "molf.app"])?;
    emulator.adb(&["shell", "am", "start", "-W", "-n", "molf.app/.MainActivity"])?;
    emulator.wait_for_text("alpha")?;
    emulator.wait_for_no_text("gamma")?;
    other.close();
    second.stop()?;

    desk.close();
    daemon.stop()?;
    Ok(())
}
