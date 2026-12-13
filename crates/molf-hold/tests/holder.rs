//! The holder with real processes: a pty, a program on it, and a daemon
//! played by the test through the library's client.
#![cfg(unix)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use molf_hold::{
    client::{self, Held, Message},
    wire,
};

const WAIT: Duration = Duration::from_secs(10);

fn holder_exe() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_molf-hold"))
}

fn spawn_in(dir: &Path, id: u64, program: &str, args: &[&str]) -> std::io::Result<Held> {
    let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    let name = molf_hold::new_name();
    let spawn = client::Spawn { dir, name: &name, id, cols: 80, rows: 24, conpty: None, program, args: &args };
    let mut command = client::command(holder_exe(), &spawn);
    command.env("PS1", "$ ").current_dir("/tmp");
    client::start(command, &spawn.path(), None)
}

fn spawn(dir: &Path, id: u64, program: &str, args: &[&str]) -> Held {
    spawn_in(&dir.join("h"), id, program, args).expect("holder started")
}

/// The one holder's socket in the test's own directory: the name is random
/// and says nothing of the session.
fn socket_of(dir: &Path) -> PathBuf {
    let found: Vec<PathBuf> = std::fs::read_dir(dir.join("h"))
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| molf_hold::is_holder_name(path))
        .collect();
    match found.as_slice() {
        [one] => one.clone(),
        other => panic!("one holder expected: {other:?}"),
    }
}

