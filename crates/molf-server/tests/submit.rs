//! `Submit` (D291): a message goes into the program as one paste and then
//! Enter, both by the daemon, in the order the messages came — the program
//! here is `cat -v` behind a raw tty that asked for bracketed paste, so what
//! it shows is every byte it was sent.

#![cfg(unix)]

mod common;
use std::time::Duration;

use common::*;
use molf_agents::{HookEvent, Signal};
use molf_proto::{Call, CallResult, ErrorCode, RefusedReason, SessionInfo};

/// Shows each byte it reads: `^[[200~` and `^[[201~` around a bracketed
/// paste, `^M` for Enter.
const RECORDER: &str = "stty raw -echo; printf '\\033[?2004hready>'; exec cat -v";

fn submit(peer: &Peer, session: &SessionInfo, text: &str) -> CallResult {
    peer.call(Call::Submit {
        session: session.id,
        incarnation: session.incarnation,
        text: text.into(),
        attachments: Vec::new(),
    })
}

#[test]
fn a_message_is_one_paste_and_then_enter() {
    let daemon = start_timed(molf_server::Timing { submit_settle: Duration::from_millis(50), ..Default::default() });
    let peer = connect(&daemon);
    let session = peer.spawn_program(&common::tmp(), Some(common::sh()), &["-c", RECORDER]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "ready>"), "{}", text_of(&screen));

    assert!(matches!(submit(&peer, &session, "fix the build"), CallResult::Ok));
    assert!(
        peer.wait_for_text(session.id, &mut screen, "^[[200~fix the build^[[201~^M"),
        "the Enter follows the paste's end: {}",
        text_of(&screen)
    );
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

/// Two messages sent at once arrive one after the other, each whole with
/// its Enter: the second waits for the first one's Enter.
#[test]
fn messages_keep_their_order_and_their_enters() {
    let daemon = start_timed(molf_server::Timing { submit_settle: Duration::from_millis(50), ..Default::default() });
    let peer = connect(&daemon);
    let session = peer.spawn_program(&common::tmp(), Some(common::sh()), &["-c", RECORDER]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "ready>"));

    // Both on the wire before either is answered.
    let (answers, answered) = std::sync::mpsc::channel();
    for text in ["one", "two"] {
        let answers = answers.clone();
        let call = Call::Submit {
            session: session.id,
            incarnation: session.incarnation,
            text: text.into(),
            attachments: Vec::new(),
        };
        peer.client.request_with(call, move |result| drop(answers.send(result)));
    }
    for _ in 0..2 {
        assert!(matches!(answered.recv_timeout(WAIT), Ok(CallResult::Ok)));
    }
    assert!(
        peer.wait_for_text(session.id, &mut screen, "^[[200~one^[[201~^M^[[200~two^[[201~^M"),
        "{}",
        text_of(&screen)
    );
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

/// An agent that waits for the person would take the message's Enter for
/// its answer: the message is refused, and nothing reaches the program.
#[test]
fn a_message_to_an_agent_that_asks_is_refused() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&common::tmp(), Some(common::sh()), &["-c", RECORDER]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "ready>"));
    let event = |signal| HookEvent {
        session: session.id.0,
        incarnation: session.incarnation,
        agent: molf_agents::Agent::Claude,
        // No pid in it: a run whose process is watched would end at once.
        run: "run".into(),
        signal,
    };
    daemon.hub.agent_event(event(Signal::Started));
    daemon.hub.agent_event(event(Signal::Waiting { what: "Bash".into() }));

    let CallResult::Error(error) = submit(&peer, &session, "go on") else { panic!("taken while asking") };
    assert_eq!(error.reason(), Some(RefusedReason::AgentAsking));

    // Answered — it works again.
    daemon.hub.agent_event(event(Signal::Working));
    assert!(matches!(submit(&peer, &session, "go on"), CallResult::Ok));
    assert!(peer.wait_for_text(session.id, &mut screen, "go on^[[201~^M"), "{}", text_of(&screen));
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

#[test]
fn a_message_for_a_replaced_process_is_refused() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&common::tmp(), Some(common::sh()), &["-c", RECORDER]);
    let error = peer.error(Call::Submit {
        session: session.id,
        incarnation: session.incarnation + 1,
        text: "late".into(),
        attachments: Vec::new(),
    });
    assert_eq!(error.code, ErrorCode::StaleIncarnation);
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

