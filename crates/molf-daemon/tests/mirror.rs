mod common;
use common::*;
use ghostty_vt::{Renderer, Term};
use molf_proto::*;
use std::path::Path;

struct Replica {
    term: Option<Term>,
    frames: usize,
}

impl Replica {
    fn apply(&mut self, frames: &[MirrorFrame]) {
        for frame in frames {
            self.frames += 1;
            match frame {
                MirrorFrame::Snapshot { data } => self.term = Some(Term::restore(data, 10_000).expect("a snapshot")),
                MirrorFrame::Output { data } => self.term.as_mut().expect("a snapshot first").feed(data),
                MirrorFrame::Resize { cols, rows } => {
                    self.term.as_mut().expect("a snapshot first").resize(*cols, *rows)
                }
            }
        }
    }

    fn text(&self) -> String {
        let mut renderer = Renderer::new();
        renderer.update(self.term.as_ref().expect("a snapshot"));
        let frame = renderer.frame();
        frame
            .rows
            .iter()
            .map(|row| row.iter().map(|span| span.text.as_str()).collect::<String>().trim_end().to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn size(&self) -> (u16, u16) {
        self.term.as_ref().expect("a snapshot").size()
    }
}

fn mirrored(peer: &Peer, session: SessionId, replica: &mut Replica, done: impl Fn(&Replica) -> bool) -> bool {
    until(|| {
        if let Some(frames) = peer.wait_for(|update| match update {
            Update::Mirror { session: from, frames } if *from == session => Some(frames.clone()),
            _ => None,
        }) {
            replica.apply(&frames);
        }
        replica.term.is_some() && done(replica)
    })
}

#[test]
fn a_mirror_is_the_engine_rebuilt_from_a_snapshot_and_the_bytes_after_it() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.ok(Call::RegisterGui);
    let session = peer.spawn_program(Path::new("/tmp"), Some("/bin/sh"), &["-c", "printf 'ready\\n'; exec cat -v"]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "ready"));
    peer.ok(Call::Detach { session: session.id });

    peer.ok(Call::Mirror { session: session.id });
    let mut replica = Replica { term: None, frames: 0 };
    assert!(mirrored(&peer, session.id, &mut replica, |r| r.text().contains("ready")));

    peer.ok(Call::Resize { session: session.id, cols: 50, rows: 12, overscan: 0 });
    peer.client.input(session.id, session.incarnation, InputEvent::Bytes { data: b"\x1b[Ahello\r".to_vec() });
    assert!(mirrored(&peer, session.id, &mut replica, |r| r.text().matches("^[[Ahello").count() == 2));
    assert_eq!(replica.size(), (50, 12));

    let watcher = connect(&daemon);
    let mut daemon_screen = watcher.attach(session.id);
    assert!(watcher.wait_for_text(session.id, &mut daemon_screen, "^[[Ahello"));
    assert_eq!(replica.text(), text_of(&daemon_screen));
}

#[test]
fn a_client_that_is_not_the_window_mirrors_as_an_observer() {
    let daemon = start();
    let peer = connect(&daemon);
    peer.ok(Call::RegisterGui);
    let session = peer.spawn_program(Path::new("/tmp"), Some("/bin/sh"), &["-c", "exec cat -v"]);
    let other = connect(&daemon);
    other.ok(Call::Mirror { session: session.id });
    let refused = other.error(Call::Resize { session: session.id, cols: 30, rows: 5, overscan: 0 });
    assert_eq!(refused, CallError::refused(RefusedReason::Observer));
}
