//! The holder with real processes: a pty, a program on it, and a daemon
//! played by the test through the library's client.
#![cfg(unix)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use molf_hold::client::{self, Held, Message};

const WAIT: Duration = Duration::from_secs(10);

fn holder_exe() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_molf-hold"))
}

fn spawn_in(dir: &Path, id: u64, program: &str, args: &[&str]) -> std::io::Result<Held> {
    let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    let spawn = client::Spawn { dir, id, cols: 80, rows: 24, conpty: None, program, args: &args };
    let mut command = client::command(holder_exe(), &spawn);
    command.env("PS1", "$ ").current_dir("/tmp");
    client::start(command, dir, id, None)
}

fn spawn(dir: &Path, id: u64, program: &str, args: &[&str]) -> Held {
    spawn_in(&dir.join("h"), id, program, args).expect("holder started")
}

fn socket_of(dir: &Path, id: u64) -> PathBuf {
    std::fs::read_dir(dir.join("h"))
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .find(|path| client::parse_socket_name(path).is_some_and(|(found, _)| found == id))
        .expect("the holder's socket")
}

fn temp() -> tempfile::TempDir {
    tempfile::Builder::new().prefix("hold").tempdir_in("/tmp").unwrap()
}

fn listen(mut reader: client::Reader) -> mpsc::Receiver<Message> {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(client::Next::Message(message)) = reader.next(None) {
            if send.send(message).is_err() {
                return;
            }
        }
    });
    receive
}

fn until_text(messages: &mpsc::Receiver<Message>, seen: &mut Vec<u8>, needle: &str) -> bool {
    let deadline = Instant::now() + WAIT;
    while !String::from_utf8_lossy(seen).contains(needle) {
        match messages.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Message::Out(bytes)) => seen.extend(bytes),
            Ok(Message::Exit(_)) | Err(_) => return false,
        }
    }
    true
}

fn until_exit(messages: &mpsc::Receiver<Message>) -> Option<i32> {
    let deadline = Instant::now() + WAIT;
    loop {
        match messages.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Message::Exit(status)) => return Some(status),
            Ok(Message::Out(_)) => {}
            Err(_) => return None,
        }
    }
}

fn until_gone(path: &Path) -> bool {
    let deadline = Instant::now() + WAIT;
    while path.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    !path.exists()
}

/// What a daemon that dies does: the connection goes, nothing is said.
fn abandon(held: Held) {
    held.control.abandon();
    drop(held);
    std::thread::sleep(Duration::from_millis(100));
}

#[test]
fn input_goes_through_the_passed_master_and_output_comes_from_the_holder() {
    let dir = temp();
    let mut held = spawn(dir.path(), 1, "/bin/sh", &["-i"]);
    assert!(held.hello.child > 0);
    let messages = listen(held.reader);
    held.master.write_all(b"echo hel''lo\n").unwrap();
    let mut seen = held.tail.clone();
    assert!(until_text(&messages, &mut seen, "hello"), "{}", String::from_utf8_lossy(&seen));
    held.control.hang_up().unwrap();
    assert!(until_exit(&messages).is_some());
}

#[test]
fn a_second_daemon_gets_the_same_program_and_everything_it_said() {
    let dir = temp();
    let held = spawn(dir.path(), 2, "/bin/sh", &["-c", "echo first; sleep 30"]);
    let child = held.hello.child;
    let Held { reader, control, master, .. } = held;
    let messages = listen(reader);
    let mut seen = Vec::new();
    assert!(until_text(&messages, &mut seen, "first"));
    control.note(b"the daemon's note").unwrap();
    control.abandon();
    drop((control, master, messages));
    std::thread::sleep(Duration::from_millis(100));
    let again = client::connect(&socket_of(dir.path(), 2)).expect("reconnected");
    assert_eq!(again.hello.child, child);
    assert!(String::from_utf8_lossy(&again.tail).contains("first"));
    assert!(again.snapshot.is_empty());
    assert_eq!(again.note, b"the daemon's note");
    again.control.hang_up().unwrap();
}

#[test]
fn a_checkpoint_replaces_what_it_covers() {
    let dir = temp();
    let held = spawn(dir.path(), 3, "/bin/sh", &["-c", "echo before; sleep 1; echo after; sleep 30"]);
    let Held { reader, control, master, tail, .. } = held;
    let messages = listen(reader);
    let mut seen = tail;
    assert!(until_text(&messages, &mut seen, "before"));
    control.checkpoint(seen.len() as u64, b"SNAPSHOT").unwrap();
    assert!(until_text(&messages, &mut seen, "after"));
    control.abandon();
    drop((control, master, messages));
    std::thread::sleep(Duration::from_millis(100));
    let again = client::connect(&socket_of(dir.path(), 3)).expect("reconnected");
    assert_eq!(again.snapshot, b"SNAPSHOT");
    assert_eq!(again.hello.end, seen.len() as u64);
    assert_eq!(again.hello.base, again.hello.end - again.tail.len() as u64);
    let tail = String::from_utf8_lossy(&again.tail).into_owned();
    assert!(tail.contains("after") && !tail.contains("before"), "{tail}");
    again.control.hang_up().unwrap();
}