/// The holder's pid, for a test that signals or inspects it as a person
/// would: by what it was started with. The daemon never needs it.
fn holder_pid(dir: &Path) -> i32 {
    let out = std::process::Command::new("pgrep").arg("-f").arg(dir.join("h")).output().expect("pgrep");
    let pids: Vec<i32> =
        String::from_utf8_lossy(&out.stdout).lines().filter_map(|pid| pid.trim().parse().ok()).collect();
    match pids.as_slice() {
        [pid] => *pid,
        other => panic!("one holder expected: {other:?}"),
    }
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

/// What the holder would greet a daemon with, and no more: the connection
/// is closed with everything after the hello unread. A tail left unread
/// fills the holder's outbox, so it reads nothing of the program for this
/// look — which is what lets a test ask again and again how far it is.
fn peek(socket: &Path) -> wire::Hello {
    use std::io::Read;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::net::UnixStream;

    let mut stream = UnixStream::connect(socket).expect("the holder listens");
    stream.set_read_timeout(Some(WAIT)).unwrap();
    let mut header = [0u8; wire::HEADER];
    let (got, master) = wire::recv_with_fd(stream.as_raw_fd(), &mut header).expect("a hello");
    // The terminal that comes with the hello is not this look's to keep.
    drop(master.map(|fd| unsafe { std::fs::File::from_raw_fd(fd) }));
    stream.read_exact(&mut header[got..]).expect("a hello");
    assert_eq!(header[0], wire::HELLO);
    let mut payload = vec![0u8; u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize];
    stream.read_exact(&mut payload).expect("a hello");
    wire::Hello::decode(&payload).expect("a whole hello")
}

/// Waits for the holder, with no daemon connected, to be where `there`
/// says, by its hello; the last hello seen either way.
fn until_hello(socket: &Path, there: impl Fn(&wire::Hello) -> bool) -> wire::Hello {
    let deadline = Instant::now() + WAIT;
    loop {
        let hello = peek(socket);
        if there(&hello) || Instant::now() >= deadline {
            return hello;
        }
        // A look costs the holder a copy of its tail: not too often.
        std::thread::sleep(Duration::from_millis(50));
    }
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
    // The tail first: under load "first" is printed before the hello.
    let Held { reader, control, master, tail, .. } = held;
    let messages = listen(reader);
    let mut seen = tail;
    assert!(until_text(&messages, &mut seen, "first"));
    control.note(b"the daemon's note").unwrap();
    control.abandon();
    drop((control, master, messages));
    std::thread::sleep(Duration::from_millis(100));
    let again = client::connect(&socket_of(dir.path()), WAIT).expect("reconnected");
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
    let again = client::connect(&socket_of(dir.path()), WAIT).expect("reconnected");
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
    let socket = socket_of(dir.path());
    abandon(held);
    assert!(until_hello(&socket, |hello| hello.exit.is_some()).exit.is_some(), "the program never ended");
    let again = client::connect(&socket, WAIT).expect("the holder waited");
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
    let socket = socket_of(dir.path());
    let messages = listen(held.reader);
    held.control.hang_up().unwrap();
    let status = until_exit(&messages).expect("exit reported");
    assert!(libc::WIFSIGNALED(status) && libc::WTERMSIG(status) == libc::SIGHUP);
    assert!(until_gone(&socket));
}

/// A session being ended is nobody's to adopt: its name goes at the
/// hangup, though the program ignores it and lives on — the next daemon
/// would otherwise take on what the last one was asked to end.
#[test]
fn a_hung_up_holder_is_unlisted_while_its_program_lives_on() {
    let dir = temp();
    let held = spawn(dir.path(), 15, "/bin/sh", &["-c", "trap '' HUP; echo armed; exec sleep 30"]);
    let socket = socket_of(dir.path());
    let child = held.hello.child;
    let messages = listen(held.reader);
    let mut seen = held.tail.clone();
    assert!(until_text(&messages, &mut seen, "armed"));
    held.control.hang_up().unwrap();
    assert!(until_gone(&socket), "unlisted at the hangup");
    assert_eq!(unsafe { libc::kill(child, 0) }, 0, "the program ignored the hangup");
    unsafe { libc::killpg(child, libc::SIGKILL) };
}

/// SIGTERM — what a system that shuts down sends every process — is a
/// hang-up to the holder. No daemon sends it.
#[test]
fn sigterm_ends_the_program_and_the_holder() {
    let dir = temp();
    let held = spawn(dir.path(), 6, "/bin/sh", &["-c", "sleep 30"]);
    let child = held.hello.child;
    let socket = socket_of(dir.path());
    let pid = holder_pid(dir.path());
    abandon(held);
    unsafe { libc::kill(pid, libc::SIGTERM) };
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
    let socket = socket_of(dir.path());
    abandon(held);
    // Full is the cap reached, by a read's worth at most.
    let kept = |hello: &wire::Hello| hello.end - hello.base;
    let full = until_hello(&socket, |hello| kept(hello) >= 64 << 20);
    assert!(kept(&full) >= 64 << 20, "the tail never filled: {}", kept(&full));
    let again = client::connect(&socket, WAIT).expect("reconnected");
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
    let socket = socket_of(dir.path());
    let Held { reader, control, master, tail, .. } = held;
    let messages = listen(reader);
    let mut seen = tail;
    assert!(until_text(&messages, &mut seen, "before"));
    control.checkpoint(seen.len() as u64, b"LAST WORD").unwrap();
    control.note(b"last note").unwrap();
    control.abandon();
    let again = client::connect(&socket, WAIT).expect("reconnected");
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
    let socket = socket_of(dir.path());
    let Held { reader, control, master, tail, .. } = held;
    let messages = listen(reader);
    let mut seen = tail;
    assert!(until_text_at_end(&messages, &mut seen, "done"));
    control.abandon();
    drop((control, master, messages));
    let again = client::connect(&socket, WAIT).expect("reconnected");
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
    let name = molf_hold::new_name();
    let out = Command::new(holder_exe())
        .arg(dir.path().join("h"))
        .args(["13", "80", "24", "--name", &name, "--birth-ms", "300", "--", "/bin/sh", "-c", &script])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ready", "no pid: the name is the holder's");
    let socket = molf_hold::holder_path(&dir.path().join("h"), &name);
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
/// on in the holder — on macOS another session's master did.
#[cfg(target_os = "linux")]
#[test]
fn the_holder_keeps_nothing_it_inherited() {
    let mut fds = [0; 2];
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    let target = std::fs::read_link(format!("/proc/self/fd/{}", fds[0])).unwrap();
    let dir = temp();
    let held = spawn(dir.path(), 14, "/bin/sh", &["-c", "sleep 30"]);
    let pid = holder_pid(dir.path());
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

/// A name nobody listens under any more is stale, and says so; nothing
/// is told to anybody.
#[test]
fn a_name_nobody_listens_under_is_stale() {
    let dir = temp();
    let socket = molf_hold::holder_path(dir.path(), &molf_hold::new_name());
    drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
    assert!(socket.exists());
    // A test beside this one forking a holder copies the listener into a
    // child that has not reached `exec` yet, and until then the socket
    // still takes connections (seen: ECONNRESET under load). A name that
    // outlived its holder has no such moment.
    let deadline = Instant::now() + WAIT;
    while std::os::unix::net::UnixStream::connect(&socket).is_ok() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let refused = client::connect(&socket, WAIT).err();
    assert!(matches!(refused, Some(client::Refused::Stale(_))), "{refused:?}");
    let gone = molf_hold::holder_path(dir.path(), &molf_hold::new_name());
    let refused = client::connect(&gone, WAIT).err();
    assert!(matches!(refused, Some(client::Refused::Stale(_))), "{refused:?}");
}

/// A holder that took the connection and says nothing — stopped here — is
/// ended through the connection: the process at its other end, not a pid
/// read from anywhere.
#[test]
fn a_holder_that_says_nothing_is_ended_through_its_connection() {
    let dir = temp();
    let held = spawn(dir.path(), 15, "/bin/sh", &["-c", "sleep 30"]);
    let socket = socket_of(dir.path());
    let pid = holder_pid(dir.path());
    abandon(held);
    unsafe { libc::kill(pid, libc::SIGSTOP) };
    let started = Instant::now();
    let Err(client::Refused::Silent(silent)) = client::connect(&socket, Duration::from_millis(300)) else {
        panic!("a stopped holder greeted");
    };
    assert!(started.elapsed() < WAIT);
    silent.end().expect("ended");
    let deadline = Instant::now() + WAIT;
    while unsafe { libc::kill(pid, 0) } == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_ne!(unsafe { libc::kill(pid, 0) }, 0, "the holder is gone");
}

/// A name that is not one the daemon draws is refused before anything
/// starts: it ends up in a path.
#[test]
fn a_holder_takes_only_a_name_the_daemon_draws() {
    use std::process::{Command, Stdio};
    let dir = temp();
    let out = Command::new(holder_exe())
        .arg(dir.path().join("h"))
        .args(["16", "80", "24", "--name", "../escape", "--", "/bin/sh", "-c", "sleep 30"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), format!("failed {}", libc::EINVAL));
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
