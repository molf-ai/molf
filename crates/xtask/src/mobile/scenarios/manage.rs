use std::{path::Path, time::Duration};

use super::pair_fresh;
use crate::mobile::{daemon::Daemon, emulator::Emulator};

/// MB-4: a session started on the phone shows up in the window; rename,
/// pin and reset name from the actions sheet; Stop asks when an agent
/// lives in the session — the stand-in `claude` of the live tests — and
/// goes without a question otherwise.
pub(crate) fn manage(emulator: &Emulator, out: &Path, workspace: &Path) -> Result<(), String> {
    let fake_bin = workspace.join("crates/live/fixtures/fake-bin");
    let path = format!("{}:{}", fake_bin.display(), std::env::var("PATH").unwrap_or_default());
    let gates = out.join(format!("gates-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&gates);
    std::fs::create_dir_all(&gates).map_err(|e| e.to_string())?;
    let env = vec![("PATH".to_string(), path), ("FAKE_AGENT_GATE".to_string(), gates.to_string_lossy().into_owned())];
    let daemon = Daemon::start_with(workspace, out, env)?;
    let desk = pair_fresh(emulator, &daemon)?;

    // "+" on the phone: a shell in the daemon's home, open at once.
    emulator.tap_tag("new-session")?;
    let sessions = desk.wait_for_sessions("one session from the phone", |list| list.len() == 1)?;
    let home = std::fs::canonicalize(std::env::var("HOME").map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    if sessions[0].cwd.as_path() != home {
        return Err(format!("the new session is in {:?}, not in the home", sessions[0].cwd.display()));
    }
    emulator.wait_for_tag("TerminalView")?;
    let name = sessions[0].name.clone();
    emulator.key(4)?; // back
    emulator.wait_for_text(&name)?;

    // Rename from the row's ⋮: the field holds the name; typing appends.
    emulator.tap_row_menu(&name)?;
    emulator.wait_for_tag("action-rename")?;
    emulator.screenshot(&out.join("session-actions.png"))?;
    emulator.tap_tag("action-rename")?;
    emulator.tap_tag("rename-field")?;
    emulator.key(123)?; // move to the end
    emulator.type_text("-renamed")?;
    emulator.tap_tag("rename-ok")?;
    let renamed = format!("{name}-renamed");
    desk.wait_for_sessions("the phone's name", |list| {
        list.iter().any(|s| s.user_name.as_deref() == Some(renamed.as_str()))
    })?;
    emulator.wait_for_text(&renamed)?;

    // Pin, then the automatic name back.
    emulator.tap_row_menu(&renamed)?;
    emulator.tap_tag("action-pin")?;
    desk.wait_for_sessions("pinned", |list| list[0].pinned)?;
    emulator.wait_for_text("Pinned")?;
    emulator.tap_row_menu(&renamed)?;
    emulator.tap_tag("action-reset-name")?;
    desk.wait_for_sessions("the automatic name", |list| list[0].user_name.is_none())?;
    emulator.wait_for_text(&name)?;

    // An agent in the session: Stop asks, Cancel keeps, Stop ends.
    let session = desk.sessions()?.remove(0);
    desk.type_line(&session, "claude")?;
    desk.wait_for_sessions("the agent at work", |list| list.iter().any(|s| s.agent.is_some()))?;
    emulator.wait_for_text("fix the tests")?;
    emulator.tap_row_menu("fix the tests")?;
    emulator.tap_tag("action-stop")?;
    emulator.wait_for_tag("stop-cancel")?;
    emulator.screenshot(&out.join("stop-question.png"))?;
    emulator.tap_tag("stop-cancel")?;
    std::thread::sleep(Duration::from_secs(1));
    if desk.sessions()?.len() != 1 {
        return Err("Cancel ended the session".into());
    }
    emulator.tap_row_menu("fix the tests")?;
    emulator.tap_tag("action-stop")?;
    emulator.tap_tag("stop-ok")?;
    desk.wait_for_sessions("the session gone", |list| list.is_empty())?;
    emulator.wait_for_text("No sessions")?;

    // A shell without an agent goes without a question.
    emulator.tap_tag("new-session")?;
    let plain = desk.wait_for_sessions("a second session", |list| list.len() == 1)?.remove(0);
    emulator.wait_for_tag("TerminalView")?;
    emulator.tap_tag("session-actions")?;
    emulator.tap_tag("action-stop")?;
    desk.wait_for_sessions("the shell gone", |list| list.is_empty())?;
    let _ = plain;

    // Two shells with names of their own — two rows called after the same
    // home folder are one row to a finder — and the first, pinned, is
    // held and carried below the second: it lands last, and loose (S3,
    // D115, D149).
    let first = desk.spawn(&daemon.folder(), Some("alpha"))?;
    let second = desk.spawn(&daemon.folder(), Some("beta"))?;
    emulator.wait_for_text("beta")?;
    emulator.tap_row_menu("alpha")?;
    emulator.tap_tag("action-pin")?;
    desk.wait_for_sessions("alpha pinned", |list| list[0].id == first.id && list[0].pinned)?;
    emulator.wait_for_text("Pinned")?;
    emulator.drag_row("alpha", "beta", &out.join("session-held.png"))?;
    // The daemon keeps the flag, in creation order (D233); where the row
    // stands is the phone's, read off its screen.
    desk.wait_for_sessions("the first loose", |list| {
        list.len() == 2 && list.iter().any(|s| s.id == first.id && !s.pinned)
    })?;
    emulator.wait_for_no_text("Pinned")?;
    let (_, above) = emulator.find("beta", false)?;
    let (_, below) = emulator.find("alpha", false)?;
    if below <= above {
        return Err(format!("the first is not below the second on the phone: {below} vs {above}"));
    }
    let _ = &second;
    emulator.screenshot(&out.join("sessions-reordered.png"))?;
    // The row let go opened nothing.
    if emulator.has_tag("TerminalView")? {
        return Err("the dropped row opened its session".into());
    }

    desk.close();
    daemon.stop()?;
    Ok(())
}
