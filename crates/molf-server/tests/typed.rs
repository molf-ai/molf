//! What was typed outlives the connection it was typed on (D361): a
//! client types as one typist on every connection it makes, sends again
//! what the daemon did not say it took, and the daemon takes each input
//! once.
#![cfg(unix)]

mod common;

use std::{sync::Arc, time::Duration};

use common::{link::*, *};
use molf_client::Typist;
use molf_proto::*;

/// A window on another machine, typing as `typist`, over a link the test
/// can cut.
fn connect_as(daemon: &Daemon, typist: &Arc<Typist>) -> (Peer, Cut) {
    let (stream, cut) = stream_over(daemon, FAST);
    let hello = ClientHello::new("test-afar", Role::WindowAfar);
    let connected = molf_client::over(stream, Encoding::MessagePack, hello).expect("connect");
    (peer_typing(connected, typist.clone()), cut)
}

fn type_word(peer: &Peer, session: &SessionInfo, word: &str) {
    peer.client.input(session.id, session.incarnation, InputEvent::Text { text: word.to_string() });
}

fn times(text: &str, word: &str) -> usize {
    text.matches(word).count()
}

/// The link goes without a word, as links do: what is typed into it for
/// the seconds nobody knows arrives with the next connection, in order,
/// and once.
#[test]
fn what_was_typed_into_a_dead_link_arrives_with_the_next_connection() {
    let daemon = start();
    let near = connect(&daemon);
    // `cat` on a terminal: what is typed comes back from the terminal.
    let session = near.spawn_program(&common::tmp(), Some(common::sh()), &["-c", "cat"]);
    let mut replica = near.attach(session.id);
    let typist = Arc::new(Typist::default());

    let (first, cut) = connect_as(&daemon, &typist);
    type_word(&first, &session, "one ");
    assert!(near.wait_for_text(session.id, &mut replica, "one"));
    cut.both();
    type_word(&first, &session, "two ");
    type_word(&first, &session, "three ");
    near.settle(session.id, &mut replica);
    assert!(!text_of(&replica).contains("two"), "the link is cut");

    // Nothing goes again until the new connection shows the session: then
    // it lands as typing there does.
    let (second, _cut) = connect_as(&daemon, &typist);
    near.settle(session.id, &mut replica);
    assert!(!text_of(&replica).contains("two"), "not before its session is attached");
    second.attach(session.id);
    assert!(near.wait_for_text(session.id, &mut replica, "one two three"), "{}", text_of(&replica));
    type_word(&second, &session, "four");
    assert!(near.wait_for_text(session.id, &mut replica, "one two three four"), "{}", text_of(&replica));
    near.settle(session.id, &mut replica);
    let text = text_of(&replica);
    assert_eq!((times(&text, "one"), times(&text, "two"), times(&text, "three")), (1, 1, 1), "{text}");
}

/// Only the way back is gone: the daemon took what was typed, and its
/// word that it did never arrived. The client sends it again, as it must;
/// the daemon has it already and types nothing twice.
#[test]
fn what_the_daemon_took_is_not_typed_twice() {
    let daemon = start();
    let near = connect(&daemon);
    let session = near.spawn_program(&common::tmp(), Some(common::sh()), &["-c", "cat"]);
    let mut replica = near.attach(session.id);
    let typist = Arc::new(Typist::default());

    let (first, cut) = connect_as(&daemon, &typist);
    cut.down.store(true, std::sync::atomic::Ordering::Release);
    type_word(&first, &session, "one ");
    assert!(near.wait_for_text(session.id, &mut replica, "one"));

    // Typed there before attaching: what goes again goes just before it.
    let (second, _cut) = connect_as(&daemon, &typist);
    type_word(&second, &session, "two");
    assert!(near.wait_for_text(session.id, &mut replica, "one two"), "{}", text_of(&replica));
    near.settle(session.id, &mut replica);
    assert_eq!(times(&text_of(&replica), "one"), 1, "{}", text_of(&replica));
    // The first connection is still there for the daemon, and its client
    // too: what comes on it late changes nothing.
    std::thread::sleep(Duration::from_millis(50));
    drop(first);
}

/// A paste larger than a message may be is refused to whoever pasted it,
/// in the daemon's own words, and never sent: the daemon would end the
/// connection over it, and sent again with the next connection it would
/// end that one too. The connection goes on.
#[test]
fn a_paste_too_large_for_the_wire_is_refused_and_the_connection_lives() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&common::tmp(), Some(common::sh()), &["-c", "cat"]);
    let mut replica = peer.attach(session.id);
    let huge = InputEvent::Paste { data: vec![b'x'; molf_proto::MAX_MESSAGE + 1] };
    let id = peer.client.input(session.id, session.incarnation, huge);
    let refused = peer.wait_for(|update| match update {
        Update::InputRejected { input_id, error, .. } if *input_id == id => Some(error.code),
        _ => None,
    });
    assert_eq!(refused, Some(ErrorCode::TooLarge));
    type_word(&peer, &session, "after");
    assert!(peer.wait_for_text(session.id, &mut replica, "after"));
    assert!(peer.client.is_connected());
}

/// A link that died says nothing, and a few keys do not fill a socket: a
/// connection that expects the daemon's word on what was typed asks
/// whether it is there, and ends when nothing comes — in time for the
/// next one to bring what was typed.
#[test]
fn a_silent_link_is_found_out_while_the_typing_is_still_fresh() {
    let daemon = start();
    let near = connect(&daemon);
    let session = near.spawn_program(&common::tmp(), Some(common::sh()), &["-c", "cat"]);
    let mut replica = near.attach(session.id);
    let typist = Arc::new(Typist::default());
    let quick = molf_client::Liveness { quiet: Duration::from_millis(200), gone: Duration::from_millis(300) };
    let over = |cut: bool| {
        let (stream, link) = stream_over(&daemon, FAST);
        if cut {
            link.both();
        }
        let hello = ClientHello::new("test-afar", Role::WindowAfar);
        let (tx, rx) = std::sync::mpsc::channel();
        let connected = molf_client::over(stream, Encoding::MessagePack, hello);
        (connected, tx, rx, link)
    };
    let (connected, tx, events, cut) = over(false);
    let (framed, hello) = connected.expect("connect");
    let sink = Box::new(move |event| {
        let _ = tx.send(event);
    });
    let first = molf_client::Client::start_with(framed, hello, sink, typist.clone(), quick).expect("client");
    // Idle, it is asked nothing and stays.
    std::thread::sleep(Duration::from_millis(700));
    assert!(first.is_connected(), "nothing was expected of the daemon");
    cut.both();
    first.input(session.id, session.incarnation, InputEvent::Text { text: "typed".into() });
    let ended = std::time::Instant::now() + Duration::from_secs(5);
    let closed = loop {
        match events.recv_timeout(Duration::from_millis(50)) {
            Ok(molf_client::Event::Closed { .. }) => break true,
            _ if std::time::Instant::now() > ended => break false,
            _ => {}
        }
    };
    assert!(closed, "a daemon that answers nothing is gone");

    let (second, _cut) = connect_as(&daemon, &typist);
    second.attach(session.id);
    assert!(near.wait_for_text(session.id, &mut replica, "typed"), "{}", text_of(&replica));
}
