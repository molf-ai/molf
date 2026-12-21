//! Pictures in a terminal, everything assembled: a program in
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
/// 100 by 80 pixels of orange, a PNG.
const ORANGE: &str = "iVBORw0KGgoAAAANSUhEUgAAAGQAAABQCAIAAABga0e4AAAAeUlEQVR42u3QMQ0AAAgDsEnHObMAf5MqaHbCkQJZsmTJkoUCWbJkyZKFAlmyZMmShQJZsmTJkoUCWbJkyZKFAlmyZMmShQJZsmTJkoUCWbJkyZKFAlmyZMmShQJZsmTJkoUCWbJkyZKFAlmyZMmShQJZsmTJkoWChwKk58NzpbcwugAAAABJRU5ErkJggg==";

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

/// A picture as Claude Code draws it: sent without a place, then stood
/// where the program prints placeholder cells in its colour. Claude Code
/// does so at all only when the environment says it may.
#[test]
fn pictures_by_placeholders() {
    let app = App::launch();
    let session = app.front_session();
    let mark = format!("u-{}", nonce());
    // U+10EEEE, and on the first of a row the diacritic of its number; the
    // rest of the row counts on from there.
    let rows: String = ["\\314\\205", "\\314\\215", "\\314\\216", "\\314\\220"]
        .map(|number| {
            let cell = "\\364\\216\\273\\256";
            format!("  \\033[38;5;9m{cell}{number}{}\\033[m|\\n", cell.repeat(9))
        })
        .concat();
    // Too long to type.
    let script = app.root().join("picture.sh");
    let text = format!(
        "printf '\\033_Ga=T,U=1,f=100,i=9,c=10,r=4,q=2;{ORANGE}\\033\\\\{rows}{mark}-%s\\n' $CLAUDE_CODE_FORCE_TERMINAL_IMAGES"
    );
    std::fs::write(&script, text).expect("the test's own folder is writable");
    app.command(&format!("clear; sh {}", script.display()));
    let mark = format!("{mark}-1");
    app.wait_screen(session, "the picture drawn", |screen| screen.lines().any(|line| line.trim() == mark));

    let placed = wait_until("one whole picture on the screen", SOON, || {
        app.observer().pictures(session).filter(|pictures| pictures.len() == 1)
    });
    // On the ten cells by four after the indent, or centred in them.
    assert_eq!(placed[0].z, -1);
    assert!((2..12).contains(&placed[0].col), "column {}", placed[0].col);
    let (cell, size) = (placed[0].cell, placed[0].size);
    let (box_width, box_height) = (10 * u32::from(cell.0), 4 * u32::from(cell.1));
    assert!(size.0 <= box_width + 1 && size.1 <= box_height + 1, "{size:?} in {box_width}x{box_height}");
    assert!(size.0 + 1 >= box_width || size.1 + 1 >= box_height, "{size:?} fills {box_width}x{box_height}");
    let screen = app.screen(session).unwrap_or_default();
    assert!(!screen.contains('\u{10eeee}'), "placeholders among the text:\n{screen}");

    std::thread::sleep(std::time::Duration::from_secs(1));
    let out = live::app::target_dir().join("live-out").join("pictures");
    std::fs::create_dir_all(&out).expect("the target directory is writable");
    assert!(app.x.screenshot(&out.join("placeholders.png")), "no picture of the display");
}

/// A picture opens like a link: `ctrl`+click on it lays the viewer
/// over the window though the program has the mouse, and the program hears
/// nothing of the click; `Escape` closes it. The same click beside the
/// picture is the program's.
#[test]
fn pictures_open() {
    use live::{named, role};

    let app = App::launch();
    let session = app.front_session();
    let mark = format!("v-{}", nonce());
    // Ten cells by four of red at the top left; then the program takes
    // the mouse, and the terminal echoes whatever it is sent of it.
    app.command(&format!(
        "clear; printf '\\033_Ga=T,f=32,s=1,v=1,c=10,r=4,q=2;{RED}\\033\\\\\\n{mark}\\n\\033[?1000h\\033[?1006h'; cat -v"
    ));
    app.wait_screen(session, "the picture drawn", |screen| screen.lines().any(|line| line.trim() == mark));
    let placed = wait_until("a picture on the screen", SOON, || {
        app.observer().pictures(session).filter(|pictures| pictures.len() == 1)
    });
    assert_eq!((placed[0].col, placed[0].cols, placed[0].rows), (0, 10, 4));
    // Only a picture that is here opens, and nothing says when it came.
    std::thread::sleep(std::time::Duration::from_secs(1));

    let info = app.observer().session(session).unwrap();
    let terminal = app.locate(1, &named(role::TERMINAL, "Terminal"));
    let cell = (terminal.width as i32 / info.cols as i32, terminal.height as i32 / info.rows as i32);
    let ctrl_click = |col: i32, row: i32| {
        app.x.focus(app.main_window());
        app.x.move_to(terminal.x + cell.0 * col + cell.0 / 2, terminal.y + cell.1 * row + cell.1 / 2);
        app.x.key_down("ctrl");
        app.x.click(1, 1);
        app.x.key_up("ctrl");
    };
    let viewer = named(role::IMAGE, "Picture");
    let out = live::app::target_dir().join("live-out").join("pictures");
    std::fs::create_dir_all(&out).expect("the target directory is writable");

    // After `clear` the picture stands on the first four rows.
    ctrl_click(5, 2);
    app.wait_for(&viewer, SOON);
    assert!(app.x.screenshot(&out.join("opened.png")), "no picture of the display");
    app.key("Escape");
    wait_until("the viewer closed", SOON, || app.all(&viewer).is_empty().then_some(()));
    let screen = app.screen(session).unwrap_or_default();
    assert!(!screen.contains("[<"), "the program heard of the click that opened the picture:\n{screen}");

    // Beside the picture the same click is the program's.
    ctrl_click(40, 2);
    app.wait_screen(session, "the click beside the picture, at the program", |screen| screen.contains("[<"));
    assert!(app.all(&viewer).is_empty());
}
