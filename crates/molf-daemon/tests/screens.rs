//! What a client sees of a screen, in the order it sees it.
mod common;
use common::*;
use molf_proto::*;
use std::{
    os::unix::net::UnixStream,
    time::{Duration, Instant},
};

type Raw = Framed<UnixStream>;

/// A connection read message by message, so the order of replies and
/// screens is what the test sees — `Client` hands them out on two channels.
fn raw(daemon: &Daemon) -> Raw {
    let (mut framed, _) = molf_client::connect(&daemon.dirs.socket(), Encoding::MessagePack, "raw").unwrap();
    framed.get_mut().set_read_timeout(Some(Duration::from_millis(50))).unwrap();
    framed
}

fn text(replica: &ScreenReplica, row: usize) -> String {
    replica.screen.rows.get(row).map(|line| grid::text(line)).unwrap_or_default()
}

/// Reads until `done` says so, folding screens into the replica on the way;
/// returns the reply `done` picked.
fn read_until(
    framed: &mut Raw,
    replica: &mut ScreenReplica,
    mut done: impl FnMut(&ScreenReplica, Option<&Reply>) -> bool,
) -> Option<Reply> {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        match framed.recv::<ServerMessage>() {
            Ok(Recv::Message(ServerMessage::Update(Update::Screen { delta }))) => {
                replica.apply(&delta).expect("no gaps on one connection");
                if done(replica, None) {
                    return None;
                }
            }
            Ok(Recv::Message(ServerMessage::Reply(reply))) => {
                if let CallResult::Screen { screen } = &reply.result {
                    *replica = ScreenReplica { overscan: replica.overscan, ..ScreenReplica::default() };
                    replica.apply(screen).expect("a full screen");
                }
                if done(replica, Some(&reply)) {
                    return Some(reply);
                }
            }
            Ok(_) => {}
            Err(error) => panic!("connection failed: {error}"),
        }
    }
    panic!("nothing came in time");
}

fn visible(replica: &ScreenReplica) -> String {
    (0..replica.screen.rows.len()).map(|row| text(replica, row)).collect::<Vec<_>>().join("\n")
}

/// The answer to a search speaks of the viewport the daemon has just
/// scrolled to. It used to be queued ahead of the screen of that viewport,
/// and the window marked the match on the rows it still had.
#[test]
fn a_search_answer_arrives_after_the_screen_it_speaks_of() {
    let daemon = start();
    let control = connect(&daemon);
    let script = "i=1; while [ $i -le 200 ]; do printf 'entry-%03d\\n' $i; i=$((i+1)); done; echo READY; sleep 60";
    let session = control.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &["-c", script]);

    let mut framed = raw(&daemon);
    let mut replica = ScreenReplica::default();
    let attach =
        Call::Attach { session: session.id, cols: 80, rows: 24, interval_ms: None, observer: false, overscan: 0 };
    framed.send(&ClientMessage::Request(Request { id: 1, call: attach })).unwrap();
    read_until(&mut framed, &mut replica, |replica, _| visible(replica).contains("READY"));

    let search = Call::Search {
        session: session.id,
        incarnation: session.incarnation,
        query: "entry-017".into(),
        query_revision: 1,
        direction: SearchDirection::Backward,
    };
    framed.send(&ClientMessage::Request(Request { id: 2, call: search })).unwrap();
    let reply = read_until(&mut framed, &mut replica, |_, reply| reply.is_some_and(|r| r.id == 2)).unwrap();
    let CallResult::Match { found: Some(found), .. } = reply.result else { panic!("no match: {:?}", reply.result) };
    let row = text(&replica, found.row as usize);
    assert!(row.contains("entry-017"), "the match is not where the answer says, on the screen before it: {row:?}");
    control.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

