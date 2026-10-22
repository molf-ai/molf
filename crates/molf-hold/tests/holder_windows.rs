//! The holder on Windows with real processes: a pseudoconsole, `cmd.exe` in
//! it, and a daemon played by the test through the library's client. Input
//! and size go as frames — only the holder can write to and resize the
//! console (WIN9a).
#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use molf_hold::client::{self, Held, Message};

const WAIT: Duration = Duration::from_secs(15);

fn holder_exe() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_molf-hold"))
}

/// molf's own ConPTY when the stand names one (`MOLF_CONPTY`), else the
/// system's.
fn conpty() -> Option<PathBuf> {
    std::env::var_os("MOLF_CONPTY").map(PathBuf::from).filter(|dir| dir.join("conpty.dll").is_file())
}

fn spawn_in(dir: &Path, id: u64, program: &str, args: &[&str]) -> std::io::Result<Held> {
    let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    let conpty = conpty();
    let spawn =
        client::Spawn { dir, id, cols: 80, rows: 24, login: false, conpty: conpty.as_deref(), program, args: &args };
    let mut command = client::command(holder_exe(), &spawn);
    command.current_dir(std::env::temp_dir());
    client::start(command, dir, id, None)
}

fn cmd() -> String {
    std::env::var("COMSPEC").unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".into())
}

fn spawn(dir: &Path, id: u64, args: &[&str]) -> Held {
    spawn_in(&dir.join("h"), id, &cmd(), args).expect("holder started")
}

fn socket_of(dir: &Path, id: u64) -> PathBuf {
    std::fs::read_dir(dir.join("h"))
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .find(|path| client::parse_socket_name(path).is_some_and(|(found, _)| found == id))
        .expect("the holder's marker")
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

fn alive(pid: u32) -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, WAIT_TIMEOUT},
        System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    };
    // SAFETY: a plain call; the handle is closed right after.
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if process.is_null() {
            return false;
        }
        let running = WaitForSingleObject(process, 0) == WAIT_TIMEOUT;
        CloseHandle(process);
        running
    }
}

fn temp() -> tempfile::TempDir {
    tempfile::Builder::new().prefix("hold").tempdir().unwrap()
}

/// The last `Columns:` that `mode con` printed.
fn columns(seen: &[u8]) -> Option<u16> {
    let text = String::from_utf8_lossy(seen);
    let at = text.rfind("Columns:")?;
    text[at + "Columns:".len()..].split_whitespace().next()?.parse().ok()
}

#[test]
fn input_and_size_go_through_the_holder_and_output_comes_from_it() {
    let dir = temp();
    let held = spawn(dir.path(), 1, &["/d", "/q", "/k", "prompt $G"]);
    assert!(held.hello.child > 0);
    let messages = listen(held.reader);
    let mut seen = held.tail.clone();
    held.control.input(b"echo hel^lo\r").unwrap();
    assert!(until_text(&messages, &mut seen, "hello"), "{}", String::from_utf8_lossy(&seen));
    held.control.input(b"mode con\r").unwrap();
    assert!(until_text(&messages, &mut seen, "Columns:"), "{}", String::from_utf8_lossy(&seen));
    held.control.resize(100, 30).unwrap();
    seen.clear();
    held.control.input(b"mode con\r").unwrap();
    let deadline = Instant::now() + WAIT;
    while columns(&seen) != Some(100) {
        assert!(Instant::now() < deadline, "not resized: {}", String::from_utf8_lossy(&seen));
        if let Ok(Message::Out(bytes)) = messages.recv_timeout(Duration::from_millis(100)) {
            seen.extend(bytes);
        }
    }
    held.control.input(b"exit 3\r").unwrap();
    assert_eq!(until_exit(&messages), Some(3));
}