#[test]
fn an_exit_while_nobody_listens_waits_for_the_next_daemon() {
    let dir = temp();
    let held = spawn(dir.path(), 4, "/bin/sh", &["-c", "sleep 0.3; echo bye; exit 3"]);
    let socket = socket_of(dir.path(), 4);
    abandon(held);
    std::thread::sleep(Duration::from_millis(1200));
    let again = client::connect(&socket).expect("the holder waited");
    let status = again.hello.exit.expect("exit known");
    assert!(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 3);
    assert!(String::from_utf8_lossy(&again.tail).contains("bye"));
    again.control.release().unwrap();
    assert!(until_gone(&socket), "a released holder leaves");
}

#[test]
fn a_hangup_ends_the_program_and_the_holder() {
    let dir = temp();
    let held = spawn(dir.path(), 5, "/bin/sh", &["-c", "sleep 30"]);
    let socket = socket_of(dir.path(), 5);
    let messages = listen(held.reader);
    held.control.hang_up().unwrap();
    let status = until_exit(&messages).expect("exit reported");
    assert!(libc::WIFSIGNALED(status) && libc::WTERMSIG(status) == libc::SIGHUP);
    assert!(until_gone(&socket));
}

/// How a daemon ends a holder it cannot talk to, by the pid in the name.
#[test]
fn sigterm_ends_the_program_and_the_holder() {
    let dir = temp();
    let held = spawn(dir.path(), 6, "/bin/sh", &["-c", "sleep 30"]);
    let child = held.hello.child;
    let socket = socket_of(dir.path(), 6);
    let (_, pid) = client::parse_socket_name(&socket).unwrap();
    abandon(held);
    unsafe { libc::kill(pid as i32, libc::SIGTERM) };
    assert!(until_gone(&socket));
    let deadline = Instant::now() + WAIT;
    while unsafe { libc::kill(child, 0) } == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_ne!(unsafe { libc::kill(child, 0) }, 0, "the program is gone");
}

#[test]
fn a_program_that_cannot_start_is_an_error_not_a_holder() {
    let dir = temp();
    let error = spawn_in(&dir.path().join("h"), 7, "/no/such/program", &[]).err().expect("refused");
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    let left = std::fs::read_dir(dir.path().join("h")).map(|dir| dir.count()).unwrap_or(0);
    assert_eq!(left, 0);
}

/// The master is shared with the daemon and never non-blocking: a paste
/// bigger than the pty's buffer waits for room instead of failing
/// (`resilient`, 91a22945).
#[test]
fn a_paste_bigger_than_the_ptys_buffer_arrives_whole() {
    let dir = temp();
    let script = "stty raw -echo; echo ready; head -c 60000 | wc -c | tr -d ' '; sleep 30";
    let mut held = spawn(dir.path(), 8, "/bin/sh", &["-c", script]);
    let messages = listen(held.reader);
    let mut seen = held.tail.clone();
    assert!(until_text(&messages, &mut seen, "ready"));
    held.master.write_all(&vec![b'x'; 60000]).unwrap();
    assert!(until_text(&messages, &mut seen, "60000"), "{}", String::from_utf8_lossy(&seen));
    held.control.hang_up().unwrap();
}

/// No daemon for long: the holder keeps 64 MiB and then the program waits,
/// alive, with nothing lost.
#[test]
fn with_its_tail_full_the_program_waits_and_nothing_is_lost() {
    const TOTAL: usize = 70_000_000;
    let dir = temp();
    let script = format!("head -c {TOTAL} /dev/zero; echo; echo done; sleep 30");
    let held = spawn(dir.path(), 9, "/bin/sh", &["-c", &script]);
    let socket = socket_of(dir.path(), 9);
    abandon(held);
    std::thread::sleep(Duration::from_secs(2));
    let again = client::connect(&socket).expect("reconnected");
    assert!(again.hello.exit.is_none(), "the program waits, it did not end");
    assert!((64 << 20..(64 << 20) + 65536).contains(&again.tail.len()), "{}", again.tail.len());
    let messages = listen(again.reader);
    let mut seen = again.tail;
    assert!(until_text_at_end(&messages, &mut seen, "done"));
    assert_eq!(seen.iter().take_while(|&&b| b == 0).count(), TOTAL);
    again.control.hang_up().unwrap();
}

/// `until_text` over 70 MB: only the end is looked at.
fn until_text_at_end(messages: &mpsc::Receiver<Message>, seen: &mut Vec<u8>, needle: &str) -> bool {
    let deadline = Instant::now() + WAIT;
    loop {
        let from = seen.len().saturating_sub(64);
        if String::from_utf8_lossy(&seen[from..]).contains(needle) {
            return true;
        }
        match messages.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Message::Out(bytes)) => seen.extend(bytes),
            Ok(Message::Exit(_)) | Err(_) => return false,
        }
    }
}

