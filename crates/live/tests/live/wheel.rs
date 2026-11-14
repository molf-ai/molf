//! The wheel (T7, T9): over a shell it scrolls the history; over a program
//! that turned the mouse on it goes to the program — also in a window that
//! attached after the switch (D107). That window is the case to watch: if it
//! missed the switch it would keep the wheel for itself and scroll nothing on
//! an alternate screen, Claude Code's fullscreen.

use live::{app::App, named, nonce, role};

#[test]
fn wheel() {
    let mut app = App::launch();
    let session = app.front_session();

    // A shell: the wheel moves the viewport up the history.
    app.command("clear; seq 1 300");
    app.wait_screen(session, "the numbers printed", |s| s.lines().any(|l| l.trim() == "300"));
    wheel_up(&app, 5);
    app.wait_screen(session, "the history scrolled back", |s| !s.lines().any(|l| l.trim() == "300"));

    // A program on the alternate screen with the mouse on, the way Claude
    // Code's fullscreen interface is. `cat -v` echoes what reaches it.
    let mark = format!("mouseon{}", nonce());
    let (head, tail) = mark.split_at(5);
    app.command(&format!("printf '\\033[?1049h\\033[?1000h\\033[?1006h%s%s\\n' {head} {tail}; cat -v"));
    app.wait_screen(session, "the program on its screen", |s| s.contains(&mark));

    // The window comes and goes: the new one attaches after the switch.
    app.kill_window();
    app.relaunch();
    app.wait_screen(session, "the program still there", |s| s.contains(&mark));
    app.wait_terminal_line(&mark);

    wheel_up(&app, 1);
    // SGR: button 64 is the wheel up. The line discipline echoes it as `^[[<64;…M`.
    app.wait_screen(session, "the wheel reached the program", |s| s.contains("[<64;"));
}

fn wheel_up(app: &App, notches: u32) {
    let terminal = app.locate(1, &named(role::TERMINAL, "Terminal"));
    app.x.focus(app.main_window());
    app.x.move_to(terminal.x + terminal.width as i32 / 2, terminal.y + terminal.height as i32 / 2);
    app.x.click(4, notches);
}