fn enqueue(peer: &Peer, session: &SessionInfo, text: &str) -> u64 {
    match peer.call(Call::Enqueue {
        session: session.id,
        incarnation: session.incarnation,
        text: text.into(),
        attachments: Vec::new(),
    }) {
        CallResult::Enqueued { id } => id,
        other => panic!("{other:?}"),
    }
}

fn queued(peer: &Peer, session: &SessionInfo) -> Vec<molf_proto::QueuedMessage> {
    let CallResult::Sessions { sessions } = peer.call(Call::ListSessions) else { panic!() };
    sessions.into_iter().find(|s| s.id == session.id).unwrap().queued
}

#[test]
fn queued_messages_wait_for_idle_and_one_turn_each_in_order() {
    let daemon = start_timed(molf_server::Timing { submit_settle: Duration::from_millis(30), ..Default::default() });
    let peer = connect(&daemon);
    let session = peer.spawn_program(&tmp(), Some(sh()), &["-c", RECORDER]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "ready>"));
    let hook = |signal| {
        daemon.hub.agent_event(HookEvent {
            session: session.id.0,
            incarnation: session.incarnation,
            agent: molf_agents::Agent::Claude,
            run: "queue-run".into(),
            signal,
        })
    };
    hook(Signal::Started);
    hook(Signal::Working);
    let first = enqueue(&peer, &session, "first");
    let second = enqueue(&peer, &session, "second");
    let third = enqueue(&peer, &session, "cancelled");
    peer.ok(Call::Dequeue { session: session.id, id: third });
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(queued(&peer, &session).iter().map(|m| m.id).collect::<Vec<_>>(), [first, second]);
    hook(Signal::Waiting { what: "Bash".into() });
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(queued(&peer, &session).len(), 2, "permission waiting must hold both");
    hook(Signal::Working);
    hook(Signal::Done);
    assert!(peer.wait_for_text(session.id, &mut screen, "first^[[201~^M"));
    assert!(until(|| queued(&peer, &session).len() == 1));
    hook(Signal::Done);
    hook(Signal::Idle);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(queued(&peer, &session)[0].id, second, "duplicate idle hooks do not drain a second turn");
    hook(Signal::Working);
    hook(Signal::Done);
    assert!(peer.wait_for_text(session.id, &mut screen, "first^[[201~^M^[[200~second^[[201~^M"));
    assert!(until(|| queued(&peer, &session).is_empty()));
}

#[test]
fn an_agent_exit_keeps_the_queue_and_a_new_run_can_deliver_it() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&tmp(), Some(sh()), &["-c", RECORDER]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "ready>"));
    let hook = |run: &str, signal| {
        daemon.hub.agent_event(HookEvent {
            session: session.id.0,
            incarnation: session.incarnation,
            agent: molf_agents::Agent::Claude,
            run: run.into(),
            signal,
        })
    };
    hook("first", Signal::Started);
    hook("first", Signal::Working);
    let id = enqueue(&peer, &session, "after exit");
    hook("first", Signal::Ended);
    hook("first", Signal::Done);
    assert_eq!(queued(&peer, &session)[0].id, id);
    hook("next", Signal::Started);
    assert!(peer.wait_for_text(session.id, &mut screen, "after exit^[[201~^M"));
    assert!(until(|| queued(&peer, &session).is_empty()));
}

#[test]
fn permission_arriving_during_settle_does_not_get_an_enter_or_an_automatic_retry() {
    let daemon = start_timed(molf_server::Timing { submit_settle: Duration::from_millis(700), ..Default::default() });
    let peer = connect(&daemon);
    let session = peer.spawn_program(&tmp(), Some(sh()), &["-c", RECORDER]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "ready>"));
    let hook = |signal| {
        daemon.hub.agent_event(HookEvent {
            session: session.id.0,
            incarnation: session.incarnation,
            agent: molf_agents::Agent::Claude,
            run: "run".into(),
            signal,
        })
    };
    hook(Signal::Started);
    let id = enqueue(&peer, &session, "hold");
    assert!(peer.wait_for_text(session.id, &mut screen, "hold^[[201~"));
    hook(Signal::Waiting { what: "Bash".into() });
    assert!(until(|| queued(&peer, &session)[0].delivery_failed));
    hook(Signal::Working);
    hook(Signal::Done);
    assert_eq!(queued(&peer, &session)[0].id, id);
    peer.ok(Call::Dequeue { session: session.id, id });
}

