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

    let (second, _cut) = connect_as(&daemon, &typist);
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
