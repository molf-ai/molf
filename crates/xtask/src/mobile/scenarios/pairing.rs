use std::{path::Path, time::Duration};

use molf_proto::PairingClosedReason;

use super::{desk_name, pair_fresh};
use crate::mobile::{daemon::Daemon, emulator::Emulator};

/// With nothing paired yet the app opens on its first-launch screen.
pub(crate) fn computers(emulator: &Emulator, out: &Path) -> Result<(), String> {
    emulator.fresh_install()?;
    emulator.adb(&["shell", "am", "start", "-W", "-n", "molf.app/.MainActivity"])?;
    emulator.wait_for_text("Connect your computer")?;
    emulator.screenshot(&out.join("computers.png"))?;
    Ok(())
}

/// MB-2: a real daemon, pairing by the link (the QR's contents by `adb`),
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
    let alpha = desk.spawn(&folder, Some("alpha"))?;
    let _beta = desk.spawn(&folder, Some("beta"))?;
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
    let _ = alpha;

    // The daemon restarted: the phone is back on its own, with the new
    // run's list — sessions do not outlive their daemon (D216), so the
    // rows it showed while the line was down go.
    daemon.stop()?;
    let daemon = Daemon::start_again(daemon)?;
    let desk = daemon.connect()?;
    desk.subscribe()?;
    emulator.wait_for_no_text("beta")?;
    desk.spawn(&folder, Some("alpha"))?;
    emulator.wait_for_text("alpha")?;
    emulator.screenshot(&out.join("sessions-restored.png"))?;

    // A second computer (D149): pairing it makes it current; the bar's
    // name drops the list of computers, a pick there switches back, and
    // the app started anew opens on the one picked last.
    // Called "second" in its own daemon.json: the name a computer gives
    // itself is the one shown (D218), and two on one machine would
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
    emulator.tap_tag("switch-computer")?;
    emulator.wait_for_tag("computers")?;
    emulator.screenshot(&out.join("computers.png"))?;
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
