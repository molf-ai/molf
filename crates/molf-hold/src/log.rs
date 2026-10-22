//! What a holder says, the same on every system: one line to the daemon on
//! standard output, and its log on standard error, which the daemon
//! pointed at `hold.log`. Plain text and no logging library: the holder
//! depends on the system's interface alone (see `Cargo.toml`).

use std::io::{self, Write};

/// The one line for the daemon: `ready` or `failed CODE`.
pub(crate) fn say(line: &str) {
    let _ = writeln!(io::stdout(), "{line}");
    let _ = io::stdout().flush();
}

/// One line of the log.
pub(crate) fn log(id: u64, message: &str) {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    // One write per line: every holder appends to the same file, and
    // `writeln!` on unbuffered stderr writes piece by piece — holders that
    // lost the daemon at the same moment wrote their lines into each other.
    let line = format!("{secs} hold {id} [{}] {message}\n", std::process::id());
    let _ = io::stderr().write_all(line.as_bytes());
}
