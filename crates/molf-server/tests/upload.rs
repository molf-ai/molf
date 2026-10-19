//! Pictures for an agent (D364, D365): a file uploaded in pieces lies on the
//! daemon's host under the session until the session goes, and a submitted
//! message pastes each file's path alone where it stands in the text,
//! waiting for the program to make a picture of it before going on.

#![cfg(unix)]

mod common;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use common::*;
use molf_proto::{Attachment, Call, CallResult, ErrorCode, SessionId, SessionInfo, UPLOAD_MAX, Upload, WirePath};

/// The smallest PNG there is, as a header says it: what the daemon names
/// a file by.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89";

/// Claude Code's paste handling, in small (2.1.302, D365): a paste that is
/// a picture's path alone becomes `[Image #N]` on the screen after a
/// moment of reading, and whatever arrives in that moment is lost, as
/// Claude Code drops an Enter then; any other paste is text. Each thing it
/// takes is a line in the log `$ARGV[0]`; `$ARGV[1]` off, it makes no
/// pictures at all — a program that is not Claude Code.
const CLAUDE_LIKE: &str = r#"
use strict; use IO::Select;
my ($log, $pictures) = @ARGV;
open(my $out, '>>', $log) or die "log: $!";
select((select($out), $| = 1)[0]); $| = 1;
system('stty raw -echo');
print "\e[?2004hready>";
my $in = IO::Select->new(\*STDIN);
my ($buf, $n) = ('', 0);
while (sysread(STDIN, my $c, 1)) {
    if ($buf eq '' && $c ne "\e") {
        if ($c eq "\r") { print $out "enter\n"; print "<enter>"; } else { print $c; }
        next;
    }
    $buf .= $c;
    next unless $buf =~ /\e\[201~\z/;
    my ($paste) = $buf =~ /\A\e\[200~(.*)\e\[201~\z/s;
    $buf = '';
    if ($pictures && $paste =~ m{\A/\S+\.(?:png|jpe?g|gif|webp)\z}) {
        select(undef, undef, undef, 0.3);
        while ($in->can_read(0)) { sysread(STDIN, my $lost, 4096); print $out "lost\n"; }
        $n++;
        print $out "picture $n\n";
        print "[Image #$n]";
    } else {
        print $out "paste $paste\n";
        print $paste;
    }
}
"#;

fn agent(peer: &Peer, log: &Path, pictures: bool) -> SessionInfo {
    let log = log.to_string_lossy();
    let session =
        peer.spawn_program(&tmp(), Some("perl"), &["-e", CLAUDE_LIKE, &log, if pictures { "1" } else { "0" }]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "ready>"), "{}", text_of(&screen));
    session
}

fn piece(session: SessionId, upload: u64, size: usize, offset: usize, bytes: &[u8]) -> Call {
    Call::Upload(Upload {
        session,
        upload,
        name: "clipboard".into(),
        size: size as u64,
        offset: offset as u64,
        bytes: bytes.to_vec(),
    })
}

/// `PNG` to the daemon in two pieces; where it lies.
fn upload(peer: &Peer, session: SessionId, upload: u64) -> PathBuf {
    peer.ok(piece(session, upload, PNG.len(), 0, &PNG[..10]));
    match peer.call(piece(session, upload, PNG.len(), 10, &PNG[10..])) {
        CallResult::Uploaded { path } => path.0,
        other => panic!("the last piece: {other:?}"),
    }
}

/// What the stand-in took, once it took an Enter.
fn taken(log: &Path) -> Vec<String> {
    let deadline = Instant::now() + WAIT;
    loop {
        let text = std::fs::read_to_string(log).unwrap_or_default();
        if text.lines().any(|line| line == "enter") || Instant::now() > deadline {
            return text.lines().map(str::to_string).collect();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_file_comes_in_pieces_and_goes_with_its_session() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn(&tmp());
    let path = upload(&peer, session.id, 1);
    assert!(path.starts_with(daemon.dirs.uploads_dir().join(session.id.0.to_string())), "{}", path.display());
    assert_eq!(path.extension().unwrap(), "png", "named by what it is, not by what it was called");
    assert_eq!(std::fs::read(&path).unwrap(), PNG);

    // Out of order, too big, for nobody: refused.
    peer.ok(piece(session.id, 2, PNG.len(), 0, &PNG[..4]));
    assert_eq!(peer.error(piece(session.id, 2, PNG.len(), 8, &PNG[8..])).code, ErrorCode::Stale);
    let huge = UPLOAD_MAX as usize + 1;
    assert_eq!(peer.error(piece(session.id, 3, huge, 0, PNG)).code, ErrorCode::TooLarge);
    assert_eq!(peer.error(piece(SessionId(999), 4, PNG.len(), 0, PNG)).code, ErrorCode::NoSuchSession);

    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
    let gone = Instant::now() + WAIT;
    while path.exists() && Instant::now() < gone {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!path.exists(), "the session's files went with it");
}

#[test]
fn half_a_file_goes_with_its_connection() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn(&tmp());
    let folder = daemon.dirs.uploads_dir().join(session.id.0.to_string());
    let other = connect(&daemon);
    other.ok(piece(session.id, 1, PNG.len(), 0, &PNG[..10]));
    let files = || std::fs::read_dir(&folder).map(|dir| dir.count()).unwrap_or(0);
    assert_eq!(files(), 1);
    drop(other);
    let gone = Instant::now() + WAIT;
    while files() > 0 && Instant::now() < gone {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(files(), 0, "begun and never finished");
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

/// D365: the text up to a picture, the picture's path alone, the text on —
/// and each picture waited for until it is on the screen, so that nothing
/// arrives while the program reads it.
#[test]
fn each_picture_is_pasted_alone_where_it_stands_and_waited_for() {
    let daemon = start_timed(molf_server::Timing {
        submit_settle: Duration::from_millis(50),
        submit_picture: Duration::from_secs(10),
        ..Default::default()
    });
    let peer = connect(&daemon);
    let temp = temp_dir("molf-u");
    let log = temp.path().join("taken");
    let session = agent(&peer, &log, true);
    let (first, second) = (upload(&peer, session.id, 1), upload(&peer, session.id, 2));

    let text = "look at  and  please";
    let attachments = vec![
        Attachment { at: 8, path: WirePath::from(first.as_path()) },
        Attachment { at: 13, path: WirePath::from(second.as_path()) },
    ];
    let started = Instant::now();
    let call = Call::Submit { session: session.id, incarnation: session.incarnation, text: text.into(), attachments };
    assert!(matches!(peer.call(call), CallResult::Ok));
    assert_eq!(taken(&log), ["paste look at ", "picture 1", "paste  and ", "picture 2", "paste  please", "enter"]);
    assert!(started.elapsed() < Duration::from_secs(5), "the wait ended with the picture: {:?}", started.elapsed());
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

/// A program that makes no picture of a path has it as text, and the
/// message goes on once the wait is over; a message may be a picture alone.
#[test]
fn a_program_that_makes_no_picture_has_the_path_as_text() {
    let daemon = start_timed(molf_server::Timing {
        submit_settle: Duration::from_millis(50),
        submit_picture: Duration::from_millis(200),
        ..Default::default()
    });
    let peer = connect(&daemon);
    let temp = temp_dir("molf-u");
    let log = temp.path().join("taken");
    let session = agent(&peer, &log, false);
    let path = upload(&peer, session.id, 1);
    let attachments = vec![Attachment { at: 0, path: WirePath::from(path.as_path()) }];
    let call = Call::Submit { session: session.id, incarnation: session.incarnation, text: String::new(), attachments };
    assert!(matches!(peer.call(call), CallResult::Ok));
    assert_eq!(taken(&log), [format!("paste {}", path.display()), "enter".to_string()]);

    // An attachment with no place in its text is refused before anything
    // is typed.
    let nowhere = vec![Attachment { at: 9, path: WirePath::from(path.as_path()) }];
    let call =
        Call::Submit { session: session.id, incarnation: session.incarnation, text: "hi".into(), attachments: nowhere };
    assert!(matches!(peer.call(call), CallResult::Error(_)));
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

fn hook(daemon: &Daemon, session: &SessionInfo, signal: molf_agents::Signal) {
    daemon.hub.agent_event(molf_agents::HookEvent {
        session: session.id.0,
        incarnation: session.incarnation,
        agent: molf_agents::Agent::Claude,
        run: "pictures".into(),
        signal,
    });
}

fn queued(peer: &Peer, session: &SessionInfo) -> Vec<molf_proto::QueuedMessage> {
    let CallResult::Sessions { sessions } = peer.call(Call::ListSessions) else { panic!() };
    sessions.into_iter().find(|s| s.id == session.id).unwrap().queued
}

#[test]
fn queued_pictures_wait_for_the_turn_and_use_the_submit_worker() {
    use molf_agents::Signal;
    let daemon = start_timed(molf_server::Timing { submit_settle: Duration::from_millis(50), ..Default::default() });
    let peer = connect(&daemon);
    let temp = temp_dir("molf-u");
    let log = temp.path().join("taken");
    let session = agent(&peer, &log, true);
    let first = upload(&peer, session.id, 1);
    let second = upload(&peer, session.id, 2);
    hook(&daemon, &session, Signal::Started);
    hook(&daemon, &session, Signal::Working);
    let CallResult::Enqueued { id } = peer.call(Call::Enqueue {
        session: session.id,
        incarnation: session.incarnation,
        text: "look at  and  please".into(),
        attachments: vec![Attachment { at: 8, path: first.into() }, Attachment { at: 13, path: second.into() }],
    }) else {
        panic!()
    };
    assert_eq!(queued(&peer, &session)[0].id, id);
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "");
    hook(&daemon, &session, Signal::Done);
    assert_eq!(taken(&log), ["paste look at ", "picture 1", "paste  and ", "picture 2", "paste  please", "enter"]);
    assert!(until(|| queued(&peer, &session).is_empty()));
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

#[test]
fn permission_during_a_picture_wait_blocks_the_remaining_pastes_and_enter() {
    use molf_agents::Signal;
    let daemon = start_timed(molf_server::Timing {
        submit_settle: Duration::from_millis(20),
        submit_picture: Duration::from_millis(700),
        ..Default::default()
    });
    let peer = connect(&daemon);
    let temp = temp_dir("molf-u");
    let log = temp.path().join("taken");
    // No image marker: the path is logged immediately, while delivery is
    // still waiting. The hook must acquire its lock during that wait.
    let session = agent(&peer, &log, false);
    let first = upload(&peer, session.id, 1);
    let second = upload(&peer, session.id, 2);
    hook(&daemon, &session, Signal::Started);
    let CallResult::Enqueued { id } = peer.call(Call::Enqueue {
        session: session.id,
        incarnation: session.incarnation,
        text: "tail".into(),
        attachments: vec![Attachment { at: 0, path: first.clone().into() }, Attachment { at: 0, path: second.into() }],
    }) else {
        panic!()
    };
    assert!(until(|| std::fs::read_to_string(&log).unwrap().contains("paste ")));
    hook(&daemon, &session, Signal::Waiting { what: "Bash".into() });
    assert!(until(|| queued(&peer, &session).first().is_some_and(|m| m.delivery_failed)));
    assert_eq!(std::fs::read_to_string(&log).unwrap(), format!("paste {}\n", first.display()));
    hook(&daemon, &session, Signal::Working);
    hook(&daemon, &session, Signal::Done);
    assert_eq!(queued(&peer, &session)[0].id, id);
    peer.ok(Call::Dequeue { session: session.id, id });
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

#[test]
fn invalid_queued_attachments_are_rejected_before_the_queue_changes() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn(&tmp());
    for attachments in [
        vec![Attachment { at: 1, path: WirePath::from("/r/1.png") }],
        vec![Attachment { at: 8, path: WirePath::from("/r/1.png") }],
        vec![
            Attachment { at: 2, path: WirePath::from("/r/1.png") },
            Attachment { at: 0, path: WirePath::from("/r/2.png") },
        ],
        vec![Attachment { at: 0, path: WirePath::default() }],
    ] {
        peer.error(Call::Enqueue {
            session: session.id,
            incarnation: session.incarnation,
            text: "é".into(),
            attachments,
        });
        assert!(queued(&peer, &session).is_empty());
    }
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}
