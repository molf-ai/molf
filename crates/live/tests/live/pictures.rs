//! Pictures in a terminal (T16, D363), everything assembled: a program in
//! a real pty draws by the kitty graphics protocol, the daemon tells where
//! the pictures stand, and the window — which named its real cell when it
//! attached — fetches and paints them.
//!
//! What is asserted is what the protocol says: the placements, in the cell
//! of the window. What the window painted is kept as a picture of the
//! display beside the build, `live-out/pictures/drawn.png` — evidence for
//! whoever looks, as every screenshot of this layer is.

use live::{SOON, app::App, nonce, wait_until};

/// One pixel of RGBA, base64 as the protocol carries it.
const RED: &str = "/wAA/w==";
/// A dark green at half its alpha (0, 128, 0, 128). On a white ground it
/// is (127, 191, 127) if the alpha is straight, as kitty sends it and GPUI
/// is taken to read it, and (127, 255, 127) if GPUI took the colours for
/// premultiplied.
const HALF_GREEN: &str = "AIAAgA==";
const BLUE: &str = "AAD//w==";

#[test]
fn pictures() {
    let app = App::launch();
    let session = app.front_session();
    let draws = |pixel: &str, more: &str| format!("\\033_Ga=T,f=32,s=1,v=1,c=10,r=4,q=2{more};{pixel}\\033\\\\");
    let mark = format!("p-{}", nonce());
    // Red, then half-clear green beside it, then blue under the text that
    // follows it (`z=-1`, and `C=1` leaves the cursor where it was).
    app.command(&format!(
        "clear; printf '{}{}{}under-the-text\\n\\n\\n\\n{mark}\\n'",
        draws(RED, ""),
        draws(HALF_GREEN, ""),
        draws(BLUE, ",z=-1,C=1"),
    ));
    app.wait_screen(session, "the pictures drawn", |screen| screen.lines().any(|line| line.trim() == mark));

    let placed = wait_until("three pictures on the screen", SOON, || {
        app.observer().pictures(session).filter(|pictures| pictures.len() == 3)
    });
    // Below the text first; then the two over it, in the order drawn.
    assert_eq!(placed[0].z, -1);
    assert_eq!(placed.iter().map(|picture| picture.col).collect::<Vec<_>>(), [20, 0, 10]);
    for picture in &placed {
        assert_eq!((picture.cols, picture.rows), (10, 4));
        // The window said what a cell of it measures, and the daemon
        // counted in that: not the eight by sixteen of a terminal nobody
        // shows.
        let cell = picture.cell;
        assert_eq!(picture.size, (10 * u32::from(cell.0), 4 * u32::from(cell.1)));
        assert_ne!((cell.0, cell.1), (8, 16), "the window's own cell");
    }

    // Time for the window to have fetched and painted: nothing it shows
    // says so to anything but an eye.
    std::thread::sleep(std::time::Duration::from_secs(1));
    let out = live::app::target_dir().join("live-out").join("pictures");
    std::fs::create_dir_all(&out).expect("the target directory is writable");
    assert!(app.x.screenshot(&out.join("drawn.png")), "no picture of the display");
}
