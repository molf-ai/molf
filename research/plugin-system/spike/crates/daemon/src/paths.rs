//! Where the daemon puts the three files it needs.
//!
//! All of them live in the runtime directory, not next to the state: a unix
//! socket path is capped at about 108 bytes, and the runtime directory is
//! cleared for us on logout, which is exactly the lifetime a socket, a lock
//! and a pid want. Durable state is a different question and a different
//! directory.

use std::path::PathBuf;

pub fn runtime_dir() -> PathBuf {
    let base = std::env::var("XDG_RUNTIME_DIR")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("/tmp/molf-{}", unsafe { libc::getuid() })));
    base.join("molf-plugin-lab")
}

pub fn socket_path() -> PathBuf {
    runtime_dir().join("daemon.sock")
}

/// Held by the daemon for its whole life. Liveness is answered by whether this
/// lock can be taken, never by a pid file: a pid is reused, and a pid file
/// left behind by `kill -9` claims a daemon that is not there. orca carries
/// process start ticks and a boot id in theirs for exactly this reason; a lock
/// makes the question disappear instead of answering it.
pub fn lock_path() -> PathBuf {
    runtime_dir().join("daemon.lock")
}

pub fn log_path() -> PathBuf {
    runtime_dir().join("daemon.log")
}

pub fn ensure_runtime_dir() -> std::io::Result<PathBuf> {
    let dir = runtime_dir();
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}
