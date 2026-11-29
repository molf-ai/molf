use std::{path::Path, time::Duration, time::Instant};

use super::pair_fresh;
use crate::mobile::{daemon::Daemon, emulator::Emulator};

/// A colour no theme has: what the middle of the picture must be.
const MAGENTA: (u8, u8, u8) = (255, 0, 255);

/// The minimal encoder a scenario needs.
fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() { ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// Waits until the pixel in the middle of the cell (`col`, `row`) of the
/// terminal is — or, `not`, is no longer — the picture's colour.
fn wait_for_colour(emulator: &Emulator, col: usize, row: usize, there: bool) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut last = (0, 0, 0);
    while Instant::now() < deadline {
        let (x, y) = emulator.terminal()?.cell(col, row);
        last = emulator.pixel(x, y)?;
        if (last == MAGENTA) == there {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Err(format!("the cell {col},{row} stayed {last:?} (the picture there: expected {there})"))
}

/// MB-15, MB-16: a picture a program draws by kitty's protocol is on the
/// phone's screen, on the cells the program put it on; a tap opens it in
/// the viewer and Back returns; the program is told the phone's own cell;
/// and the switch in Settings takes the pictures off this phone.
pub(crate) fn pictures(emulator: &Emulator, out: &Path, workspace: &Path) -> Result<(), String> {
    let daemon = Daemon::start(workspace, out)?;
    let desk = pair_fresh(emulator, &daemon)?;
    let folder = daemon.folder();
    let term = desk.spawn(&folder, Some("pictures"))?;
    emulator.wait_for_text("pictures")?;
    emulator.tap_text("pictures")?;
    emulator.wait_for_tag("TerminalView")?;
    // The phone types: the session's size and cell are its own from here.
    emulator.tap_tag("TerminalView")?;
    emulator.type_text("clear")?;
    emulator.key(66)?;
    std::thread::sleep(Duration::from_secs(1));

    // Four pixels of one colour over ten cells by four, from the top left
    // corner. Typed by the desk, which shows nothing here and so changes
    // neither the size nor the cell: `adb` types too slowly for a picture.
    let pixels: Vec<u8> = [MAGENTA.0, MAGENTA.1, MAGENTA.2, 255].repeat(4);
    let draw = format!(
        "clear; printf '\\033_Ga=T,f=32,s=2,v=2,i=1,c=10,r=4,q=2;{}\\033\\\\'; echo; echo drawn",
        base64(&pixels)
    );
    desk.type_line(&term, &draw)?;
    emulator.wait_for_text("drawn")?;
    wait_for_colour(emulator, 5, 2, true)?;
    wait_for_colour(emulator, 0, 0, true)?;
    wait_for_colour(emulator, 9, 3, true)?;
    // Beside it and below it the terminal is as it was.
    wait_for_colour(emulator, 12, 2, false)?;
    wait_for_colour(emulator, 5, 5, false)?;
    emulator.screenshot(&out.join("pictures.png"))?;

    // A tap on the picture opens it in the viewer (MB16), whole and in
    // the middle of the screen; one Back — the viewer is a window of its
    // own, and the keyboard is not up under it — returns to the terminal
    // as it was.
    let (x, y) = emulator.terminal()?.cell(5, 2);
    emulator.adb(&["shell", "input", "tap", &x.to_string(), &y.to_string()])?;
    let (x, y) = emulator.find("picture-viewer", true)?;
    let deadline = Instant::now() + Duration::from_secs(30);
    while emulator.pixel(x, y)? != MAGENTA {
        if Instant::now() > deadline {
            return Err("the viewer did not draw the picture in its middle".into());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    emulator.screenshot(&out.join("pictures-viewer.png"))?;
    emulator.key(4)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while emulator.has_tag("picture-viewer")? && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(500));
    }
    if emulator.has_tag("picture-viewer")? || !emulator.has_tag("TerminalView")? {
        return Err("Back did not return from the viewer to the terminal".into());
    }
    wait_for_colour(emulator, 5, 2, true)?;

    // Off in Settings: the same screen without its picture, its copy let
    // go; on again, it is asked of the daemon anew and is back.
    for shown in [false, true] {
        emulator.back_until("sessions")?;
        emulator.tap_tag("home-more")?;
        // The menu is a window of its own, where test tags do not reach
        // uiautomator: its one item is found by its word.
        emulator.tap_text_in_any_window("Settings")?;
        emulator.tap_tag("show-images")?;
        emulator.back_until("sessions")?;
        emulator.tap_text("pictures")?;
        emulator.wait_for_tag("TerminalView")?;
        emulator.wait_for_text("drawn")?;
        wait_for_colour(emulator, 5, 2, shown)?;
    }
    emulator.screenshot(&out.join("pictures-again.png"))?;

    // What a program hears a cell measures is the phone's cell (T3a,
    // D364): asked by CSI 16 t, the answer is echoed by the terminal's
    // line discipline while nothing reads it.
    let (width, height) = emulator.terminal()?.cell_size();
    emulator.tap_tag("TerminalView")?;
    emulator.type_text("clear")?;
    emulator.key(66)?;
    desk.type_line(&term, "sh -c \"while read line; do printf '\\033[16t'; done\"")?;
    std::thread::sleep(Duration::from_secs(1));
    desk.type_line(&term, "ask")?;
    emulator.wait_for_text(&format!("^[[6;{};{}t", height.round() as u32, width.round() as u32))?;

    desk.close();
    daemon.stop()?;
    Ok(())
}
