use std::{path::Path, time::Duration};

use super::pair_fresh;
use crate::mobile::{daemon::Daemon, emulator::Emulator};

/// The terminal on the phone — the screen, typing from both sides
/// with the size following whoever typed last, rotation, the rows of
/// keys from daemon.json changing live, and `cat -v` reading the rows.
pub(crate) fn terminal(emulator: &Emulator, out: &Path, workspace: &Path) -> Result<(), String> {
    let daemon = Daemon::start(workspace, out)?;
    let desk = pair_fresh(emulator, &daemon)?;
    let folder = daemon.folder();
    let term = desk.spawn(&folder, Some("term"))?;
    emulator.wait_for_text("term")?;
    emulator.tap_text("term")?;
    emulator.wait_for_tag("terminal")?;
    // No `voice.enabled` in this daemon's json: no microphone key.
    emulator.wait_for_tag("text-line-key")?;
    if emulator.has_tag("mic")? {
        return Err("the microphone key is there with voice off".into());
    }

    // The phone's showing sets the size; the desk's key takes it back.
    desk.attach(&term)?;
    desk.type_line(&term, "echo hello-from-desk")?;
    emulator.wait_for_text("hello-from-desk")?;
    emulator.tap_tag("terminal")?;
    emulator.type_text("echo hi-from-phone")?;
    emulator.key(66)?;
    emulator.wait_for_text("hi-from-phone")?;
    let phone_size = desk.size_of(&term)?;
    if phone_size == (80, 24) {
        return Err("the phone's key did not take the size".into());
    }
    emulator.screenshot(&out.join("terminal.png"))?;
    desk.type_line(&term, "echo desk-again")?;
    emulator.wait_for_text("desk-again")?;
    desk.wait_for_size(&term, (80, 24))?;
    emulator.type_text("echo phone-again")?;
    emulator.key(66)?;
    emulator.wait_for_text("phone-again")?;
    desk.wait_for_size(&term, phone_size)?;

    // Rotation: a wider showing, and a Resize with it.
    emulator.rotate(true)?;
    desk.wait_until_size(&term, |(cols, _)| cols > phone_size.0)?;
    // The turn animates; the picture is taken once it has settled.
    std::thread::sleep(Duration::from_secs(2));
    emulator.screenshot(&out.join("terminal-landscape.png"))?;
    emulator.rotate(false)?;
    // Portrait again, and the keyboard may be gone with the turn: the
    // width is the phone's, the height whatever the keyboard leaves.
    desk.wait_until_size(&term, |(cols, _)| cols == phone_size.0)?;
    emulator.tap_tag("terminal")?;

    // The rows come from daemon.json, live.
    daemon.set_extra_keys(r#"[["F1", "F2", { "key": "-", "popup": "|" }], ["TAB"]]"#)?;
    emulator.wait_for_text("F1")?;
    daemon.set_extra_keys("")?;
    emulator.wait_for_text("PGUP")?;

    // `cat -v` shows what the rows send: ESC is ^[, ↑ is ^[[A, CTRL+c ends it.
    emulator.type_text("cat -v")?;
    emulator.key(66)?;
    std::thread::sleep(Duration::from_secs(1));
    emulator.tap_text("ESC")?;
    emulator.wait_for_text("^[")?;
    emulator.tap_text("↑")?;
    emulator.wait_for_text("^[[A")?;
    emulator.tap_text("CTRL")?;
    emulator.type_text("c")?;
    emulator.type_text("echo after-cat")?;
    emulator.key(66)?;
    emulator.wait_for_text("after-cat")?;

    // Programs that redraw: a long print and a full-screen one. A swipe
    // down the print shows older rows: the last one leaves the screen.
    emulator.type_text("seq 1 200000")?;
    emulator.key(66)?;
    emulator.wait_for_text("200000")?;
    emulator.swipe_tag("terminal", 600)?;
    emulator.wait_for_no_text("200000")?;
    emulator.screenshot(&out.join("terminal-scrolled.png"))?;
    emulator.type_text("top")?;
    emulator.key(66)?;
    // The second line, from its start: the first is cut at the phone's
    // width, and "load average" fell off it once the uptime grew to days.
    emulator.wait_for_text("Tasks:")?;
    emulator.screenshot(&out.join("terminal-top.png"))?;
    emulator.type_text("q")?;
    std::thread::sleep(Duration::from_secs(1));

    // A program with the mouse: the swipe is its wheel — `cat -v`
    // shows the SGR reports, wheel up is button 64 — a tap its click, and
    // CTRL+c ends it.
    desk.type_line(&term, "printf '\\033[?1000h\\033[?1006h'; cat -v")?;
    std::thread::sleep(Duration::from_secs(1));
    emulator.swipe_tag("terminal", 300)?;
    // As the dump writes `<`.
    emulator.wait_for_text("^[[&lt;64;")?;
    // A tap is its click: the left button, button 0, pressed and
    // let go. The keyboard, up since the first tap, stays as it was.
    emulator.tap_tag("terminal")?;
    emulator.wait_for_text("^[[&lt;0;")?;
    emulator.wait_for_keyboard(true)?;
    emulator.tap_text("CTRL")?;
    emulator.type_text("c")?;
    // The desk types over its own connection: before `^C` is through, the
    // terminal would throw its line away with the rest of the waiting input.
    emulator.wait_for_text("^C")?;
    desk.type_line(&term, "printf '\\033[?1000l'; echo after-cat-v")?;
    emulator.wait_for_text("after-cat-v")?;

    // The text line: one paste, then Enter. The keyboard is open before the
    // switch, stays open through it, and types into the line at once.
    emulator.tap_tag("text-line-key")?;
    emulator.keyboard_stays()?;
    emulator.wait_for_tag("text-line")?;
    emulator.type_text("echo from-the-line")?;
    emulator.key(66)?;
    emulator.wait_for_text("from-the-line")?;

    // A tap on the terminal and the keyboard's key leave the line the one
    // typed into.
    emulator.tap_tag("key-KEYBOARD")?;
    emulator.wait_for_keyboard(false)?;
    emulator.tap_tag("terminal")?;
    emulator.wait_for_keyboard(true)?;
    emulator.tap_tag("key-KEYBOARD")?;
    emulator.wait_for_keyboard(false)?;
    emulator.tap_tag("key-KEYBOARD")?;
    emulator.wait_for_keyboard(true)?;
    emulator.type_text("echo line-again")?;
    emulator.key(66)?;
    emulator.wait_for_text("line-again")?;

    // And back, the keyboard still open: the keys are the terminal's.
    emulator.tap_tag("text-line-key")?;
    emulator.keyboard_stays()?;
    if emulator.has_tag("text-line")? {
        return Err("the text line is still there after its key".into());
    }
    emulator.type_text("echo keys-again")?;
    emulator.key(66)?;
    emulator.wait_for_text("keys-again")?;

    // The keyboard's key hides and brings it for the terminal too.
    emulator.tap_tag("key-KEYBOARD")?;
    emulator.wait_for_keyboard(false)?;
    emulator.tap_tag("key-KEYBOARD")?;
    emulator.wait_for_keyboard(true)?;

    // The shell ends on CTRL+d: the daemon drops the session and
    // the phone is back on the list, with no row for it.
    emulator.tap_text("CTRL")?;
    emulator.type_text("d")?;
    desk.wait_for_sessions("the shell gone", |list| list.is_empty())?;
    emulator.wait_for_tag("sessions")?;
    emulator.screenshot(&out.join("terminal-ended.png"))?;

    desk.close();
    daemon.stop()?;
    Ok(())
}
