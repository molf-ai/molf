//! A window on another machine, its connection carried by `molf-server
//! proxy` (spec/remote.md RM6; D206): beside this machine's window it is
//! neither the seat's holder nor its observer — it types and sizes like a
//! phone, and a program's copy goes to the machine that typed.
mod common;
use common::*;
use molf_client::ScreenReplica;
use molf_proto::*;

fn size(daemon: &Daemon, session: SessionId) -> (u16, u16) {
    let info = daemon.hub.sessions().into_iter().find(|s| s.id == session).unwrap();
    (info.cols, info.rows)
}

fn attach(peer: &Peer, session: SessionId, cols: u16, rows: u16) -> ScreenReplica {
    let call = Call::Attach { session, cols, rows, interval_ms: None, observer: false, overscan: 0, cell: None };
    let CallResult::Screen { screen } = peer.call(call) else { panic!("attach") };
    let mut replica = ScreenReplica::default();
    replica.apply(&screen).unwrap();
    replica
}

fn key(peer: &Peer, session: &SessionInfo, action: KeyAction) {
    peer.client.input(
        session.id,
        session.incarnation,
        InputEvent::Key(KeyInput { key: "a".into(), mods: 0, text: Some("a".into()), action }),
    );
}

#[test]
fn two_windows_on_one_daemon_both_type_and_the_size_follows_the_last() {
    let daemon = start();
    let here = connect(&daemon);
    here.ok(Call::RegisterGui);
    let afar = connect_afar(&daemon);
    let session = here.spawn_program(&common::tmp(), Some(common::sh()), &[]);
    let mut near = attach(&here, session.id, 80, 24);
    let mut far = attach(&afar, session.id, 100, 30);
    // Attaching is showing, and showing takes the size (DM8), as a phone's does.
    assert!(until(|| size(&daemon, session.id) == (100, 30)), "the window afar is not an observer");

    here.type_line(&session, "echo from-here");
    assert!(until(|| size(&daemon, session.id) == (80, 24)));
    assert!(here.wait_for_text(session.id, &mut near, "from-here"));
    afar.type_line(&session, "echo from-afar");
    assert!(until(|| size(&daemon, session.id) == (100, 30)));
    assert!(afar.wait_for_text(session.id, &mut far, "from-afar"), "input from afar was refused");

    // Its own resize is honoured, as an interactive showing's is.
    afar.ok(Call::Resize { session: session.id, cols: 90, rows: 28, overscan: 0, cell: None });
    assert!(until(|| size(&daemon, session.id) == (90, 28)));
}

/// D363: the cell of a showing goes where its size goes. A program that
/// asks the terminal for it (`CSI 16 t`) hears the cell of whoever typed
/// last and named one; the answer comes back through the pty, which
/// echoes it — `^[` for the escape — onto the screen. A showing that names
/// no cell takes the grid and leaves the cell: the pictures on the screen
/// were sized in it, and a phone typing a line must not resize them for
/// the window beside it.
#[test]
fn the_cell_follows_whoever_typed_last() {
    let daemon = start();
    let here = connect(&daemon);
    here.ok(Call::RegisterGui);
    let afar = connect_afar(&daemon);
    let script = "while read line; do printf '\\033[16t'; done";
    let session = here.spawn_program(&common::tmp(), Some(common::sh()), &["-c", script]);
    let showing = |peer: &Peer, cell| {
        let call = Call::Attach {
            session: session.id,
            cols: 80,
            rows: 24,
            interval_ms: None,
            observer: false,
            overscan: 0,
            cell,
        };
        let CallResult::Screen { screen } = peer.call(call) else { panic!("attach") };
        let mut replica = ScreenReplica::default();
        replica.apply(&screen).unwrap();
        replica
    };
    // Nobody has named a cell yet: the nominal one.
    let mut far = showing(&afar, None);
    afar.type_line(&session, "");
    assert!(afar.wait_for_text(session.id, &mut far, "^[[6;16;8t"), "{}", text_of(&far));

    let mut near = showing(&here, Some(CellPixels(9, 19)));
    here.type_line(&session, "");
    assert!(here.wait_for_text(session.id, &mut near, "^[[6;19;9t"), "{}", text_of(&near));

    // The one without a cell types, at another grid: the pty takes its
    // grid, and the cell stays the window's.
    afar.ok(Call::Resize { session: session.id, cols: 100, rows: 30, overscan: 0, cell: None });
    afar.type_line(&session, "");
    assert!(until(|| size(&daemon, session.id) == (100, 30)));
    let heard = |far: &ScreenReplica, cell: &str| text_of(far).matches(cell).count();
    assert!(
        until(|| {
            afar.settle(session.id, &mut far);
            heard(&far, "^[[6;19;9t") == 2
        }),
        "the window's cell once more: {}",
        text_of(&far)
    );
    assert_eq!(heard(&far, "^[[6;16;8t"), 1, "and the nominal one never again: {}", text_of(&far));
    here.type_line(&session, "");
    assert!(until(|| size(&daemon, session.id) == (80, 24)));

    // The window moved to a display of another density: the same grid, a
    // new cell, and no key needed for it — a resize is the showing's own.
    here.ok(Call::Resize { session: session.id, cols: 80, rows: 24, overscan: 0, cell: Some(CellPixels(18, 38)) });
    here.type_line(&session, "");
    assert!(here.wait_for_text(session.id, &mut near, "^[[6;38;18t"), "{}", text_of(&near));
}