#[test]
fn a_second_daemon_gets_the_same_program_and_everything_it_said() {
    let dir = temp();
    let held = spawn(dir.path(), 2, &["/d", "/c", "echo first& ping -n 30 127.0.0.1 >nul"]);
    let child = held.hello.child;
    let Held { reader, control, .. } = held;
    let messages = listen(reader);
    let mut seen = Vec::new();
    assert!(until_text(&messages, &mut seen, "first"));
    control.note(b"the daemon's note").unwrap();
    control.abandon();
    drop((control, messages));
    std::thread::sleep(Duration::from_millis(200));
    let again = client::connect(&socket_of(dir.path(), 2)).expect("reconnected");
    assert_eq!(again.hello.child, child);
    assert!(String::from_utf8_lossy(&again.tail).contains("first"));
    assert_eq!(again.note, b"the daemon's note");
    again.control.hang_up().unwrap();
}

#[test]
fn an_exit_while_nobody_listens_waits_for_the_next_daemon() {
    let dir = temp();
    let held = spawn(dir.path(), 4, &["/d", "/c", "ping -n 2 127.0.0.1 >nul& echo bye& exit 3"]);
    let socket = socket_of(dir.path(), 4);
    held.control.abandon();
    drop(held);
    std::thread::sleep(Duration::from_millis(2500));
    let again = client::connect(&socket).expect("the holder waited");
    assert_eq!(again.hello.exit, Some(3));
    assert!(String::from_utf8_lossy(&again.tail).contains("bye"));
    again.control.release().unwrap();
    assert!(until_gone(&socket), "a released holder leaves");
}

/// A hang-up ends the program — and the `ping` it runs, which the console's
/// close alone does not always reach (WIN9) — and the holder.
#[test]
fn a_hangup_ends_the_program_what_it_runs_and_the_holder() {
    let dir = temp();
    let held = spawn(dir.path(), 5, &["/d", "/c", "ping -n 60 127.0.0.1 >nul"]);
    let child = held.hello.child as u32;
    let socket = socket_of(dir.path(), 5);
    let messages = listen(held.reader);
    std::thread::sleep(Duration::from_millis(500));
    held.control.hang_up().unwrap();
    assert!(until_exit(&messages).is_some(), "exit reported");
    assert!(until_gone(&socket));
    assert!(!alive(child));
}

/// How a daemon ends a holder it cannot talk to: its leave event, the
/// Windows SIGTERM, by the pid in the marker's name.
#[test]
fn the_leave_event_ends_the_program_and_the_holder() {
    use windows_sys::Win32::System::Threading::{EVENT_MODIFY_STATE, OpenEventW, SetEvent};
    let dir = temp();
    let held = spawn(dir.path(), 6, &["/d", "/c", "ping -n 60 127.0.0.1 >nul"]);
    let child = held.hello.child as u32;
    let socket = socket_of(dir.path(), 6);
    let (_, pid) = client::parse_socket_name(&socket).unwrap();
    held.control.abandon();
    drop(held);
    let name: Vec<u16> = format!("Global\\molf-holder-{pid}-leave").encode_utf16().chain([0]).collect();
    // SAFETY: a NUL-terminated name; the handle is left to the process's end.
    unsafe {
        let event = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
        assert!(!event.is_null(), "the holder has a leave event");
        SetEvent(event);
    }
    assert!(until_gone(&socket));
    let deadline = Instant::now() + WAIT;
    while alive(child) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!alive(child), "the program is gone");
}

#[test]
fn a_program_that_cannot_start_is_an_error_not_a_holder() {
    let dir = temp();
    let error = spawn_in(&dir.path().join("h"), 7, r"C:\no\such\program.exe", &[]).err().expect("refused");
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
    let left = std::fs::read_dir(dir.path().join("h")).map(|dir| dir.count()).unwrap_or(0);
    assert_eq!(left, 0);
}

/// The pipe is the holder's: a marker that names it, read by the pid of
/// another process, is refused.
#[test]
fn a_pipe_served_by_another_process_is_refused() {
    let dir = temp();
    let held = spawn(dir.path(), 8, &["/d", "/c", "ping -n 30 127.0.0.1 >nul"]);
    let socket = socket_of(dir.path(), 8);
    let forged = molf_hold::socket_path(&dir.path().join("h"), 8, std::process::id());
    std::fs::copy(&socket, &forged).unwrap();
    let error = client::connect(&forged).err().expect("refused");
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied, "{error}");
    held.control.hang_up().unwrap();
}