#[test]
fn queue_checks_incarnation_and_observer_rights() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&tmp(), Some(sh()), &[]);
    assert_eq!(
        peer.error(Call::Enqueue {
            session: session.id,
            incarnation: session.incarnation + 1,
            text: "late".into(),
            attachments: Vec::new()
        })
        .code,
        ErrorCode::StaleIncarnation
    );
    assert!(matches!(
        peer.call(Call::Attach {
            session: session.id,
            cols: 80,
            rows: 24,
            interval_ms: None,
            observer: true,
            overscan: 0
        }),
        CallResult::Screen { .. }
    ));
    assert_eq!(
        peer.error(Call::Enqueue {
            session: session.id,
            incarnation: session.incarnation,
            text: "look".into(),
            attachments: Vec::new()
        })
        .reason(),
        Some(RefusedReason::Observer)
    );
}

#[test]
fn an_ended_pty_with_pending_messages_remains_in_the_session_list() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = peer.spawn_program(&tmp(), Some(sh()), &["-c", "printf 'ready>'; read line"]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, "ready>"));
    let id = enqueue(&peer, &session, "keep me");
    peer.type_line(&session, "exit");
    assert!(until(|| {
        let CallResult::Sessions { sessions } = peer.call(Call::ListSessions) else { return false };
        sessions
            .iter()
            .any(|s| s.id == session.id && s.lifecycle == molf_proto::Lifecycle::Ended && s.queued[0].id == id)
    }));
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

