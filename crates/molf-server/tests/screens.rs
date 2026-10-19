//! What a client sees of a screen, in the order it sees it.
mod common;
use common::*;
use molf_client::{ScreenReplica, grid, search};
use molf_platform::socket::UnixStream;
use molf_proto::*;
use std::time::{Duration, Instant};

type Raw = Framed<UnixStream>;

/// A connection read message by message, so the order of replies and
/// screens is what the test sees — `Client` hands them out on two channels.
fn raw(daemon: &Daemon) -> Raw {
    let (mut framed, _) =
        molf_client::connect(&daemon.dirs.socket(), Encoding::MessagePack, molf_proto::ClientHello::window("raw"))
            .unwrap();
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
                // As the client library does (D144): no ack, no next screen.
                framed.send(&ClientMessage::Ack { session: delta.session, generation: delta.generation }).unwrap();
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

/// Screens until none has come for a quarter of a second.
fn settle(framed: &mut Raw, replica: &mut ScreenReplica) {
    // `raw` reads with a 50 ms timeout, so a quiet link wakes this loop.
    let mut quiet_since = Instant::now();
    while quiet_since.elapsed() < Duration::from_millis(250) {
        if let Ok(Recv::Message(ServerMessage::Update(Update::Screen { delta }))) = framed.recv::<ServerMessage>() {
            framed.send(&ClientMessage::Ack { session: delta.session, generation: delta.generation }).unwrap();
            replica.apply(&delta).expect("no gaps on one connection");
            quiet_since = Instant::now();
        }
    }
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
    let session = control.spawn_program(&common::tmp(), Some(common::sh()), &["-c", script]);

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
/// viewport goes, and gets the screens of its own scrolling as soon as it
/// has acknowledged the last one.
#[test]
fn rows_around_the_viewport_come_with_it() {
    let daemon = start();
    let control = connect(&daemon);
    let script = "i=1; while [ $i -le 200 ]; do printf 'entry-%03d\\n' $i; i=$((i+1)); done; echo READY; sleep 60";
    let session = control.spawn_program(&common::tmp(), Some(common::sh()), &["-c", script]);

    let mut framed = raw(&daemon);
    let mut replica = ScreenReplica { overscan: 10, ..ScreenReplica::default() };
    let attach =
        Call::Attach { session: session.id, cols: 80, rows: 24, interval_ms: None, observer: false, overscan: 10 };
    framed.send(&ClientMessage::Request(Request { id: 1, call: attach })).unwrap();
    read_until(&mut framed, &mut replica, |replica, _| visible(replica).contains("READY"));
    // The line break after READY may come a frame later: ConPTY paints the
    // word and moves the cursor in two writes (measured on Windows: 2279
    // bytes at READY, the last 2 some milliseconds after). The bottom is
    // where the output stopped, not where the word first showed.
    settle(&mut framed, &mut replica);
    let around_text = |replica: &ScreenReplica, row: u64| replica.line_at(row).map(|line| grid::text(line));
    let offset = replica.screen.scrollback.offset;
    assert_eq!(replica.around.len(), 10, "ten rows above the bottom, none below");

    // Back through history a row at a time, as a finger does; each screen
    // comes at once.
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

/// A client that has not acknowledged its screens gets a few and then no
/// other, however much the program prints; an ack brings the newest at once,
/// not the ones in between (D144, D288). What paces a phone on a slow link:
/// a few frames keep a far link busy, and nothing piles up behind them.
#[test]
fn a_few_screens_fly_unacknowledged_and_the_next_after_an_ack_is_the_newest() {
    let daemon = start();
    let control = connect(&daemon);
    // Paced by counting rather than by `sleep`: a `sleep` is a process, and
    // on Windows a process of Git's MSYS costs 30 to 90 ms (measured on the
    // stand), so the ticks of half a second would be too few to tell the
    // newest screen from the next one.
    let script =
        "i=0; while :; do i=$((i+1)); printf 'tick-%d\\n' $i; j=0; while [ $j -lt 2000 ]; do j=$((j+1)); done; done";
    let session = control.spawn_program(&common::tmp(), Some(common::sh()), &["-c", script]);

    let mut framed = raw(&daemon);
    let attach =
        Call::Attach { session: session.id, cols: 80, rows: 24, interval_ms: None, observer: false, overscan: 0 };
    framed.send(&ClientMessage::Request(Request { id: 1, call: attach })).unwrap();
    let mut screens = Vec::new();
    let deadline = Instant::now() + Duration::from_millis(600);
    while Instant::now() < deadline {
        if let Ok(Recv::Message(ServerMessage::Update(Update::Screen { delta }))) = framed.recv::<ServerMessage>() {
            screens.push(delta);
        }
    }
    assert_eq!(screens.len(), 4, "four screens in flight until one is acknowledged");

    let first = screens.pop().unwrap();
    framed.send(&ClientMessage::Ack { session: first.session, generation: first.generation }).unwrap();
    let asked = Instant::now();
    let next = loop {
        assert!(asked.elapsed() < WAIT, "no screen after the ack");
        if let Ok(Recv::Message(ServerMessage::Update(Update::Screen { delta }))) = framed.recv::<ServerMessage>() {
            break delta;
        }
    };
    assert!(asked.elapsed() < Duration::from_millis(100), "the ack brings the next at once: {:?}", asked.elapsed());
    // Half a second of ticks went by unsent; the screen after the ack shows
    // where the program is now, not where it was.
    let last_tick = |delta: &ScreenDelta| {
        delta
            .rows
            .iter()
            .filter_map(|Row(_, line)| grid::text(line).trim().strip_prefix("tick-")?.parse::<u32>().ok())
            .max()
            .unwrap_or(0)
    };
    assert!(last_tick(&next) >= last_tick(&first) + 20, "{} then {}", last_tick(&first), last_tick(&next));
    control.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

/// The window marks matches on its copy, the daemon's engine finds them in
/// history; both must fold case the same way, or the window marks words the
/// daemon never stops at. `İ` lowers to two characters.
#[test]
fn the_window_and_the_engine_find_the_same_matches() {
    let daemon = start();
    let control = connect(&daemon);
    let session = control.spawn_program(&common::tmp(), Some(common::sh()), &["-c", "printf 'x aİb ΣΑΣ\\n'; sleep 60"]);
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
        &common::tmp(),
        Some(common::sh()),
        &["-c", "printf '\\033[?1049h\\033[?1000h\\033[?1006hREADY'; sleep 60"],
    );
    let mut replica = control.attach(session.id);
    assert!(control.wait_for_text(session.id, &mut replica, "READY"));
    assert!(replica.screen.mouse, "the window watching hears the switch");

    let late = connect(&daemon);
    assert!(late.attach(session.id).screen.mouse, "a window attaching now is told the mode");
    control.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

/// Bracketed paste rides in the picture as the mouse does: the window asks
/// before a paste of several lines only while it is off (D450), and a
/// shell turns it on at its prompt and off before the command it runs.
#[test]
fn the_bracketed_paste_mode_is_part_of_the_picture() {
    let daemon = start();
    let control = connect(&daemon);
    let session = control.spawn_program(
        &common::tmp(),
        Some(common::sh()),
        &["-c", "printf '\\033[?2004hON '; read line; printf '\\033[?2004lOFF'; sleep 60"],
    );
    let mut replica = control.attach(session.id);
    assert!(control.wait_for_text(session.id, &mut replica, "ON"));
    assert!(replica.screen.bracketed_paste, "the window watching hears the switch");
    let late = connect(&daemon);
    assert!(late.attach(session.id).screen.bracketed_paste, "a window attaching now is told the mode");

    control.type_line(&session, "go");
    assert!(control.wait_for_text(session.id, &mut replica, "OFF"));
    assert!(!replica.screen.bracketed_paste, "and hears it end");
    control.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}
