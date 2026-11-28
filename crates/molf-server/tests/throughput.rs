//! How long the screen pump takes to carry a flood of output to a client
//! that acknowledges every screen. Not a check — a measurement, run by hand
//! to compare builds (spec/remote.md RM1: musl's allocator against
//! glibc's):
//!
//! ```text
//! cargo test --release -p molf-server --test throughput -- --ignored --nocapture
//! cargo test --release -p molf-server --test throughput --target x86_64-unknown-linux-musl -- --ignored --nocapture
//! ```
mod common;
use common::*;
use molf_client::{ScreenReplica, grid};
use molf_proto::*;
use std::time::{Duration, Instant};

#[test]
#[ignore = "a measurement, not a check"]
fn a_flood_reaches_the_client() {
    let daemon = start();
    let control = connect(&daemon);
    let lines: u32 = std::env::var("MOLF_FLOOD_LINES").ok().and_then(|n| n.parse().ok()).unwrap_or(2_000_000);
    let script = format!("read go; seq 1 {lines}; echo FLOOD-DONE; sleep 60");
    let session = control.spawn_program(&common::tmp(), Some(common::sh()), &["-c", &script]);

    let (mut framed, _) =
        molf_client::connect(&daemon.dirs.socket(), Encoding::MessagePack, molf_proto::ClientHello::window("flood"))
            .unwrap();
    framed.get_mut().set_read_timeout(Some(Duration::from_millis(50))).unwrap();
    let mut replica = ScreenReplica::default();
    let attach = Call::Attach {
        session: session.id,
        cols: 120,
        rows: 40,
        interval_ms: None,
        observer: false,
        overscan: 0,
        cell: None,
    };
    framed.send(&ClientMessage::Request(Request { id: 1, call: attach })).unwrap();
    let go = InputEvent::Text { text: "\r".into() };
    framed.send(&ClientMessage::Input { input: Input(1, session.id, session.incarnation, go) }).unwrap();

    let started = Instant::now();
    let mut screens = 0u32;
    let done = |replica: &ScreenReplica| replica.screen.rows.iter().any(|line| grid::text(line).contains("FLOOD-DONE"));
    loop {
        assert!(started.elapsed() < Duration::from_secs(300), "the flood never ended");
        match framed.recv::<ServerMessage>() {
            Ok(Recv::Message(ServerMessage::Update(Update::Screen { delta }))) => {
                framed.send(&ClientMessage::Ack { session: delta.session, generation: delta.generation }).unwrap();
                replica.apply(&delta).expect("no gaps on one connection");
                screens += 1;
                if done(&replica) {
                    break;
                }
            }
            Ok(Recv::Message(ServerMessage::Reply(reply))) => {
                if let CallResult::Screen { screen } = &reply.result {
                    replica = ScreenReplica::default();
                    replica.apply(screen).expect("a full screen");
                }
            }
            Ok(_) => {}
            Err(error) => panic!("connection failed: {error}"),
        }
    }
    let elapsed = started.elapsed();
    let usage = rusage();
    println!(
        "{lines} lines in {elapsed:.2?}, {screens} screens; process cpu {:.2?} user + {:.2?} system",
        usage.0, usage.1
    );
    control.ok(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false });
}

#[cfg(windows)]
fn rusage() -> (Duration, Duration) {
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::Threading::{GetCurrentProcess, GetProcessTimes},
    };
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: our own process, four FILETIMEs to fill.
    unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user) };
    let time =
        |t: FILETIME| Duration::from_nanos(((u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)) * 100);
    (time(user), time(kernel))
}

#[cfg(unix)]
fn rusage() -> (Duration, Duration) {
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: a plain syscall into a zeroed struct of ours.
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
    let time = |t: libc::timeval| Duration::from_secs(t.tv_sec as u64) + Duration::from_micros(t.tv_usec as u64);
    (time(usage.ru_utime), time(usage.ru_stime))
}
