//! `molf` with no display to draw on (D317, D323): never a window of its
//! own. The run of 2026-10-23 it stands for: `molf` in tmux on a TTY, before
//! the compositor, became a window nobody could see and took the seat. Instead
//! it hands its request to the window that holds the seat and says where it
//! went; with no such window, or no daemon, it says so and starts nothing.
#![cfg(any(target_os = "linux", target_os = "freebsd"))]

use std::{
    process::{Command, Output},
    sync::mpsc,
    time::Duration,
};

use molf_client::{Client, Event};
use molf_platform::Dirs;
use molf_proto::{Call, CallResult, ClientHello, Encoding, Update, WirePath};

const MOLF: &str = env!("CARGO_BIN_EXE_molf");
const WAIT: Duration = Duration::from_secs(10);

fn dirs(temp: &tempfile::TempDir) -> Dirs {
    let dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    // A daemon with nothing in it stays for the test's length.
    std::fs::create_dir_all(&dirs.config).unwrap();
    std::fs::write(dirs.daemon_file(), r#"{"idle_exit_seconds": 600}"#).unwrap();
    dirs
}

fn molf_without_display(dirs: &Dirs, extra: &[&str]) -> Output {
    Command::new(MOLF)
        .args(extra)
        .args(dirs.as_args())
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .env_remove("DISPLAY")
        .output()
        .unwrap()
}

fn said(out: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

/// A window of this machine that took the seat: its client, and what the
/// daemon tells it.
fn window(dirs: &Dirs) -> (std::sync::Arc<Client>, mpsc::Receiver<Update>) {
    let (framed, hello) =
        molf_client::connect(&dirs.socket(), Encoding::MessagePack, ClientHello::window("test-window")).unwrap();
    let (sender, updates) = mpsc::channel();
    let client = Client::start(
        framed,
        hello,
        Box::new(move |event| {
            if let Event::Update(update) = event {
                let _ = sender.send(*update);
            }
        }),
    )
    .unwrap();
    assert!(matches!(client.call_blocking(Call::RegisterGui, WAIT), CallResult::Ok));
    (client, updates)
}

#[test]
fn with_no_daemon_it_says_so_and_starts_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let dirs = dirs(&temp);
    for extra in [&[][..], &["--stop-all"], &[temp.path().to_str().unwrap()]] {
        let out = molf_without_display(&dirs, extra);
        assert_eq!(out.status.code(), Some(1), "{extra:?}: {}", said(&out));
        assert!(said(&out).contains("molf-server daemon"), "{extra:?}: {}", said(&out));
        assert!(!dirs.socket().exists(), "{extra:?}: no daemon was started");
    }
}

#[test]
fn with_no_window_holding_the_seat_it_says_so_and_takes_no_seat() {
    let temp = tempfile::tempdir().unwrap();
    let dirs = dirs(&temp);
    let _daemon = molf_server::run_in_process(dirs.clone(), "molf-hold-not-started".into()).unwrap();
    let out = molf_without_display(&dirs, &[temp.path().to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1), "{}", said(&out));
    assert!(said(&out).contains("no window of molf is open"), "{}", said(&out));
    // The seat is still free: a window that comes takes it.
    let _window = window(&dirs);
}

#[test]
fn with_a_window_holding_the_seat_the_request_goes_to_it() {
    let temp = tempfile::tempdir().unwrap();
    let dirs = dirs(&temp);
    let _daemon = molf_server::run_in_process(dirs.clone(), "molf-hold-not-started".into()).unwrap();
    let (window, updates) = window(&dirs);
    let folder = temp.path().canonicalize().unwrap();

    let molf = {
        let (dirs, folder) = (dirs.clone(), folder.clone());
        std::thread::spawn(move || molf_without_display(&dirs, &[folder.to_str().unwrap()]))
    };
    let (request_id, cwd) = loop {
        match updates.recv_timeout(WAIT).expect("the request reached the window") {
            Update::OpenWindow { request_id, cwd, .. } => break (request_id, cwd),
            _ => continue,
        }
    };
    assert_eq!(cwd, Some(WirePath::new(folder.clone())));
    assert!(matches!(window.call_blocking(Call::WindowOpened { request_id }, WAIT), CallResult::Ok));

    let out = molf.join().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    assert!(said(&out).contains(&folder.display().to_string()), "it says where the window is: {}", said(&out));
}
