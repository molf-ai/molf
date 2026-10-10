//! The terminal and the X selections (T6): a double click selects a word
//! and owns PRIMARY, `ctrl-shift-c` puts it on the clipboard, `ctrl-shift-v`
//! pastes the clipboard, a middle click pastes PRIMARY; a program copies to
//! either with OSC 52 (T5). Layer 2 has no X server and no second program to
//! read a selection back.

use live::{SOON, app::App, named, nonce, role, wait_until};

#[test]
fn clipboard() {
    let app = App::launch();
    let session = app.front_session();
    let tail = nonce();
    let word = format!("molfselect{tail}");

    // The word alone on the first row, and `cat` to echo whatever is pasted.
    // Split in the command line, so only the output has it whole.
    app.command(&format!("clear; printf 'molfselect%s' {tail}; cat"));
    app.wait_screen(session, "the word on the first row", |s| s.lines().next().is_some_and(|l| l.starts_with(&word)));

    // A double click on the word's third cell.
    let info = app.observer().session(session).unwrap();
    let terminal = app.locate(1, &named(role::TERMINAL, "Terminal"));
    let cell = (terminal.width as i32 / info.cols as i32, terminal.height as i32 / info.rows as i32);
    app.x.focus(app.main_window());
    app.x.move_to(terminal.x + cell.0 * 3 + cell.0 / 2, terminal.y + cell.1 / 2);
    app.x.click(1, 2);
    wait_until("the word in PRIMARY", SOON, || (app.x.selection("primary") == word).then_some(()));

    app.key("ctrl+shift+c");
    wait_until("the word on the clipboard", SOON, || (app.x.selection("clipboard") == word).then_some(()));

    // The clipboard, pasted.
    let pasted = format!("pasted{}", nonce());
    app.x.set_selection("clipboard", &pasted);
    app.key("ctrl+shift+v");
    app.wait_screen(session, "the clipboard pasted", |s| s.contains(&pasted));

    // PRIMARY, pasted with the middle button.
    let middle = format!("middle{}", nonce());
    app.x.set_selection("primary", &middle);
    app.x.move_to(terminal.x + terminal.width as i32 / 2, terminal.y + terminal.height as i32 / 2);
    app.x.click(2, 1);
    app.wait_screen(session, "PRIMARY pasted", |s| s.contains(&middle));

    // A program copies, the way opencode and tmux do: base64 in OSC 52,
    // `c` for the clipboard and `p` for PRIMARY.
    app.key("ctrl+c");
    let copied = format!("copied{}", nonce());
    let picked = format!("picked{}", nonce());
    app.command(&format!(
        "printf '\\033]52;c;%s\\007\\033]52;p;%s\\007' \"$(printf {copied} | base64)\" \"$(printf {picked} | base64)\""
    ));
    wait_until("the program's copy on the clipboard", SOON, || (app.x.selection("clipboard") == copied).then_some(()));
    wait_until("the program's copy in PRIMARY", SOON, || (app.x.selection("primary") == picked).then_some(()));
}
