use std::{path::Path, time::Duration};

use super::pair_fresh;
use crate::mobile::{daemon::Daemon, emulator::Emulator};

/// MB-5: out of sight the showings are detached and, thirty seconds on,
/// the connection is gone; back in front the screen is whole again; a
/// change of network remakes the connection; an agent that waits is a
/// notification, taken back once the session is looked at.
pub(crate) fn background(emulator: &Emulator, out: &Path, workspace: &Path) -> Result<(), String> {
    let fake_bin = workspace.join("crates/live/fixtures/fake-bin");
    let path = format!("{}:{}", fake_bin.display(), std::env::var("PATH").unwrap_or_default());
    let gates = out.join(format!("gates-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&gates);
    std::fs::create_dir_all(&gates).map_err(|e| e.to_string())?;
    let env = vec![("PATH".to_string(), path), ("FAKE_AGENT_GATE".to_string(), gates.to_string_lossy().into_owned())];
    let daemon = Daemon::start_with(workspace, out, env)?;
    let desk = pair_fresh(emulator, &daemon)?;
    let folder = daemon.folder();
    let term = desk.spawn(&folder, Some("term"))?;
    emulator.wait_for_text("term")?;
    emulator.tap_text("term")?;
    emulator.wait_for_tag("TerminalView")?;
    desk.type_line(&term, "echo before-home")?;
    emulator.wait_for_text("before-home")?;

    // Home: detached now. The connection is kept for the grace unless
    // Android aborts it first — this emulator does, five seconds in —
    // and either way it is gone by the end of the grace and not remade
    // while out of sight.
    let connected_before = daemon.log_count("phone connected")?;
    emulator.key(3)?;
    daemon.wait_for_log("phone detached", 1)?;
    std::thread::sleep(Duration::from_secs(35));
    daemon.wait_for_log("phone disconnected", 1)?;
    if daemon.log_count("phone connected")? != connected_before {
        return Err("the phone reconnected in the background".into());
    }

    // Back: a new connection, the showing attached again and whole.
    desk.type_line(&term, "echo while-away")?;
    emulator.adb(&["shell", "am", "start", "-W", "-n", "molf.app/.MainActivity"])?;
    daemon.wait_for_log("phone connected", connected_before + 1)?;
    emulator.wait_for_text("while-away")?;
    emulator.screenshot(&out.join("background-return.png"))?;

    // A change of network: the connection is made anew at once.
    let connected = daemon.log_count("phone connected")?;
    emulator.adb(&["shell", "svc", "wifi", "disable"])?;
    std::thread::sleep(Duration::from_secs(3));
    emulator.adb(&["shell", "svc", "wifi", "enable"])?;
    daemon.wait_for_log("phone connected", connected + 1)?;
    desk.type_line(&term, "echo after-network")?;
    emulator.wait_for_text("after-network")?;

    // An agent that waits: a notification with the session's name — the
    // person's, "term", which the prompt does not replace (S4); seen, it
    // is taken back.
    emulator.back_until("sessions")?; // the list: the session is out of sight
    desk.type_line(&term, "claude")?;
    desk.wait_for_sessions("the agent at work", |list| list.iter().any(|s| s.agent.is_some()))?;
    std::fs::write(gates.join("1"), "").map_err(|e| e.to_string())?;
    desk.wait_for_sessions("the agent waiting", |list| {
        list.iter().any(|s| s.agent.as_ref().is_some_and(|a| a.state == molf_proto::AgentState::Waiting))
    })?;
    emulator.wait_for_notification("android.title=String (term)")?;
    emulator.screenshot(&out.join("background-notification.png"))?;
    // The row, not the notification: the heads-up first, over it.
    emulator.wait_out_heads_up("term")?;
    emulator.tap_text("term")?;
    emulator.wait_for_tag("TerminalView")?;
    desk.wait_for_sessions("seen", |list| list.iter().any(|s| s.agent.as_ref().is_some_and(|a| a.seen)))?;
    emulator.wait_for_no_notification("android.title=String (term)")?;
    for gate in ["2", "3", "4"] {
        std::fs::write(gates.join(gate), "").map_err(|e| e.to_string())?;
    }
    desk.close();
    daemon.stop()?;
    Ok(())
}
