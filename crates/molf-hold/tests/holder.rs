use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use molf_hold::client::{self, Held, Message};

const WAIT: Duration = Duration::from_secs(10);

fn spawn(dir: &Path, id: u64, program: &str, args: &[&str]) -> (Held, PathBuf) {
    let socket = dir.join(format!("{id}-1.sock"));
    let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    let spawn = client::Spawn { socket: &socket, id, incarnation: 1, cols: 80, rows: 24, login: false, program, args: &args };
    let mut command = client::command(Path::new(env!("CARGO_BIN_EXE_molf-hold")), &spawn);
    command.env("PS1", "$ ").current_dir("/tmp");
    (client::start(command).expect("holder started"), socket)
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
    let deadline = std::time::Instant::now() + WAIT;
    while !String::from_utf8_lossy(seen).contains(needle) {
        match messages.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())) {
            Ok(Message::Out(bytes)) => seen.extend(bytes),
            Ok(Message::Exit(_)) | Err(_) => return false,
        }
    }
    true
}

fn until_exit(messages: &mpsc::Receiver<Message>) -> Option<i32> {
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        match messages.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())) {
            Ok(Message::Exit(status)) => return Some(status),
            Ok(Message::Out(_)) => {}
            Err(_) => return None,
        }
    }
}

#[test]
fn the_terminal_answers_through_the_passed_master_and_output_comes_from_the_holder() {
    let dir = temp();
    let (held, _) = spawn(dir.path(), 1, "/bin/sh", &["-i"]);
    assert!(held.hello.child > 0);
    let mut held = held;
    let messages = listen(held.reader);
    held.master.write_all(b"echo hel''lo\n").unwrap();
    let mut seen = held.tail.clone();
    assert!(until_text(&messages, &mut seen, "hello"), "{}", String::from_utf8_lossy(&seen));
    held.control.hang_up().unwrap();
    assert!(until_exit(&messages).is_some());
}

#[test]
fn a_second_daemon_gets_the_same_child_and_everything_it_said() {
    let dir = temp();
    let (held, socket) = spawn(dir.path(), 2, "/bin/sh", &["-c", "echo first; sleep 30"]);
    let child = held.hello.child;
    let messages = listen(held.reader);
    let mut seen = held.tail.clone();
    assert!(until_text(&messages, &mut seen, "first"));
    drop((held.control, held.master));
    drop(messages);
    std::thread::sleep(Duration::from_millis(100));
    let again = client::connect(&socket).expect("reconnected");
    assert_eq!(again.hello.child, child);
    assert!(String::from_utf8_lossy(&again.tail).contains("first"));
    assert!(again.snapshot.is_empty());
    again.control.hang_up().unwrap();
}

#[test]
fn a_checkpoint_replaces_what_it_covers() {
    let dir = temp();
    let (held, socket) = spawn(dir.path(), 3, "/bin/sh", &["-c", "echo before; sleep 1; echo after; sleep 30"]);
    let messages = listen(held.reader);
    let mut seen = held.tail.clone();
    assert!(until_text(&messages, &mut seen, "before"));
    held.control.checkpoint(seen.len() as u64, b"SNAPSHOT").unwrap();
    assert!(until_text(&messages, &mut seen, "after"));
    drop((held.control, held.master));
    drop(messages);
    std::thread::sleep(Duration::from_millis(100));
    let again = client::connect(&socket).expect("reconnected");
    assert_eq!(again.snapshot, b"SNAPSHOT");
    assert_eq!(again.hello.base, seen.len() as u64 - again.tail.len() as u64);
    let tail = String::from_utf8_lossy(&again.tail).into_owned();
    assert!(tail.contains("after") && !tail.contains("before"), "{tail}");
    again.control.hang_up().unwrap();
}

#[test]
fn an_exit_while_nobody_listens_waits_for_the_next_daemon() {
    let dir = temp();
    let (held, socket) = spawn(dir.path(), 4, "/bin/sh", &["-c", "sleep 0.3; echo bye; exit 3"]);
    drop((held.control, held.master));
    std::thread::sleep(Duration::from_millis(1200));
    let again = client::connect(&socket).expect("the holder waited");
    let status = again.hello.exit.expect("exit known");
    assert!(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 3);
    assert!(String::from_utf8_lossy(&again.tail).contains("bye"));
    again.control.release().unwrap();
    let deadline = std::time::Instant::now() + WAIT;
    while socket.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!socket.exists(), "a released holder leaves");
}

#[test]
fn a_hangup_ends_the_program_and_the_holder() {
    let dir = temp();
    let (held, socket) = spawn(dir.path(), 5, "/bin/sh", &["-c", "sleep 30"]);
    let messages = listen(held.reader);
    held.control.hang_up().unwrap();
    let status = until_exit(&messages).expect("exit reported");
    assert!(libc::WIFSIGNALED(status) && libc::WTERMSIG(status) == libc::SIGHUP);
    let deadline = std::time::Instant::now() + WAIT;
    while socket.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!socket.exists());
}

#[test]
fn a_program_that_cannot_start_is_an_error_not_a_holder() {
    let dir = temp();
    let socket = dir.path().join("6-1.sock");
    let spawn = client::Spawn { socket: &socket, id: 6, incarnation: 1, cols: 80, rows: 24, login: false, program: "/no/such/program", args: &[] };
    let error = client::start(client::command(Path::new(env!("CARGO_BIN_EXE_molf-hold")), &spawn)).err().expect("refused");
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    assert!(!socket.exists());
}

#[test]
#[ignore = "measurement"]
fn measure_start() {
    let dir = temp();
    for program in ["/bin/sh", "/bin/zsh"] {
        let start = std::time::Instant::now();
        let (held, _) = spawn(dir.path(), 7 + program.len() as u64, program, &["-c", "sleep 5"]);
        eprintln!("{program}: start {:?}", start.elapsed());
        held.control.hang_up().unwrap();
    }
}