/// Claude Code's input line in small (2.1.303, D440): a paste goes into the
/// line, drawn after `> ` with the cursor at its end, and the program takes
/// it in for `$ARGV[2]` ms after its last byte. An Enter in that time is,
/// by `$ARGV[1]`: `defer` — held and pressed by the program itself once the
/// paste is in, as Claude Code does, a paste meanwhile joining the line;
/// `late` — the same, and the paste drawn only once it is in, as a busy
/// Claude Code draws it; `drop` — lost; `deaf` — every Enter lost, ever;
/// `blink` — `defer`, and every 50 ms a repaint hides the cursor for 10 ms,
/// as a frame caught between two pty reads does (D441); `dialog` — `defer`,
/// and a `/model x` sent opens Claude Code's "Switch model?" in the line's
/// place, the cursor at the start of its focused "Yes" — a paste is lost
/// there and an Enter confirms it (D441). What it takes is a line in the
/// log `$ARGV[0]`: `paste …`, `held`, `dropped`, `message …`, `lost …`,
/// `confirmed`.
const INPUT_LINE: &str = r#"
use strict; use IO::Select; use Time::HiRes qw(time);
my ($log, $mode, $hold) = @ARGV;
open(my $out, '>>', $log) or die "log: $!";
select((select($out), $| = 1)[0]); $| = 1;
system('stty raw -echo');
print "\e[?2004h";
my $in = IO::Select->new(\*STDIN);
my ($line, $buf, $busy, $held, $undrawn, $dialog, $hidden) = ('', '', 0, 0, 0, 0, 0);
my $blink = $mode eq 'blink' ? time + 0.05 : 0;
sub draw { print "\r\e[K> $line"; }
sub ask { $dialog = 1; print "Switch model?\r\n  slower\r\n> 1. Yes, switch to $_[0]\r\n  2. No, go back\e[1A\r"; }
sub send_line {
    print $out "message $line\n"; print "\r\n";
    my $sent = $line; $line = '';
    if ($mode eq 'dialog' && $sent =~ m{\A/model (\S+)}) { ask($1); } else { draw(); }
}
draw();
while (1) {
    my @at = sort { $a <=> $b } grep { $_ } (($held || $undrawn) ? $busy : 0), $blink;
    my $wait = @at ? $at[0] - time : undef;
    $wait = 0 if defined $wait && $wait < 0;
    if (!$in->can_read($wait)) {
        my $now = time;
        if ($blink && $now >= $blink) {
            if ($hidden) { $hidden = 0; draw(); print "\e[?25h"; $blink = $now + 0.04; }
            else { $hidden = 1; print "\e[?25l"; $blink = $now + 0.01; }
        }
        if (($held || $undrawn) && $now >= $busy) {
            if ($undrawn) { $undrawn = 0; draw(); }
            if ($held) { $held = 0; send_line(); }
        }
        next;
    }
    sysread(STDIN, my $c, 1) or last;
    if ($buf eq '' && $c ne "\e") {
        next unless $c eq "\r";
        if ($dialog) { $dialog = 0; print $out "confirmed\n"; print "\e[2A\r\e[J"; draw(); }
        elsif ($mode eq 'deaf' || ($mode eq 'drop' && time < $busy)) { print $out "dropped\n"; }
        elsif (time < $busy) { $held = 1; print $out "held\n"; }
        else { send_line(); }
        next;
    }
    $buf .= $c;
    next unless $buf =~ /\e\[201~\z/;
    my ($paste) = $buf =~ /\A\e\[200~(.*)\e\[201~\z/s;
    $buf = '';
    if ($dialog) { print $out "lost $paste\n"; next; }
    $line .= $paste;
    print $out "paste $paste\n";
    if ($mode eq 'late') { $undrawn = 1; } else { draw(); }
    $busy = time + $hold / 1000;
}
"#;

/// The stand-in above in a session; an agent's run started in it when
/// `agent`, as its hooks would say.
fn input_line(daemon: &Daemon, peer: &Peer, log: &std::path::Path, mode: &str, agent: bool) -> SessionInfo {
    let log = log.to_string_lossy();
    let session = peer.spawn_program(&tmp(), Some("perl"), &["-e", INPUT_LINE, &log, mode, "300"]);
    let mut screen = peer.attach(session.id);
    assert!(peer.wait_for_text(session.id, &mut screen, ">"), "{}", text_of(&screen));
    if agent {
        daemon.hub.agent_event(HookEvent {
            session: session.id.0,
            incarnation: session.incarnation,
            agent: molf_agents::Agent::Claude,
            // No pid in it: a run whose process is watched would end at once.
            run: "run".into(),
            signal: Signal::Started,
        });
    }
    session
}

/// The log's lines once `done` says they are all there.
fn logged(log: &std::path::Path, done: impl Fn(&[String]) -> bool) -> Vec<String> {
    let mut lines = Vec::new();
    until(|| {
        lines = std::fs::read_to_string(log).unwrap_or_default().lines().map(str::to_string).collect();
        done(&lines)
    });
    lines
}

fn messages(lines: &[String]) -> Vec<&str> {
    lines.iter().filter_map(|line| line.strip_prefix("message ")).collect()
}

/// Two messages, both on the wire before either is answered, into the
/// stand-in in `mode`; what it logged once it sent two messages, or gave
/// up.
fn two_messages(mode: &str, texts: [&str; 2]) -> Vec<String> {
    let daemon = start_timed(molf_server::Timing {
        submit_settle: Duration::from_millis(30),
        submit_confirm: Duration::from_secs(3),
        ..Default::default()
    });
    let peer = connect(&daemon);
    let temp = temp_dir("molf-s");
    let log = temp.path().join("taken");
    let session = input_line(&daemon, &peer, &log, mode, true);
    let (answers, answered) = std::sync::mpsc::channel();
    for text in texts {
        let answers = answers.clone();
        let call = Call::Submit {
            session: session.id,
            incarnation: session.incarnation,
            text: text.into(),
            attachments: Vec::new(),
        };
        peer.client.request_with(call, move |result| drop(answers.send(result)));
    }
    for _ in 0..2 {
        assert!(matches!(answered.recv_timeout(WAIT), Ok(CallResult::Ok)));
    }
    let lines = logged(&log, |lines| messages(lines).len() >= 2);
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
    lines
}

/// A message and a toolbar command right behind it.
fn message_and_command(mode: &str) -> Vec<String> {
    two_messages(mode, ["one", "/model opus"])
}

/// D440: an agent that holds an Enter while it takes a paste in. The
/// command waits until the message has left the input line, or the held
/// Enter would send both as one — `one/model opus`.
#[test]
fn a_message_leaves_the_input_line_before_the_next_goes_in() {
    let lines = message_and_command("defer");
    assert_eq!(messages(&lines), ["one", "/model opus"], "{lines:?}");
    assert!(lines.iter().any(|line| line == "held"), "the Enter came while the paste was taken in: {lines:?}");
}

/// D440: an agent too busy to draw the paste by the end of the settle —
/// what a loaded host or the end of a long turn makes of Claude Code. The
/// Enter waits until the paste is drawn, and so comes once it is in.
#[test]
fn the_enter_waits_for_a_busy_agent_to_draw_the_paste() {
    let lines = message_and_command("late");
    assert_eq!(messages(&lines), ["one", "/model opus"], "{lines:?}");
    assert!(!lines.iter().any(|line| line == "held"), "no Enter came before the paste was in: {lines:?}");
}

/// D441: an agent whose repaints, caught between two pty reads, hide the
/// cursor for a moment — Claude Code's every frame, larger than one read
/// or written in pieces. Neither before the paste nor while the Enter is
/// held does a hidden cursor say the message left the line: without that,
/// `one/model opus`.
#[test]
fn a_repaint_that_hides_the_cursor_is_not_the_message_gone() {
    let lines = message_and_command("blink");
    assert_eq!(messages(&lines), ["one", "/model opus"], "{lines:?}");
    assert!(lines.iter().any(|line| line == "held"), "the Enter came while the paste was taken in: {lines:?}");
}

/// D441: `/model` on a conversation Claude Code's prompt cache holds opens
/// "Switch model?" in the input line's place. The daemon confirms the
/// choice, and the message after it goes into the line again, not into the
/// dialog — where it was lost and its Enter answered the dialog.
#[test]
fn the_switch_dialog_is_confirmed_before_the_next_message() {
    let lines = two_messages("dialog", ["/model opus", "one"]);
    assert_eq!(messages(&lines), ["/model opus", "one"], "{lines:?}");
    let confirmed = lines.iter().position(|line| line == "confirmed");
    let pasted = lines.iter().position(|line| line == "paste one");
    assert!(confirmed.is_some() && confirmed < pasted, "{lines:?}");
    assert!(!lines.iter().any(|line| line.starts_with("lost")), "{lines:?}");
}

/// An Enter the agent lost leaves the message in its line: it is pressed
/// once more when the wait is over — and once only, however deaf the
/// program is.
#[test]
fn an_enter_the_agent_lost_is_pressed_once_more_and_no_more() {
    let wait = Duration::from_millis(500);
    let daemon = start_timed(molf_server::Timing {
        submit_settle: Duration::from_millis(30),
        submit_confirm: wait,
        ..Default::default()
    });
    let peer = connect(&daemon);
    let temp = temp_dir("molf-s");

    let lost = temp.path().join("lost");
    let session = input_line(&daemon, &peer, &lost, "drop", true);
    assert!(matches!(submit(&peer, &session, "again"), CallResult::Ok));
    let lines = logged(&lost, |lines| !messages(lines).is_empty());
    assert_eq!(lines, ["paste again", "dropped", "message again"]);
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });

    let deaf = temp.path().join("deaf");
    let session = input_line(&daemon, &peer, &deaf, "deaf", true);
    let started = std::time::Instant::now();
    assert!(matches!(submit(&peer, &session, "nobody"), CallResult::Ok));
    let took = started.elapsed();
    assert!(took >= wait * 2 && took < wait * 2 + WAIT / 2, "{took:?}");
    std::thread::sleep(wait);
    assert_eq!(logged(&deaf, |_| true), ["paste nobody", "dropped", "dropped"], "one Enter more, never two");
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

/// A program that is no agent — a shell — is not watched: its message is
/// answered once the Enter is in, and nothing is pressed for it again.
#[test]
fn a_program_that_is_no_agent_is_not_watched() {
    let daemon = start_timed(molf_server::Timing {
        submit_settle: Duration::from_millis(30),
        submit_confirm: Duration::from_secs(5),
        ..Default::default()
    });
    let peer = connect(&daemon);
    let temp = temp_dir("molf-s");
    let log = temp.path().join("taken");
    let session = input_line(&daemon, &peer, &log, "deaf", false);
    let started = std::time::Instant::now();
    assert!(matches!(submit(&peer, &session, "ls"), CallResult::Ok));
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(logged(&log, |lines| lines.len() >= 2), ["paste ls", "dropped"]);
    peer.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}