/// A daemon that checkpoints and leaves just as the next one connects: the
/// holder applies the first one's last frames before it greets the second,
/// with no pause between them for luck.
#[test]
fn a_checkpoint_sent_just_before_leaving_reaches_the_next_daemon() {
    let dir = temp();
    let held = spawn(dir.path(), 11, "/bin/sh", &["-c", "echo before; sleep 30"]);
    let socket = socket_of(dir.path(), 11);
    let Held { reader, control, master, tail, .. } = held;
    let messages = listen(reader);
    let mut seen = tail;
    assert!(until_text(&messages, &mut seen, "before"));
    control.checkpoint(seen.len() as u64, b"LAST WORD").unwrap();
    control.note(b"last note").unwrap();
    control.abandon();
    let again = client::connect(&socket).expect("reconnected");
    assert_eq!(again.snapshot, b"LAST WORD");
    assert_eq!(again.note, b"last note");
    assert!(again.tail.is_empty(), "{:?}", String::from_utf8_lossy(&again.tail));
    drop((control, master, messages));
    again.control.hang_up().unwrap();
}

/// A daemon that reads everything and never checkpoints: the holder keeps
/// no more than its cap, and the next daemon learns that the oldest output
/// is gone.
#[test]
fn a_daemon_that_never_checkpoints_leaves_the_next_one_told_of_a_gap() {
    const TOTAL: usize = 70_000_000;
    let dir = temp();
    let script = format!("head -c {TOTAL} /dev/zero; echo; echo done; sleep 30");
    let held = spawn(dir.path(), 12, "/bin/sh", &["-c", &script]);
    let socket = socket_of(dir.path(), 12);
    let Held { reader, control, master, tail, .. } = held;
    let messages = listen(reader);
    let mut seen = tail;
    assert!(until_text_at_end(&messages, &mut seen, "done"));
    control.abandon();
    drop((control, master, messages));
    let again = client::connect(&socket).expect("reconnected");
    assert!(again.hello.lost);
    assert_eq!(again.tail.len(), 64 << 20);
    assert_eq!(again.hello.base, again.hello.end - (64 << 20));
    assert!(again.hello.end >= TOTAL as u64);
    again.control.hang_up().unwrap();
}

/// Started, and nobody ever connected — the daemon that started it died
/// before it could: the holder hangs the program up and leaves.
#[test]
fn nobody_connecting_ends_the_session_at_the_birth_deadline() {
    use std::process::{Command, Stdio};
    let dir = temp();
    let pid_file = dir.path().join("program.pid");
    let script = format!("echo $$ > {}; exec sleep 30", pid_file.display());
    let out = Command::new(holder_exe())
        .arg(dir.path().join("h"))
        .args(["13", "80", "24", "--birth-ms", "300", "--", "/bin/sh", "-c", &script])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    let pid: u32 = said.trim().strip_prefix("ready ").and_then(|pid| pid.parse().ok()).expect(&said);
    let socket = molf_hold::socket_path(&dir.path().join("h"), 13, pid);
    assert!(until_gone(&socket), "the holder left");
    let deadline = Instant::now() + WAIT;
    let program = loop {
        if let Some(pid) = std::fs::read_to_string(&pid_file).ok().and_then(|pid| pid.trim().parse::<i32>().ok()) {
            break pid;
        }
        assert!(Instant::now() < deadline, "the program never started");
        std::thread::sleep(Duration::from_millis(20));
    };
    while unsafe { libc::kill(program, 0) } == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_ne!(unsafe { libc::kill(program, 0) }, 0, "the program is gone");
}

/// What the daemon's process had open without close-on-exec does not live
/// on in the holder — on macOS another session's master did (D314).
#[cfg(target_os = "linux")]
#[test]
fn the_holder_keeps_nothing_it_inherited() {
    let mut fds = [0; 2];
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    let target = std::fs::read_link(format!("/proc/self/fd/{}", fds[0])).unwrap();
    let dir = temp();
    let held = spawn(dir.path(), 14, "/bin/sh", &["-c", "sleep 30"]);
    let (_, pid) = client::parse_socket_name(&socket_of(dir.path(), 14)).unwrap();
    for fd in fds {
        unsafe { libc::close(fd) };
    }
    let open: Vec<PathBuf> = std::fs::read_dir(format!("/proc/{pid}/fd"))
        .unwrap()
        .flatten()
        .filter_map(|entry| std::fs::read_link(entry.path()).ok())
        .collect();
    assert!(!open.contains(&target), "{target:?} in {open:?}");
    held.control.hang_up().unwrap();
}

#[test]
fn a_socket_path_too_long_is_an_error_not_a_cut() {
    let dir = temp();
    let long = dir.path().join("d".repeat(120));
    let error = spawn_in(&long, 10, "/bin/sh", &["-c", "sleep 30"]).err().expect("refused");
    assert_eq!(error.raw_os_error(), Some(libc::ENAMETOOLONG));
}

#[test]
#[ignore = "measurement"]
fn measure_start() {
    let dir = temp();
    for (id, program) in [(20, "/bin/sh"), (21, "/bin/zsh")] {
        let start = Instant::now();
        let held = spawn(dir.path(), id, program, &["-c", "sleep 5"]);
        eprintln!("{program}: start {:?}", start.elapsed());
        held.control.hang_up().unwrap();
    }
}