#[test]
fn a_window_afar_never_takes_the_seat() {
    let daemon = start();
    let afar = connect_afar(&daemon);
    assert_eq!(afar.error(Call::RegisterGui).reason(), Some(RefusedReason::LocalOnly));
    // The seat stays free for this machine's window.
    let here = connect(&daemon);
    here.ok(Call::RegisterGui);
}

#[test]
fn focus_and_a_released_key_do_not_take_the_size() {
    let daemon = start();
    let here = connect(&daemon);
    here.ok(Call::RegisterGui);
    let afar = connect_afar(&daemon);
    let session = here.spawn_program(&common::tmp(), Some(common::sh()), &[]);
    attach(&afar, session.id, 100, 30);
    attach(&here, session.id, 80, 24);
    assert!(until(|| size(&daemon, session.id) == (80, 24)));

    afar.client.input(session.id, session.incarnation, InputEvent::Focus { focused: true });
    key(&afar, &session, KeyAction::Release);
    // A marker from here, so that the two events above are behind us.
    here.type_line(&session, "echo marker");
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(size(&daemon, session.id), (80, 24), "a glance at the other window moved the pty");

    key(&afar, &session, KeyAction::Press);
    assert!(until(|| size(&daemon, session.id) == (100, 30)), "a key did take it");
}

