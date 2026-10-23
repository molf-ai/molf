//! `molf` with no display to draw on (D317): an error that names the command
//! for sessions without a window, and nothing started — no daemon, no seat.
//! The run of 2026-10-23 it stands for: `molf` in tmux on a TTY, before the
//! compositor, became a window nobody could see.
#![cfg(any(target_os = "linux", target_os = "freebsd"))]

use std::process::Command;

use molf_platform::Dirs;

const MOLF: &str = env!("CARGO_BIN_EXE_molf");

#[test]
fn molf_with_no_display_says_so_and_starts_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    for extra in [&[][..], &["--stop-all"], &[temp.path().to_str().unwrap()]] {
        let out = Command::new(MOLF)
            .args(extra)
            .args(dirs.as_args())
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("WAYLAND_SOCKET")
            .env_remove("DISPLAY")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{extra:?}: {said}");
        assert!(said.contains("molf-server daemon"), "{extra:?}: {said}");
        assert!(!dirs.socket().exists(), "{extra:?}: no daemon was started");
    }
}
