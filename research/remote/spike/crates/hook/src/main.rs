//! `molf-hook <event>` — what an agent's hook runs. Reads the agent's JSON
//! from stdin, wraps it with the session id molf put in the environment, and
//! writes one line into molf's socket. Outside molf (no socket in the
//! environment) it does nothing and exits 0, so a hook configured through
//! `--settings` never gets in the agent's way.

use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    time::Duration,
};

fn main() {
    let event = std::env::args().nth(1).unwrap_or_default();
    let (Ok(socket), Ok(session)) = (std::env::var("MOLF_SOCKET"), std::env::var("MOLF_SESSION")) else {
        return;
    };
    let mut payload = String::new();
    let _ = std::io::stdin().read_to_string(&mut payload);
    let payload = payload.trim();
    let payload = if payload.starts_with('{') { payload } else { "null" };
    let line = format!(
        "{{\"session\":{session},\"event\":\"{}\",\"payload\":{payload}}}\n",
        event.replace('"', "")
    );
    let Ok(mut stream) = UnixStream::connect(&socket) else { return };
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let _ = stream.write_all(line.as_bytes());
}