#[test]
fn when_the_last_typist_leaves_the_size_stays() {
    let daemon = start();
    let here = connect(&daemon);
    here.ok(Call::RegisterGui);
    let session = here.spawn_program(&common::tmp(), Some(common::sh()), &[]);
    attach(&here, session.id, 80, 24);
    {
        let afar = connect_afar(&daemon);
        attach(&afar, session.id, 100, 30);
        afar.type_line(&session, "echo afar");
        assert!(until(|| size(&daemon, session.id) == (100, 30)));
        afar.client.close(std::time::Duration::from_millis(500));
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
    // No jump back to the window that is left: every change of width leaves
    // a copy of an agent's frame in the history (research/remote-ssh §4).
    assert_eq!(size(&daemon, session.id), (100, 30));
}

#[test]
fn a_size_too_small_to_draw_in_is_raised() {
    let daemon = start();
    let here = connect(&daemon);
    let session = here.spawn_program(&common::tmp(), Some(common::sh()), &[]);
    attach(&here, session.id, 145, 1);
    assert!(until(|| size(&daemon, session.id) == (145, 4)), "one row: an agent's TUI redraws a single line");
    here.ok(Call::Resize { session: session.id, cols: 3, rows: 2, overscan: 0, cell: None });
    assert!(until(|| size(&daemon, session.id) == (20, 4)));
}

/// OSC 52 goes to the machine of whoever typed last: a copy made by typing
/// from afar lands in the far machine's buffer, not in the one of a desk
/// nobody sits at (herdr, research/remote-ssh §4).
#[test]
fn a_copy_goes_to_the_window_that_typed_last() {
    let daemon = start();
    let here = connect(&daemon);
    here.ok(Call::RegisterGui);
    let afar = connect_afar(&daemon);
    let session = here.spawn_program(&common::tmp(), Some(common::sh()), &[]);
    attach(&here, session.id, 80, 24);
    attach(&afar, session.id, 80, 24);
    // Titles reach those who follow the list.
    afar.call(Call::Subscribe);
    let copied = |u: &Update| match u {
        Update::Clipboard { session: id, text, .. } if *id == session.id => Some(text.clone()),
        _ => None,
    };

    // "far" in base64.
    afar.type_line(&session, "printf '\\033]52;c;ZmFy\\007'");
    assert_eq!(afar.wait_for(copied), Some("far".to_string()));
    // "near".
    here.type_line(&session, "printf '\\033]52;c;bmVhcg==\\007'");
    assert_eq!(here.wait_for(copied), Some("near".to_string()));
    // The near copy did not go afar: one connection keeps its order, so a
    // copy that leaked would come before this title.
    here.type_line(&session, "printf '\\033]0;done\\007'");
    let titled = |u: &Update| matches!(u, Update::Meta(m) if m.title.as_deref() == Some("done")).then_some(());
    assert_eq!(afar.wait_for(|u| copied(u).map(Err).or_else(|| titled(u).map(Ok))), Some(Ok(())));
}

const DARK: Theme = Theme { fg: 0xe0e0e0, bg: 0x102030, ansi: [0x111111; 16] };
const LIGHT: Theme = Theme { fg: 0x202020, bg: 0xf0f1f2, ansi: [0xeeeeee; 16] };

/// What a program asking its background (OSC 11) hears, made visible: the
/// answer is read back and printed with its escapes spelled out.
const ASK_BACKGROUND: &str = r#"stty -echo -icanon min 0 time 10; printf '\033]11;?\007'; r=$(dd bs=64 count=1 2>/dev/null); stty sane; printf '%s\n' "$r" | cat -v"#;

/// D283: one session on two desktops with two themes is not painted in
/// whichever theme was sent last, on both. The daemon sends colours by
/// name, and each window paints them in its own theme (T11).
#[test]
fn two_windows_in_two_themes_get_one_session_in_colours_by_name() {
    let daemon = start();
    let here = connect(&daemon);
    here.ok(Call::RegisterGui);
    here.ok(Call::SetTheme(DARK));
    let afar = connect_afar(&daemon);
    afar.ok(Call::SetTheme(LIGHT));
    let session = here.spawn_program(&common::tmp(), Some(common::sh()), &[]);
    let (mut near, mut far) = (attach(&here, session.id, 80, 24), attach(&afar, session.id, 80, 24));
    here.type_line(&session, r"printf '\033[31mre''d\033[0m\n'");
    assert!(here.wait_for_text(session.id, &mut near, "red"));
    assert!(afar.wait_for_text(session.id, &mut far, "red"));
    let red = |replica: &ScreenReplica| {
        let rows = replica.screen.rows.iter().flat_map(|row| row.iter());
        rows.filter(|span| span.text.starts_with("red")).map(|span| span.fg).next()
    };
    assert_eq!(red(&near), Some(Some(Colour::Ansi(1))));
    assert_eq!(red(&far), Some(Some(Colour::Ansi(1))));
    assert_eq!((near.screen.fg, near.screen.bg), (None, None), "the defaults are each window's own");
}

/// A program asks once and gets one answer: the theme of whoever typed in
/// the session last, as the size follows them (MB3).
#[test]
#[cfg_attr(windows, ignore = "no answer to OSC 11 reaches the program under ConPTY yet (spec/windows.md, WIN13a)")]
fn a_program_asking_its_colours_hears_the_theme_of_who_typed_last() {
    let daemon = start();
    let here = connect(&daemon);
    here.ok(Call::RegisterGui);
    here.ok(Call::SetTheme(DARK));
    let afar = connect_afar(&daemon);
    afar.ok(Call::SetTheme(LIGHT));
    let session = here.spawn_program(&common::tmp(), Some(common::sh()), &[]);
    let mut near = attach(&here, session.id, 80, 24);
    let mut far = attach(&afar, session.id, 80, 24);

    here.type_line(&session, ASK_BACKGROUND);
    assert!(here.wait_for_text(session.id, &mut near, "rgb:1010/2020/3030"), "{}", text_of(&near));
    afar.type_line(&session, ASK_BACKGROUND);
    assert!(afar.wait_for_text(session.id, &mut far, "rgb:f0f0/f1f1/f2f2"), "{}", text_of(&far));

    // A theme changed by the one answering answers at once; by another, not.
    here.ok(Call::SetTheme(Theme { bg: 0x405060, ..DARK }));
    afar.ok(Call::SetTheme(Theme { bg: 0xa0b0c0, ..LIGHT }));
    afar.type_line(&session, ASK_BACKGROUND);
    assert!(afar.wait_for_text(session.id, &mut far, "rgb:a0a0/b0b0/c0c0"), "{}", text_of(&far));
    here.type_line(&session, ASK_BACKGROUND);
    assert!(here.wait_for_text(session.id, &mut near, "rgb:4040/5050/6060"), "{}", text_of(&near));
}

/// A session nobody answered for — one a new daemon restored (DM13), or
/// started by a client without a theme — takes the theme of whoever looks
/// at it first; a client without one typing there changes nothing.
#[test]
#[cfg_attr(windows, ignore = "no answer to OSC 11 reaches the program under ConPTY yet (spec/windows.md, WIN13a)")]
fn a_session_without_a_theme_takes_the_first_watchers() {
    let daemon = start();
    let here = connect(&daemon);
    here.ok(Call::RegisterGui);
    let session = here.spawn_program(&common::tmp(), Some(common::sh()), &[]);
    let mut near = attach(&here, session.id, 80, 24);
    let afar = connect_afar(&daemon);
    afar.ok(Call::SetTheme(LIGHT));
    let _far = attach(&afar, session.id, 80, 24);
    here.type_line(&session, ASK_BACKGROUND);
    assert!(here.wait_for_text(session.id, &mut near, "rgb:f0f0/f1f1/f2f2"), "{}", text_of(&near));
}
