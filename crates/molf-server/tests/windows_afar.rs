//! A window on another machine, its connection carried by `molf-server
//! proxy` (plan/remote.md, step 3; D206): beside this machine's window it is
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
    let call = Call::Attach { session, cols, rows, interval_ms: None, observer: false, overscan: 0 };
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
    let session = here.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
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
    afar.ok(Call::Resize { session: session.id, cols: 90, rows: 28, overscan: 0 });
    assert!(until(|| size(&daemon, session.id) == (90, 28)));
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
    let session = here.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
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
    let session = here.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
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
    let session = here.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
    attach(&here, session.id, 145, 1);
    assert!(until(|| size(&daemon, session.id) == (145, 4)), "one row: an agent's TUI redraws a single line");
    here.ok(Call::Resize { session: session.id, cols: 3, rows: 2, overscan: 0 });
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
    let session = here.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &[]);
    attach(&here, session.id, 80, 24);
    attach(&afar, session.id, 80, 24);
    // Titles reach those who follow the list.
    afar.call(Call::SubscribeSessions);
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
