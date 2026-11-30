use std::{path::Path, time::Duration};

use super::pair_fresh;
use crate::mobile::{daemon::Daemon, emulator::Emulator};

/// Selection on the phone: a long press takes a word and, held, grows by words
/// over a line the terminal wrapped; Copy puts the line whole in the
/// clipboard and Paste brings it back — `wc` counts what arrived. A handle
/// held at the top edge scrolls the history on until it is let go.
pub(crate) fn select(emulator: &Emulator, out: &Path, workspace: &Path) -> Result<(), String> {
    let daemon = Daemon::start(workspace, out)?;
    let desk = pair_fresh(emulator, &daemon)?;
    let term = desk.spawn(&daemon.folder(), Some("term"))?;
    emulator.wait_for_text("term")?;
    emulator.tap_text("term")?;
    emulator.wait_for_tag("TerminalView")?;
    emulator.tap_tag("TerminalView")?;
    emulator.type_text("clear")?;
    emulator.key(66)?;
    let (cols, _) = desk.wait_until_size(&term, |(cols, _)| cols != 80)?;

    // Wider than the screen by eleven: one line on two rows. Typed through
    // `adb shell input`, whose shell on the device reads quotes, pipes and
    // `<`: nothing here needs them unescaped.
    let width = usize::from(cols);
    emulator.type_text(&format!("seq -f first-%0{width}g-last 7 7"))?;
    emulator.key(66)?;
    emulator.wait_for_text("first-000")?;
    let screen = emulator.terminal()?;
    let (row, col) = screen.find("first-000").ok_or("the line is not on screen")?;
    let total = 6 + width + 5;
    // Away from the left edge: there a finger that moves at once is the
    // system's back gesture, and `input motionevent` gives every event a
    // new time of its own, so the long press never looks held to it.
    let (x, y) = screen.cell(col + 8, row);
    let (x2, y2) = screen.cell(total - width - 1, row + 1);
    emulator.motion("DOWN", x, y)?;
    std::thread::sleep(Duration::from_millis(1000));
    for step in 1..=6 {
        emulator.motion("MOVE", x + (x2 - x) * step / 6, y + (y2 - y) * step / 6)?;
        std::thread::sleep(Duration::from_millis(120));
    }
    emulator.screenshot(&out.join("select-growing.png"))?;
    emulator.motion("UP", x2, y2)?;
    if let Ok(log) = emulator.adb_output(&["logcat", "-d", "-v", "time"]) {
        let _ = std::fs::write(out.join("select-logcat.txt"), log);
    }
    emulator.screenshot(&out.join("select-line.png"))?;
    emulator.tap_text_in_any_window("Copy")?;

    // Pasted back from the menu, over a blank cell below: the line comes
    // back whole — no break where the terminal wrapped it.
    emulator.type_text("echo -n ")?;
    let (bx, by) = screen.cell(width / 2, screen.rows - 2);
    emulator.paste_at(bx, by)?;
    emulator.type_text(" \\| wc -c")?;
    emulator.key(66)?;
    emulator.wait_for_terminal_line(&total.to_string())?;

    // History: a handle held at the top edge carries the selection up
    // through rows the phone never held.
    // After punctuation, so that the word starts off the left edge, where
    // its handle leans the usual way.
    emulator.type_text("clear\\; seq -f ::::::n%g 1 300")?;
    emulator.key(66)?;
    emulator.wait_for_text("n300")?;
    let screen = emulator.terminal()?;
    let (row, col) = screen.find("n300").ok_or("n300 is not on screen")?;
    let (x, y) = screen.cell(col + 1, row);
    emulator.long_press(x, y)?;
    // The start handle hangs under the start of the word, leaning left.
    let (hx, hy) = screen.handle(col, row, false);
    std::thread::sleep(Duration::from_millis(500));
    emulator.motion("DOWN", hx, hy)?;
    for step in 1..=8 {
        emulator.motion("MOVE", hx, hy - (hy - screen.top) * step / 8)?;
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(2500));
    emulator.screenshot(&out.join("select-edge.png"))?;
    if let Ok(log) = emulator.adb_output(&["logcat", "-d", "-v", "time"]) {
        let _ = std::fs::write(out.join("select-logcat.txt"), log);
    }
    emulator.motion("UP", hx, screen.top)?;
    emulator.tap_text_in_any_window("Copy")?;
    emulator.type_text("wc -l \\<\\<E")?;
    emulator.key(66)?;
    let (bx, by) = screen.cell(width / 2, screen.rows - 1);
    emulator.paste_at(bx, by)?;
    // The paste reaches the shell through the core after the clipboard is
    // read; Enter typed before it ends the heredoc's line too early.
    emulator.wait_for_last_line("::::::n300")?;
    emulator.key(66)?;
    emulator.type_text("E")?;
    emulator.key(66)?;
    let counted = emulator.terminal_number_after("E")?;
    if counted < screen.rows * 2 {
        return Err(format!("the edge scrolled only {counted} rows"));
    }

    desk.close();
    daemon.stop()?;
    Ok(())
}