/// A client that asked for rows around its viewport holds them wherever the
/// viewport goes, and one on a phone's pace gets the screens of its own
/// scrolling at once rather than four a second (MB8).
#[test]
fn rows_around_the_viewport_come_with_it_and_scrolling_is_not_paced() {
    let daemon = start();
    let control = connect(&daemon);
    let script = "i=1; while [ $i -le 200 ]; do printf 'entry-%03d\\n' $i; i=$((i+1)); done; echo READY; sleep 60";
    let session = control.spawn_program(std::path::Path::new("/tmp"), Some("/bin/sh"), &["-c", script]);

    let mut framed = raw(&daemon);
    let mut replica = ScreenReplica { overscan: 10, ..ScreenReplica::default() };
    let attach =
        Call::Attach { session: session.id, cols: 80, rows: 24, interval_ms: Some(250), observer: false, overscan: 10 };
    framed.send(&ClientMessage::Request(Request { id: 1, call: attach })).unwrap();
    read_until(&mut framed, &mut replica, |replica, _| visible(replica).contains("READY"));
    let around_text = |replica: &ScreenReplica, row: u64| replica.line_at(row).map(|line| grid::text(line));
    let offset = replica.screen.scrollback.offset;
    assert_eq!(replica.around.len(), 10, "ten rows above the bottom, none below");

    // Back through history a row at a time, as a finger does; each screen
    // must come well inside the 250 ms the client asked to be paced at.
    for step in 1..=30u64 {
        let asked = Instant::now();
        let scroll = Call::Scroll { session: session.id, to: ScrollTo::By { rows: -1 } };
        framed.send(&ClientMessage::Request(Request { id: 100 + step as u32, call: scroll })).unwrap();
        read_until(&mut framed, &mut replica, |replica, _| replica.screen.scrollback.offset == offset - step);
        assert!(asked.elapsed() < Duration::from_millis(150), "step {step} took {:?}", asked.elapsed());
    }
    let offset = replica.screen.scrollback.offset;
    for row in offset - 10..offset + 24 + 10 {
        let text = around_text(&replica, row).unwrap_or_else(|| panic!("row {row} is not held"));
        // Row numbers count from the first line of output, `entry-001`.
        assert_eq!(text.trim_end(), format!("entry-{:03}", row + 1), "row {row}");
    }
    control.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

/// The window marks matches on its copy, the daemon's engine finds them in
/// history; both must fold case the same way, or the window marks words the
/// daemon never stops at. `İ` lowers to two characters.
#[test]
fn the_window_and_the_engine_find_the_same_matches() {
    let daemon = start();
    let control = connect(&daemon);
    let session = control.spawn_program(
        std::path::Path::new("/tmp"),
        Some("/bin/sh"),
        &["-c", "printf 'x aİb ΣΑΣ\\n'; sleep 60"],
    );
    let mut replica = control.attach(session.id);
    assert!(control.wait_for_text(session.id, &mut replica, "ΣΑΣ"));
    for query in ["İb", "iİB", "σας"] {
        let found = match control.call(Call::Search {
            session: session.id,
            incarnation: session.incarnation,
            query: query.into(),
            query_revision: 1,
            direction: SearchDirection::Backward,
        }) {
            CallResult::Match { found, .. } => found,
            other => panic!("search: {other:?}"),
        };
        let window = search::visible_matches(&replica.screen.rows, 0, query);
        let engine: Vec<(u16, u16, u16)> = found.map(|m| (m.row, m.col, m.len)).into_iter().collect();
        let window: Vec<(u16, u16, u16)> = window.iter().map(|m| (m.row as u16, m.col, m.len)).collect();
        assert_eq!(engine, window, "{query}");
        control.ok(Call::SearchClose { session: session.id });
    }
    control.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

/// The mouse mode is part of the picture. It used to be an event beside
/// it, and a window that attached after the program turned the mouse on —
/// reopened, or started after the daemon — heard nothing, took the wheel for
/// its own and scrolled a history the alternate screen does not have
/// (Claude Code's fullscreen interface).
#[test]
fn a_window_that_attaches_late_learns_the_mouse_mode() {
    let daemon = start();
    let control = connect(&daemon);
    let session = control.spawn_program(
        std::path::Path::new("/tmp"),
        Some("/bin/sh"),
        &["-c", "printf '\\033[?1049h\\033[?1000h\\033[?1006hREADY'; sleep 60"],
    );
    let mut replica = control.attach(session.id);
    assert!(control.wait_for_text(session.id, &mut replica, "READY"));
    assert!(replica.screen.mouse, "the window watching hears the switch");

    let late = connect(&daemon);
    assert!(late.attach(session.id).screen.mouse, "a window attaching now is told the mode");
    control.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}
