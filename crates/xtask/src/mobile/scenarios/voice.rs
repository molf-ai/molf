use std::{path::Path, time::Duration};

use super::pair_fresh;
use crate::mobile::{daemon::Daemon, emulator::Emulator};

/// MB-6: the recording from a file in place of the microphone, the
/// daemon's real speech service, and the sentence in the terminal. Without
/// `GEMINI_API_KEY` in the environment the scenario says so and passes, as
/// the desktop's live voice test does: a request spends the owner's quota.
pub(crate) fn voice(emulator: &Emulator, out: &Path, workspace: &Path) -> Result<(), String> {
    let Ok(key) = std::env::var("GEMINI_API_KEY") else {
        eprintln!("==> voice: skipped, GEMINI_API_KEY is not set");
        return Ok(());
    };
    let daemon = Daemon::start_with(workspace, out, vec![("GEMINI_API_KEY".to_string(), key)])?;
    // On after the start (V8): the phone hears of it live, below.
    daemon.set_voice(true)?;
    let desk = pair_fresh(emulator, &daemon)?;
    // The fixture where the debug recorder looks, through the app's own user.
    let fixture = workspace.join("crates/live/fixtures/birch-canoe.raw");
    emulator.adb(&["push", &fixture.to_string_lossy(), "/data/local/tmp/dictation.raw"])?;
    emulator.adb(&["shell", "run-as molf.app sh -c 'cp /data/local/tmp/dictation.raw files/dictation.raw'"])?;

    let folder = daemon.folder();
    let term = desk.spawn(&folder, Some("dictate"))?;
    emulator.wait_for_text("dictate")?;
    emulator.tap_text("dictate")?;
    emulator.wait_for_tag("TerminalView")?;
    emulator.tap_tag("mic")?;
    emulator.wait_for_tag("recording")?;
    std::thread::sleep(Duration::from_secs(4));
    emulator.screenshot(&out.join("voice-recording.png"))?;
    emulator.tap_tag("mic")?;
    emulator.wait_for_text("Transcribing…").ok();
    emulator.wait_for_text_within("birch canoe", Duration::from_secs(90))?;
    emulator.screenshot(&out.join("voice-done.png"))?;
    let _ = term;
    desk.close();
    daemon.stop()?;
    Ok(())
}
